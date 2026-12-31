// Record and replay (docs/actions-step.md): clicks, typing, scrolling and the pointer's moves recorded in any app, and
// replayed. While recording, the hook thread (hook.rs) only hands raw input to a channel; the recorder, a worker with
// COM of its own, asks UI Automation what is under the pointer at each button-down (before the click changes the page)
// and hears every focus move, so a key becomes text only once its focus is known to be no password field for the time
// it was pressed. A replay runs on the pill's worker: each action waits up to 10 s for its app's window and element,
// while the hook watches for input that isn't ours (hook::watch). One recording or replay at a time. Nothing typed is
// ever logged.
use std::{
    collections::{HashMap, VecDeque},
    mem::ManuallyDrop,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard, OnceLock,
    },
    thread::ThreadId,
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use windows::{
    core::{implement, Interface, Ref, BOOL, BSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT},
        Globalization::{NormalizationC, NormalizeString},
        Graphics::{
            Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
            Gdi::ClientToScreen,
        },
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize,
                StructuredStorage::{PropVariantClear, PropVariantToBSTR},
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
            },
            SystemInformation::GetTickCount,
            Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
            Variant::{VariantClear, VARIANT, VT_BSTR, VT_I4},
        },
        UI::{
            Accessibility::{
                CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCondition, IUIAutomationElement,
                IUIAutomationFocusChangedEventHandler, IUIAutomationFocusChangedEventHandler_Impl, IUIAutomationScrollItemPattern, IUIAutomationTreeWalker,
                PropertyConditionFlags, PropertyConditionFlags_IgnoreCase, PropertyConditionFlags_MatchSubstring, TreeScope_Descendants,
                UIA_AutomationIdPropertyId, UIA_ControlTypePropertyId, UIA_IsPasswordPropertyId, UIA_NamePropertyId, UIA_ScrollItemPatternId, UIA_PROPERTY_ID,
            },
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetDoubleClickTime, GetKeyState, GetKeyboardLayout, ToUnicodeEx, HKL},
            Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
            WindowsAndMessaging::{
                EnumWindows, GetAncestor, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
                GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, WindowFromPoint, GA_ROOT, GUITHREADINFO, GWL_EXSTYLE,
                SM_CXDOUBLECLK, SM_CYDOUBLECLK, WS_EX_TOOLWINDOW,
            },
        },
    },
};

use super::{
    capture,
    engine::{self, text},
    hook,
    keys::{self, Mods, SendItem, Side},
    launcher::apps::PKEY_APP_ID,
    send, spawn_job, CancelToken, CoreMsg,
};
use crate::{brand, pure, win};

// Input as the hook saw it while recording; `time` is the event's tick count (ms), `fg` the window in front then
pub enum Raw {
    Key { vk: u16, sc: u16, up: bool, time: u32, fg: isize },
    Button { button: u8, x: i32, y: i32, time: u32 }, // a button went down: its vk (1 left, 2 right, 4 middle)
    Wheel { delta: i32, horizontal: bool, x: i32, y: i32, time: u32 },
    Move { x: i32, y: i32, time: u32 },
    Esc, // ends the recording
}

static FEED: OnceLock<(Sender<Raw>, Mutex<Receiver<Raw>>)> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
// The steps before the recording: Esc, the status pill, the page's stop and Exit cancel them
static PREP: Mutex<Option<CancelToken>> = Mutex::new(None);

// One recording or replay at a time (the hook's modes are global); a replay among a recording's steps before it is the
// recorder's own
struct Gate {
    recording: bool,
    recorder: Option<ThreadId>,
    replaying: bool,
}

static GATE: Mutex<Gate> = Mutex::new(Gate { recording: false, recorder: None, replaying: false });

fn gate() -> MutexGuard<'static, Gate> {
    GATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn prep() -> MutexGuard<'static, Option<CancelToken>> {
    PREP.lock().unwrap_or_else(|e| e.into_inner())
}

const WAIT: Duration = Duration::from_secs(10); // for an action's window and element
const POLL: Duration = Duration::from_millis(250);
const SCROLL_PAUSE: u32 = 600; // ms: wheel notches closer than this are one scroll
                               // ms after a key during which a focus move UIA reports may still be one from before it (pure::focus_safe)
const SETTLE: u32 = 500;
const STOPPED: &str = "Record and replay: stopped";
const GETTING_READY: &str = "Getting ready · Esc to stop";
const RECORDING: &str = "Recording · Esc to stop";
const TYPING_LOST: &str = concat!("Some typing wasn't recorded (a password field, or ", brand::app_name!(), " couldn't tell where it went).");

const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_SPACE: u16 = 0x20;
const VK_CAPITAL: u16 = 0x14;

fn feed_channel() -> &'static (Sender<Raw>, Mutex<Receiver<Raw>>) {
    FEED.get_or_init(|| {
        let (tx, rx) = channel();
        (tx, Mutex::new(rx))
    })
}

// The hook thread, while recording: never blocks
pub(super) fn feed(r: Raw) {
    if let Some((tx, _)) = FEED.get() {
        let _ = tx.send(r);
    }
}

// A recording runs (or gets ready)
pub fn recording_on() -> bool {
    gate().recording
}

// The status pill was clicked, Esc while getting ready, the page's actionsStop, Exit: a recording ends with what it
// has; one still getting ready is called off
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
    let token = prep().clone();
    if let Some(t) = token {
        t.cancel();
    }
}

// COM for this worker, as long as it's held
struct Com(bool);

impl Com {
    fn init() -> Self {
        Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

// UI Automation for this thread; an app that hangs gets 2 s, not UIA's 20
fn automation() -> Option<(IUIAutomation, IUIAutomationTreeWalker)> {
    unsafe {
        let uia: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)).ok()?;
        if let Ok(u2) = uia.cast::<IUIAutomation2>() {
            let _ = u2.SetConnectionTimeout(1000);
            let _ = u2.SetTransactionTimeout(2000);
        }
        let walker = uia.ControlViewWalker().ok()?;
        Some((uia, walker))
    }
}

// ---------- windows

fn exe_of(h: HWND) -> String {
    win::process_image(h).and_then(|p| pure::exe_name(&p)).unwrap_or_default()
}

// The classes of a key's windows (pure::typing_kept): the top-level one, the one in front, its thread's keyboard focus
fn key_classes(fg: HWND) -> Vec<String> {
    if fg.is_invalid() {
        return Vec::new();
    }
    let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    let tid = pure::focus_thread(unsafe { GetWindowThreadProcessId(fg, None) });
    let focus = tid.and_then(|tid| unsafe { GetGUIThreadInfo(tid, &mut gui) }.ok()).map(|_| gui.hwndFocus);
    let class = |h: HWND| {
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    };
    [Some(win::root_owner(fg)), Some(fg), focus].into_iter().flatten().filter(|h| !h.is_invalid()).map(class).filter(|c| !c.is_empty()).collect()
}

// A key is kept (pure::typing_kept) unless its top-level window is a terminal (`terminal`: capture::window_terminal) or
// any of its windows (key_classes) has a terminal's class (capture::terminal_class)
fn key_kept(classes: &[String], terminal: bool, safe: bool) -> bool {
    let classes = classes.iter().map(String::as_str).collect::<Vec<_>>();
    let terminal = terminal || classes.iter().any(|c| capture::terminal_class(c));
    pure::typing_kept(&classes, terminal, safe.then_some(false))
}

fn title_of(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = (unsafe { GetWindowTextW(h, &mut buf) }.max(0) as usize).min(buf.len());
    pure::cut_chars(String::from_utf16_lossy(&buf[..n]).trim(), 120).to_string()
}

fn client_origin(h: HWND) -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = ClientToScreen(h, &mut pt);
    }
    (pt.x, pt.y)
}

fn dpi_of(h: HWND) -> u32 {
    unsafe { GetDpiForWindow(h) }
}

fn root_at(x: i32, y: i32) -> HWND {
    unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) }
}

// The app's frontmost window as the taskbar would show it: visible, titled, not cloaked, not a tool window, not ours
// (also the Window step's, engine/launch.rs)
pub(crate) fn app_window(app: &str) -> Option<HWND> {
    app_windows(app, true).into_iter().next()
}

// The app's windows as the taskbar shows them, front to back (`first`: only the frontmost; Window's Next window: all)
pub(crate) fn app_windows(app: &str, first: bool) -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, data: LPARAM) -> BOOL {
        let (app, first, found) = &mut *(data.0 as *mut (String, bool, Vec<HWND>));
        if on_taskbar(h) && exe_of(h) == app.as_str() {
            found.push(h);
            return BOOL(!*first as i32);
        }
        BOOL(1)
    }
    let mut state: (String, bool, Vec<HWND>) = (app.to_string(), first, Vec::new());
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut state as *mut _ as isize));
    }
    state.2
}

unsafe fn on_taskbar(h: HWND) -> bool {
    if !IsWindowVisible(h).as_bool() || win::is_own(h) || GetWindowTextLengthW(h) == 0 || GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
        return false;
    }
    let mut cloaked = 0u32;
    !(DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as _, 4).is_ok() && cloaked != 0)
}

// A Start menu app's frontmost window as the taskbar shows it, by its AppUserModelID (Run a program's Store apps and
// shortcuts, whose exe says nothing): the id on the window (a Store app's ApplicationFrameHost frame, a web app), else
// its process's (a packaged desktop app)
pub(crate) fn aumid_window(id: &str) -> Option<HWND> {
    unsafe extern "system" fn each(h: HWND, data: LPARAM) -> BOOL {
        let (id, found) = &mut *(data.0 as *mut (&str, Option<HWND>));
        let same = |other: Option<String>| other.is_some_and(|o| o.eq_ignore_ascii_case(id));
        if on_taskbar(h) && (same(window_aumid(h)) || same(process_aumid(h))) {
            *found = Some(h);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut state: (&str, Option<HWND>) = (id, None);
    unsafe {
        // the property store wants COM on this thread, a run's worker
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let _ = EnumWindows(Some(each), LPARAM(&mut state as *mut _ as isize));
        if com {
            CoUninitialize();
        }
    }
    state.1
}

unsafe fn window_aumid(h: HWND) -> Option<String> {
    let store: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
    let mut value = store.GetValue(&PKEY_APP_ID).ok()?;
    let id = PropVariantToBSTR(&value).map(|b| b.to_string()).ok();
    let _ = PropVariantClear(&mut value);
    id
}

unsafe fn process_aumid(h: HWND) -> Option<String> {
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, Some(&mut pid));
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let id = super::media::package_id(process);
    let _ = CloseHandle(process);
    id
}

fn token_elevated(process: HANDLE) -> Option<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, Some(&mut e as *mut _ as _), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len).is_ok();
        let _ = CloseHandle(token);
        ok.then_some(e.TokenIsElevated != 0)
    }
}

// Windows drops input for a window above our level (an app run as administrator while Rondell isn't), without saying so;
// a process whose token we may not even read counts as one. None: the process can't be asked at all.
pub(crate) fn above_us(h: HWND) -> Option<bool> {
    unsafe {
        if token_elevated(GetCurrentProcess()).unwrap_or(false) {
            return Some(false);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let above = token_elevated(p).unwrap_or(true);
        let _ = CloseHandle(p);
        Some(above)
    }
}

// ---------- elements

fn role_of(e: &IUIAutomationElement) -> &'static str {
    pure::role_name(unsafe { e.CurrentControlType() }.map_or(50025, |c| c.0))
}

fn text_of(r: windows::core::Result<BSTR>) -> String {
    r.map(|b| b.to_string()).unwrap_or_default()
}

fn same(uia: &IUIAutomation, a: &IUIAutomationElement, b: &IUIAutomationElement) -> bool {
    unsafe { uia.CompareElements(a, b) }.is_ok_and(|s| s.as_bool())
}

// [(role, index)] from the window down to the element; index: how many siblings before it have its role
fn path_of(uia: &IUIAutomation, walker: &IUIAutomationTreeWalker, el: &IUIAutomationElement, top: &IUIAutomationElement) -> Vec<(String, u32)> {
    let desktop = unsafe { uia.GetRootElement() }.ok();
    let mut steps = Vec::new();
    let mut cur = el.clone();
    for _ in 0..64 {
        if same(uia, &cur, top) || desktop.as_ref().is_some_and(|d| same(uia, &cur, d)) {
            break;
        }
        let role = role_of(&cur);
        let mut index = 0;
        let mut sib = cur.clone();
        for _ in 0..500 {
            let Ok(s) = (unsafe { walker.GetPreviousSiblingElement(&sib) }) else { break };
            if role_of(&s) == role {
                index += 1;
            }
            sib = s;
        }
        steps.push((role.to_string(), index));
        let Ok(parent) = (unsafe { walker.GetParentElement(&cur) }) else { break };
        cur = parent;
    }
    steps.reverse();
    steps
}

fn nth_child(walker: &IUIAutomationTreeWalker, parent: &IUIAutomationElement, role: &str, index: u32) -> Option<IUIAutomationElement> {
    let mut c = unsafe { walker.GetFirstChildElement(parent) }.ok()?;
    let mut seen = 0;
    for _ in 0..2000 {
        if role_of(&c) == role {
            if seen == index {
                return Some(c);
            }
            seen += 1;
        }
        c = unsafe { walker.GetNextSiblingElement(&c) }.ok()?;
    }
    None
}

// How many of the children have this role, up to `cap`
fn children_with(walker: &IUIAutomationTreeWalker, parent: &IUIAutomationElement, role: &str, cap: usize) -> usize {
    let mut n = 0;
    let mut c = unsafe { walker.GetFirstChildElement(parent) }.ok();
    for _ in 0..2000 {
        let Some(e) = c else { break };
        if role_of(&e) == role {
            n += 1;
            if n >= cap {
                break;
            }
        }
        c = unsafe { walker.GetNextSiblingElement(&e) }.ok();
    }
    n
}

// The path's elements found now from the window down, as far as they go
fn resolve(walker: &IUIAutomationTreeWalker, top: &IUIAutomationElement, path: &[(String, u32)]) -> Vec<IUIAutomationElement> {
    let mut nodes: Vec<IUIAutomationElement> = Vec::new();
    for (role, index) in path {
        let Some(child) = nth_child(walker, nodes.last().unwrap_or(top), role, *index) else { break };
        nodes.push(child);
    }
    nodes
}

// A property's value for a condition (VARIANT owns its BSTR: cleared on drop)
struct Var(VARIANT);

impl Var {
    fn int(n: i32) -> Self {
        let mut v = VARIANT::default();
        unsafe {
            let inner = &mut *v.Anonymous.Anonymous;
            inner.vt = VT_I4;
            inner.Anonymous.lVal = n;
        }
        Var(v)
    }

    fn text(s: &str) -> Self {
        let mut v = VARIANT::default();
        unsafe {
            let inner = &mut *v.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(s));
        }
        Var(v)
    }
}

impl Drop for Var {
    fn drop(&mut self) {
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

fn condition(uia: &IUIAutomation, id: UIA_PROPERTY_ID, v: Var, flags: PropertyConditionFlags) -> Option<IUIAutomationCondition> {
    unsafe { uia.CreatePropertyConditionEx(id, &v.0, flags) }.ok()
}

fn all_of(uia: &IUIAutomation, conds: Vec<IUIAutomationCondition>) -> Option<IUIAutomationCondition> {
    let conds: Vec<Option<IUIAutomationCondition>> = conds.into_iter().map(Some).collect();
    unsafe { uia.CreateAndConditionFromNativeArray(&conds) }.ok()
}

// ---------- recording

// Settings' Record (actionsRecord: {pill, step: its path in the pill, moves, [sample]}): the pill's steps before it run
// ("Getting ready"), then what the user does is recorded until Esc or a click on the status pill (or stop()). The page
// gets actionsRecorded {step, actions[, note]} or {step, error}.
pub fn record(req: Value, settings: Arc<Value>) {
    let step = req["step"].clone();
    {
        let mut g = gate();
        let refused = if g.replaying {
            Some("Record and replay: another one is running")
        } else if g.recording {
            Some("Already recording")
        } else {
            None
        };
        if let Some(e) = refused {
            send(CoreMsg::Reply(recorded(&step, Err(e.into()))));
            return;
        }
        g.recording = true;
    }
    STOP.store(false, Ordering::Relaxed);
    let cancel = CancelToken::new();
    *prep() = Some(cancel.clone());
    let job_step = step.clone();
    let started = spawn_job("actions record", move || {
        gate().recorder = Some(std::thread::current().id());
        let mut end = Ending { step: job_step, result: None };
        end.result = Some(recording(&req, settings, &cancel));
    });
    if !started {
        *prep() = None;
        gate().recording = false;
        send(CoreMsg::Reply(recorded(&step, Err("Couldn't start the recording".into()))));
    }
}

fn recorded(step: &Value, r: Result<(Vec<Value>, bool), String>) -> Value {
    match r {
        Ok((actions, false)) => json!({"op": "actionsRecorded", "step": step, "actions": actions}),
        Ok((actions, true)) => json!({"op": "actionsRecorded", "step": step, "actions": actions, "note": TYPING_LOST}),
        Err(e) => json!({"op": "actionsRecorded", "step": step, "error": e}),
    }
}

// However the recording ends (a panic too): the hooks go back to normal, the status pill goes, the page gets its answer
struct Ending {
    step: Value,
    result: Option<Result<(Vec<Value>, bool), String>>,
}

impl Drop for Ending {
    fn drop(&mut self) {
        hook::record_off();
        *prep() = None;
        {
            let mut g = gate();
            (g.recording, g.recorder) = (false, None);
        }
        send(CoreMsg::ReleaseStuck);
        send(CoreMsg::Command(json!({"cmd": "recording", "on": false})));
        let r = self.result.take().unwrap_or_else(|| Err(format!("The recording failed ({})", crate::brand::LOG_FILE)));
        send(CoreMsg::Reply(recorded(&self.step, r)));
    }
}

fn status_pill(text: &str) {
    send(CoreMsg::Command(json!({"cmd": "recording", "on": true, "text": text})));
}

// Ok: the actions, and whether typing was left out because its focus couldn't be told
fn recording(req: &Value, settings: Arc<Value>, cancel: &CancelToken) -> Result<(Vec<Value>, bool), String> {
    let moves = req["moves"] == true;
    hook::prepare();
    status_pill(GETTING_READY);
    engine::run_before(&req["pill"], &req["step"], settings, &req["sample"], cancel.clone())?;
    if cancel.is_cancelled() || STOP.load(Ordering::Relaxed) {
        return Err("Stopped before recording".into());
    }
    let _com = Com::init();
    let (_, rx) = feed_channel();
    let rx = rx.lock().unwrap_or_else(|e| e.into_inner());
    while rx.try_recv().is_ok() {}
    let mut rec = Recorder::new(automation(), moves);
    rec.warm();
    status_pill(RECORDING);
    hook::record(moves);
    loop {
        if STOP.load(Ordering::Relaxed) {
            // The status pill: what came before the click is still on its way
            hook::record_off();
            while let Ok(r) = rx.try_recv() {
                if matches!(r, Raw::Esc) {
                    break;
                }
                rec.take(r);
            }
            break;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Raw::Esc) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(r) => rec.take(r),
            Err(RecvTimeoutError::Timeout) => rec.settle(false),
        }
    }
    hook::record_off();
    Ok(rec.finish())
}

// Where the keyboard focus went, as UI Automation told it: (tick heard, a password field? None = couldn't tell)
type FocusLog = Arc<Mutex<Vec<(u32, Option<bool>)>>>;

#[implement(IUIAutomationFocusChangedEventHandler)]
struct FocusHeard(FocusLog);

impl IUIAutomationFocusChangedEventHandler_Impl for FocusHeard_Impl {
    fn HandleFocusChangedEvent(&self, sender: Ref<IUIAutomationElement>) -> windows::core::Result<()> {
        let password = sender.ok().ok().and_then(|e| unsafe { e.CachedIsPassword() }.ok()).map(|p| p.as_bool());
        let heard = unsafe { GetTickCount() };
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push((heard, password));
        Ok(())
    }
}

// A key as it was pressed: the window in front and the modifiers then
#[derive(Clone, Copy)]
struct Pressed {
    vk: u16,
    sc: u16,
    time: u32,
    fg: isize,
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    right_alt: bool,
    caps: bool,
}

impl Pressed {
    // Tab, Shift+Tab and Enter move the focus and type nothing: never a password's
    fn moves_focus(&self) -> bool {
        (self.vk == VK_TAB && !(self.ctrl || self.alt || self.win)) || (self.vk == VK_RETURN && !(self.ctrl || self.alt || self.win || self.shift))
    }
}

// Keys typed in a row in one app: one type action
struct Typing {
    app: String,
    keys: Vec<String>,
    start: u32,
    end: u32,
}

struct Scroll {
    root: isize,
    app: String,
    at: (i32, i32),
    delta: i32,
    horizontal: bool,
    start: u32,
    end: u32,
}

enum Chars {
    Text(String),
    Dead(char),
    None,
}

struct Recorder {
    uia: Option<(IUIAutomation, IUIAutomationTreeWalker)>,
    // The focus as heard and the handler hearing it; None: UI Automation can't tell, so no typing is kept
    focus: Option<(FocusLog, IUIAutomationFocusChangedEventHandler)>,
    moves_on: bool,
    actions: Vec<Value>,
    last_end: Option<u32>, // when the last action ended (tick count): the next one's gap
    down: [bool; 256],     // modifiers held
    caps: bool,
    dead: Option<char>,              // a dead key's accent waiting for the next character
    pending: VecDeque<Pressed>,      // keys until their focus can be told (SETTLE): only then do they become text
    lost: bool,                      // a key was left out: its focus was a password field or couldn't be told
    terminals: HashMap<isize, bool>, // top-level window → a terminal (capture::window_terminal), asked once a recording
    typing: Option<Typing>,
    scroll: Option<Scroll>,
    moves: Vec<(i32, i32, u32)>,             // screen px since the last action
    last_click: Option<(u8, i32, i32, u32)>, // the last action is this click: a second press may make it a double click
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if let (Some((uia, _)), Some((_, handler))) = (&self.uia, &self.focus) {
            unsafe {
                let _ = uia.RemoveFocusChangedEventHandler(handler);
            }
        }
    }
}

// Hears every focus move from now on, with whether it's a password field (cached with the event: no call back into
// the app); the first entry is the focus as the recording starts
fn listen(uia: &IUIAutomation) -> Option<(FocusLog, IUIAutomationFocusChangedEventHandler)> {
    let log: FocusLog = Arc::new(Mutex::new(Vec::new()));
    unsafe {
        let cache = uia.CreateCacheRequest().ok()?;
        cache.AddProperty(UIA_IsPasswordPropertyId).ok()?;
        let handler: IUIAutomationFocusChangedEventHandler = FocusHeard(log.clone()).into();
        uia.AddFocusChangedEventHandler(&cache, &handler).ok()?;
        let now = GetTickCount();
        let start = uia.GetFocusedElement().and_then(|e| e.CurrentIsPassword()).ok().map(|p| p.as_bool());
        log.lock().unwrap_or_else(|e| e.into_inner()).push((now, start));
        Some((log, handler))
    }
}

// The keyboard focus is a password field now (an abbreviation's check, hook.rs abbrev, N111); None: UI Automation can't
// tell. On a worker: it asks the app.
pub(crate) fn focus_password() -> Option<bool> {
    let _com = Com::init();
    let (uia, _) = automation()?;
    unsafe { uia.GetFocusedElement().and_then(|e| e.CurrentIsPassword()) }.ok().map(|p| p.as_bool())
}

impl Recorder {
    fn new(uia: Option<(IUIAutomation, IUIAutomationTreeWalker)>, moves_on: bool) -> Self {
        let focus = uia.as_ref().and_then(|(u, _)| listen(u));
        Recorder {
            uia,
            focus,
            moves_on,
            actions: Vec::new(),
            last_end: None,
            down: [false; 256],
            caps: !cfg!(test) && unsafe { GetKeyState(VK_CAPITAL as i32) } & 1 != 0,
            dead: None,
            pending: VecDeque::new(),
            lost: false,
            terminals: HashMap::new(),
            typing: None,
            scroll: None,
            moves: Vec::new(),
            last_click: None,
        }
    }

    // Chromium builds its accessibility tree once a client asks: the window in front is asked now, not at the first click
    fn warm(&self) {
        let Some((uia, _)) = &self.uia else { return };
        unsafe {
            if let (Ok(el), Ok(all)) = (uia.ElementFromHandle(GetForegroundWindow()), uia.CreateTrueCondition()) {
                let _ = el.FindFirst(TreeScope_Descendants, &all);
            }
        }
    }

    fn take(&mut self, r: Raw) {
        match r {
            Raw::Key { vk, sc, up, time, fg } => self.key(vk, sc, up, time, fg),
            Raw::Button { button, x, y, time } => self.click(button, x, y, time),
            Raw::Wheel { delta, horizontal, x, y, time } => self.wheel(delta, horizontal, x, y, time),
            Raw::Move { x, y, time } => self.moved(x, y, time),
            Raw::Esc => {}
        }
    }

    // The actions, and whether typing was left out
    fn finish(mut self) -> (Vec<Value>, bool) {
        self.settle(true);
        self.end_typing();
        self.end_scroll();
        (std::mem::take(&mut self.actions), self.lost) // moves after the last action lead nowhere
    }

    fn push(&mut self, mut a: Value, start: u32, end: u32) {
        a["gap"] = pure::action_gap(self.last_end, start).into();
        self.last_end = Some(end);
        self.last_click = None;
        self.actions.push(a);
    }

    fn end_typing(&mut self) {
        let Some(t) = self.typing.take() else { return };
        if t.keys.is_empty() {
            self.last_end = Some(t.end);
            return;
        }
        self.push(json!({"do": "type", "text": pure::join_keys(&t.keys), "app": t.app}), t.start, t.end);
    }

    fn end_scroll(&mut self) {
        let Some(s) = self.scroll.take().filter(|s| s.delta != 0) else { return };
        let mut a = json!({"do": "scroll", "delta": s.delta, "at": [s.at.0, s.at.1], "app": s.app});
        if s.horizontal {
            a["horizontal"] = true.into();
        }
        self.push(a, s.start, s.end);
    }

    // The pointer's way to the next action, in that action's window
    fn end_moves(&mut self, root: HWND, app: &str) {
        let pts = std::mem::take(&mut self.moves);
        if pts.len() < 2 {
            return;
        }
        let (origin, dpi) = (client_origin(root), dpi_of(root));
        let t0 = pts[0].2;
        let path: Vec<[i32; 3]> = pts
            .iter()
            .map(|&(x, y, t)| {
                let (cx, cy) = pure::to_client((x, y), origin, dpi);
                [cx, cy, t.wrapping_sub(t0).min(3_600_000) as i32]
            })
            .collect();
        let end = pts[pts.len() - 1].2;
        self.push(json!({"do": "move", "path": pure::simplify_path(&path, 2.0), "app": app}), t0, end);
    }

    // Nothing before the first action is kept; a point within 2 px of the last adds nothing
    fn moved(&mut self, x: i32, y: i32, time: u32) {
        let started = !self.actions.is_empty() || self.typing.is_some() || self.scroll.is_some() || !self.pending.is_empty();
        if !self.moves_on || !started || self.moves.last().is_some_and(|&(px, py, _)| (x - px).abs() <= 2 && (y - py).abs() <= 2) {
            return;
        }
        self.moves.push((x, y, time));
    }

    fn click(&mut self, button: u8, x: i32, y: i32, time: u32) {
        let root = root_at(x, y);
        // Rondell's own windows (the status pill that stops the recording) are never recorded
        if root.is_invalid() || win::is_own(root) {
            return;
        }
        // The element first, before the click changes the page; the keys before it go in first
        let el = self.element(x, y, root);
        let d = |v: u16| self.down[v as usize];
        let mods: Vec<&str> = [
            (d(keys::VK_LCONTROL) || d(keys::VK_RCONTROL), "ctrl"),
            (d(keys::VK_LMENU) || d(keys::VK_RMENU), "alt"),
            (d(keys::VK_LSHIFT) || d(keys::VK_RSHIFT), "shift"),
            (d(keys::VK_LWIN) || d(keys::VK_RWIN), "win"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
        self.settle(true);
        let b = match button {
            2 => 1,
            4 => 2,
            _ => 0,
        };
        let (limit, size) = unsafe { (GetDoubleClickTime(), (GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK))) };
        if self.last_click.is_some_and(|prev| pure::double_click(prev, (b, x, y, time), limit, size)) {
            if let Some(a) = self.actions.last_mut() {
                a["count"] = 2.into();
            }
            (self.last_end, self.last_click) = (Some(time), None);
            return;
        }
        let app = exe_of(root);
        self.end_typing();
        self.end_scroll();
        self.end_moves(root, &app);
        let at = pure::to_client((x, y), client_origin(root), dpi_of(root));
        let button = ["left", "right", "middle"][b as usize];
        let mut a = json!({"do": "click", "button": button, "count": 1, "app": app, "win": title_of(root), "at": [at.0, at.1]});
        if !mods.is_empty() {
            a["mods"] = mods.into();
        }
        if let Some(el) = el {
            a["el"] = el;
            a["match"] = "exact".into();
        }
        self.push(a, time, time);
        self.last_click = Some((b, x, y, time));
    }

    // The element under the pointer: the link or button a text or picture belongs to; a container is no element (the
    // click keeps its position only)
    fn element(&self, x: i32, y: i32, root: HWND) -> Option<Value> {
        let (uia, walker) = self.uia.as_ref()?;
        unsafe {
            let mut el = uia.ElementFromPoint(POINT { x, y }).ok()?;
            // Chromium's first answer can be its bare page window while it builds the tree
            for _ in 0..3 {
                let bare = text_of(el.CurrentClassName()).starts_with("Chrome_") && el.CurrentNativeWindowHandle().is_ok_and(|h| !h.is_invalid());
                if !bare {
                    break;
                }
                std::thread::sleep(Duration::from_millis(60));
                el = uia.ElementFromPoint(POINT { x, y }).ok()?;
            }
            if pure::passive_role(role_of(&el)) {
                let mut up = el.clone();
                for _ in 0..3 {
                    let Ok(p) = walker.GetParentElement(&up) else { break };
                    if pure::acting_role(role_of(&p)) {
                        el = p;
                        break;
                    }
                    up = p;
                }
            }
            let role = role_of(&el);
            if !pure::findable_role(role) {
                return None;
            }
            let top = uia.ElementFromHandle(root).ok()?;
            let path: Vec<Value> = path_of(uia, walker, &el, &top).into_iter().map(|(r, i)| json!([r, i])).collect();
            Some(json!({
                "role": role,
                "name": pure::cut_chars(&text_of(el.CurrentName()), 200),
                "id": text_of(el.CurrentAutomationId()),
                "cls": text_of(el.CurrentClassName()),
                "path": path,
            }))
        }
    }

    fn key(&mut self, vk: u16, sc: u16, up: bool, time: u32, fg: isize) {
        if keys::is_modifier(vk) {
            self.down[vk as usize] = !up;
            return;
        }
        if up {
            return;
        }
        if vk == VK_CAPITAL {
            self.caps = !self.caps;
            return;
        }
        let h = HWND(fg as _);
        if h.is_invalid() || win::is_own(h) {
            return;
        }
        let d = |v: u16| self.down[v as usize];
        let k = Pressed {
            vk,
            sc,
            time,
            fg,
            ctrl: d(keys::VK_LCONTROL) || d(keys::VK_RCONTROL),
            alt: d(keys::VK_LMENU) || d(keys::VK_RMENU),
            shift: d(keys::VK_LSHIFT) || d(keys::VK_RSHIFT),
            win: d(keys::VK_LWIN) || d(keys::VK_RWIN),
            right_alt: d(keys::VK_RMENU),
            caps: self.caps,
        };
        self.pending.push_back(k);
        self.settle(false);
    }

    // Keys become text once their focus can be told for the time they were pressed (pure::focus_safe); one whose focus
    // was a password field, or can't be told, or that went to a terminal or remote session (pure::typing_kept) is
    // dropped without ever being turned into text. VS Code and JetBrains IDEs count as terminals: whether their editor or
    // their terminal panel has the focus can't be told from outside, so no typing in them is recorded. all: waits (SETTLE
    // at most) until every key waiting can be told.
    fn settle(&mut self, all: bool) {
        while let Some(&k) = self.pending.front() {
            let now = unsafe { GetTickCount() };
            let keep = match &self.focus {
                _ if k.moves_focus() => Some(true),
                None => Some(false),
                Some((log, _)) => {
                    let safe = pure::focus_safe(&log.lock().unwrap_or_else(|e| e.into_inner()), k.time, now, SETTLE);
                    safe.map(|safe| {
                        let fg = HWND(k.fg as _);
                        let root = win::root_owner(fg);
                        // A process snapshot and EnumWindows: once per window, on this worker (never the hook thread)
                        let terminal = *self.terminals.entry(root.0 as isize).or_insert_with(|| capture::window_terminal(root) != capture::Term::No);
                        key_kept(&key_classes(fg), terminal, safe)
                    })
                }
            };
            match keep {
                None if all => {
                    let left = k.time.wrapping_add(SETTLE).wrapping_sub(now).min(SETTLE);
                    std::thread::sleep(Duration::from_millis(left as u64 + 1));
                }
                None => return,
                Some(keep) => {
                    self.pending.pop_front();
                    if keep {
                        self.typed(k);
                    } else {
                        self.lost = true;
                        self.dead = None;
                        self.end_typing();
                    }
                }
            }
        }
    }

    fn typed(&mut self, k: Pressed) {
        let fg = HWND(k.fg as _);
        let Some(token) = self.token(&k, fg) else { return };
        let app = exe_of(fg);
        let goes_on = self.typing.as_ref().is_some_and(|t| t.app == app && k.time.wrapping_sub(t.end) <= pure::TYPE_PAUSE);
        if !goes_on {
            self.end_typing();
            self.end_scroll();
            self.end_moves(fg, &app);
            self.last_click = None;
            self.typing = Some(Typing { app, keys: Vec::new(), start: k.time, end: k.time });
        }
        if let Some(t) = self.typing.as_mut() {
            t.keys.push(token);
            t.end = k.time;
        }
    }

    // The key in the keys grammar: a character (with Shift, AltGr, a dead key's accent), a named key, or a combo
    fn token(&mut self, k: &Pressed, fg: HWND) -> Option<String> {
        let (vk, ctrl, alt, shift, win) = (k.vk, k.ctrl, k.alt, k.shift, k.win);
        // Alt+Tab switches windows: the next action's own app is brought forward on replay
        if alt && vk == VK_TAB {
            return None;
        }
        let hkl = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(fg, None)) };
        if let Some(name) = pure::send_key_name(vk) {
            self.dead = None;
            return Some(pure::send_combo(ctrl, alt, shift, win, &format!("{{{name}}}")));
        }
        // AltGr is Ctrl+Alt on the layouts that have it: it types a character
        let altgr = ctrl && k.right_alt && !win;
        if !(win || ((ctrl || alt) && !altgr)) {
            match chars(k, shift, altgr, hkl) {
                // A second dead key types the first, as Windows does
                Chars::Dead(c) => return self.dead.replace(c).map(pure::send_char),
                Chars::Text(t) => return Some(compose(self.dead.take(), &t).chars().map(pure::send_char).collect()),
                Chars::None if !altgr => return None, // a media key, a lone dead key's Space…
                Chars::None => {}
            }
        }
        self.dead = None;
        let key = match vk {
            0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_ascii_lowercase().to_string(),
            VK_SPACE => "{Space}".into(),
            _ => match chars(k, false, false, hkl) {
                Chars::Text(t) if t.chars().count() == 1 => t.chars().map(pure::send_char).collect(),
                _ => format!("{{vk{vk:02X}}}"),
            },
        };
        Some(pure::send_combo(ctrl, alt, shift, win, &key))
    }

    fn wheel(&mut self, delta: i32, horizontal: bool, x: i32, y: i32, time: u32) {
        let root = root_at(x, y);
        if root.is_invalid() || win::is_own(root) {
            return;
        }
        self.settle(true);
        if let Some(s) = self
            .scroll
            .as_mut()
            .filter(|s| s.root == root.0 as isize && s.horizontal == horizontal && (s.delta > 0) == (delta > 0) && time.wrapping_sub(s.end) <= SCROLL_PAUSE)
        {
            s.delta += delta;
            s.end = time;
            return;
        }
        let app = exe_of(root);
        self.end_typing();
        self.end_scroll();
        self.end_moves(root, &app);
        self.last_click = None;
        let at = pure::to_client((x, y), client_origin(root), dpi_of(root));
        self.scroll = Some(Scroll { root: root.0 as isize, app, at, delta, horizontal, start: time, end: time });
    }
}

fn chars(k: &Pressed, shift: bool, altgr: bool, hkl: HKL) -> Chars {
    let mut state = [0u8; 256];
    if shift {
        for v in [keys::VK_SHIFT, keys::VK_LSHIFT] {
            state[v as usize] = 0x80;
        }
    }
    if altgr {
        for v in [keys::VK_CONTROL, keys::VK_LCONTROL, keys::VK_MENU, keys::VK_RMENU] {
            state[v as usize] = 0x80;
        }
    }
    if k.caps {
        state[VK_CAPITAL as usize] = 1;
    }
    let mut buf = [0u16; 8];
    // Flag 4: the keyboard's own dead-key state is left alone (the user's next key still gets its accent)
    let n = unsafe { ToUnicodeEx(k.vk as u32, k.sc as u32, &state, &mut buf, 4, Some(hkl)) };
    if n < 0 {
        return char::from_u32(buf[0] as u32).map_or(Chars::None, Chars::Dead);
    }
    let t: String = String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())]).chars().filter(|c| !c.is_control()).collect();
    if t.is_empty() {
        Chars::None
    } else {
        Chars::Text(t)
    }
}

// A dead key's accent on the next character, as the app got it (é); a space, or a character it doesn't go on: as typed
fn compose(dead: Option<char>, text: &str) -> String {
    let Some(d) = dead else { return text.to_string() };
    let mut chars = text.chars();
    let Some(first) = chars.next() else { return d.to_string() };
    if first == ' ' {
        return std::iter::once(d).chain(chars).collect();
    }
    if let Some(mark) = pure::dead_mark(d) {
        let src: Vec<u16> = format!("{first}{mark}").encode_utf16().collect();
        let mut dst = [0u16; 8];
        let n = unsafe { NormalizeString(NormalizationC, &src, Some(&mut dst)) };
        if n > 0 {
            let c = String::from_utf16_lossy(&dst[..(n as usize).min(dst.len())]);
            if c.chars().count() == 1 {
                return c + chars.as_str();
            }
        }
    }
    format!("{d}{text}")
}

// ---------- replay

// The step's actions in order, on the pill's worker. Err: why it stopped, for the status pill.
pub fn replay(step: &Value, vars: &HashMap<String, String>, cancel: &CancelToken) -> Result<(), String> {
    let actions = step["actions"].as_array().cloned().unwrap_or_default();
    if actions.is_empty() {
        return Err("Record and replay: nothing recorded yet".into());
    }
    let speed = pure::action_speed(step["speed"].as_f64().unwrap_or(1.0));
    let moves = step["moves"] == true;
    let _turn = Turn::take()?;
    let _com = Com::init();
    let mut r = Replay { uia: automation(), vars, cancel, speed, front: None, checked: Vec::new() };
    let _watch = Watching::start();
    for a in &actions {
        let kind = a["do"].as_str().unwrap_or("");
        if kind == "move" && !moves {
            continue;
        }
        r.check()?;
        // An element is waited for; other actions keep their recorded pause
        if !(kind == "click" && a["el"].is_object()) {
            r.pause(pure::replay_wait(a["gap"].as_f64().unwrap_or(0.0), speed))?;
        }
        match kind {
            "click" => r.click(a)?,
            "type" => r.typing(a)?,
            "scroll" => r.scroll(a)?,
            "move" => r.moving(a)?,
            _ => {}
        }
    }
    Ok(())
}

// This replay's turn (the gate), given back when it ends
struct Turn;

impl Turn {
    fn take() -> Result<Self, String> {
        let mut g = gate();
        if g.replaying {
            return Err("Record and replay: another one is running".into());
        }
        if g.recording && g.recorder != Some(std::thread::current().id()) {
            return Err("Record and replay: a recording is running".into());
        }
        g.replaying = true;
        Ok(Turn)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        gate().replaying = false;
    }
}

// The hook watches for the user's own input while this lives
struct Watching;

impl Watching {
    fn start() -> Self {
        hook::watch(true);
        Watching
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        hook::watch(false);
    }
}

struct Replay<'a> {
    uia: Option<(IUIAutomation, IUIAutomationTreeWalker)>,
    vars: &'a HashMap<String, String>,
    cancel: &'a CancelToken,
    speed: f64,
    front: Option<String>, // the app the last action ran in
    checked: Vec<isize>,   // windows known to take our input
}

impl Replay<'_> {
    fn check(&self) -> Result<(), String> {
        if self.cancel.is_cancelled() || hook::interrupted() {
            Err(STOPPED.into())
        } else {
            Ok(())
        }
    }

    fn pause(&self, d: Duration) -> Result<(), String> {
        let until = Instant::now() + d;
        loop {
            self.check()?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            self.cancel.sleep(left.min(Duration::from_millis(30)));
        }
    }

    // The app's window, in front: it's brought forward once; if it had the front for the action before and lost it, the
    // replay stops
    fn window(&mut self, app: &str) -> Result<HWND, String> {
        let until = Instant::now() + WAIT;
        let mut asked = false;
        loop {
            self.check()?;
            let fg = unsafe { GetForegroundWindow() };
            if !fg.is_invalid() && !win::is_own(fg) && (app.is_empty() || exe_of(fg) == app) {
                self.front = Some(app.to_string());
                if !self.checked.contains(&(fg.0 as isize)) {
                    match above_us(fg) {
                        Some(false) => self.checked.push(fg.0 as isize),
                        Some(true) => return Err(format!("Record and replay: {app} runs as administrator; {} can't click in it", brand::NAME)),
                        None => return Err(format!("Record and replay: {} can't tell whether {app} takes its input", brand::NAME)),
                    }
                }
                return Ok(fg);
            }
            if self.front.as_deref() == Some(app) {
                return Err(format!("Record and replay: {app} lost focus"));
            }
            if !asked {
                if let Some(h) = app_window(app) {
                    capture::force_foreground(h.0 as isize);
                    asked = true;
                }
            }
            if Instant::now() >= until {
                return Err(if asked { format!("Record and replay: {app} didn't come to the front") } else { format!("Record and replay: {app} isn't open") });
            }
            self.pause(Duration::from_millis(100))?;
        }
    }

    fn refused(app: &str) -> String {
        format!("Record and replay: Windows didn't take the input for {app}")
    }

    // A recorded position in the window's client area, on screen now
    fn at(h: HWND, at: &Value) -> Option<(i32, i32)> {
        let (x, y) = (at[0].as_f64()?, at[1].as_f64()?);
        Some(pure::from_client((x.round() as i32, y.round() as i32), client_origin(h), dpi_of(h)))
    }

    fn click(&mut self, a: &Value) -> Result<(), String> {
        let app = text::field(&a["app"]);
        let mut h = self.window(&app)?;
        let button = match a["button"].as_str() {
            Some("right") => 1,
            Some("middle") => 2,
            _ => 0,
        };
        let count = if a["count"] == 2 { 2 } else { 1 };
        let mut mods = Mods::default();
        for m in a["mods"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            match m {
                "ctrl" => mods.ctrl = Side::Any,
                "alt" => mods.alt = Side::Any,
                "shift" => mods.shift = Side::Any,
                "win" => mods.win = Side::Any,
                _ => {}
            }
        }
        let mut pt = None;
        // The element, waited for; not found in time: the recorded position for "this item" only (another item at
        // that place isn't the first in its list, nor the one with that text)
        if a["el"].is_object() {
            let until = Instant::now() + WAIT;
            while let Some((uia, walker)) = &self.uia {
                pt = self.locate(uia, walker, h, a);
                if pt.is_some() || Instant::now() >= until {
                    break;
                }
                self.pause(POLL)?;
                h = self.window(&app)?;
            }
            let how = a["match"].as_str().unwrap_or("exact");
            if pt.is_none() && how != "exact" {
                return Err(format!("Record and replay: couldn't find {}", what(a, self.vars)));
            }
        }
        // Still in front now that it's found (finding can take a while)
        let h = self.window(&app)?;
        let Some((x, y)) = pt.or_else(|| Self::at(h, &a["at"])) else { return Ok(()) };
        capture::click_at(x, y, button, count, mods).map_err(|_| Self::refused(&app))
    }

    fn locate(&self, uia: &IUIAutomation, walker: &IUIAutomationTreeWalker, h: HWND, a: &Value) -> Option<(i32, i32)> {
        let el = &a["el"];
        let top = unsafe { uia.ElementFromHandle(h) }.ok()?;
        let role = pure::role_id(el["role"].as_str()?)?;
        let path: Vec<(String, u32)> =
            el["path"].as_array().into_iter().flatten().filter_map(|s| Some((s[0].as_str()?.to_string(), s[1].as_u64()? as u32))).collect();
        let found = match a["match"].as_str() {
            Some("first") => first_in_list(uia, walker, &top, role, &path),
            Some("contains") => {
                let t = text::expand_vars(&text::field(&a["text"]), self.vars, false);
                let t = t.trim();
                if t.is_empty() {
                    return None;
                }
                let cond = all_of(
                    uia,
                    vec![
                        condition(uia, UIA_ControlTypePropertyId, Var::int(role), PropertyConditionFlags(0))?,
                        condition(
                            uia,
                            UIA_NamePropertyId,
                            Var::text(t),
                            PropertyConditionFlags(PropertyConditionFlags_IgnoreCase.0 | PropertyConditionFlags_MatchSubstring.0),
                        )?,
                    ],
                )?;
                unsafe { top.FindFirst(TreeScope_Descendants, &cond) }.ok()
            }
            _ => exact(uia, walker, &top, role, el, &path),
        }?;
        point_of(&found, h)
    }

    fn typing(&mut self, a: &Value) -> Result<(), String> {
        let app = text::field(&a["app"]);
        self.window(&app)?;
        capture::send_typing(&text::field(&a["text"])).map_err(|_| Self::refused(&app))
    }

    // In notches (120 each), a moment apart, as a wheel turns
    fn scroll(&mut self, a: &Value) -> Result<(), String> {
        let app = text::field(&a["app"]);
        let h = self.window(&app)?;
        let Some((x, y)) = Self::at(h, &a["at"]) else { return Ok(()) };
        let horizontal = a["horizontal"] == true;
        let mut left = a["delta"].as_f64().unwrap_or(0.0).clamp(-120_000.0, 120_000.0) as i32;
        while left != 0 {
            let d = left.clamp(-120, 120);
            capture::wheel_at(x, y, d, horizontal).map_err(|_| Self::refused(&app))?;
            left -= d;
            if left != 0 {
                self.pause(pure::replay_wait(40.0, self.speed))?;
            }
        }
        Ok(())
    }

    // Along the recorded path at its pace, in steps of about a frame
    fn moving(&mut self, a: &Value) -> Result<(), String> {
        let app = text::field(&a["app"]);
        let h = self.window(&app)?;
        let (origin, dpi) = (client_origin(h), dpi_of(h));
        let points: Vec<(f64, f64, f64)> =
            a["path"].as_array().into_iter().flatten().filter_map(|p| Some((p[0].as_f64()?, p[1].as_f64()?, p[2].as_f64()?))).collect();
        let to = |x: f64, y: f64| pure::from_client((x.round() as i32, y.round() as i32), origin, dpi);
        let mut prev: Option<(f64, f64, f64)> = None;
        for &(x, y, ms) in &points {
            if let Some((px, py, pms)) = prev {
                let span = pure::replay_wait(ms - pms, self.speed);
                let steps = (span.as_millis() / 16).max(1) as u32;
                for k in 1..=steps {
                    self.pause(span / steps)?;
                    let f = k as f64 / steps as f64;
                    let (sx, sy) = to(px + (x - px) * f, py + (y - py) * f);
                    capture::pointer_to(sx, sy).map_err(|_| Self::refused(&app))?;
                }
            } else {
                let (sx, sy) = to(x, y);
                capture::pointer_to(sx, sy).map_err(|_| Self::refused(&app))?;
            }
            prev = Some((x, y, ms));
        }
        Ok(())
    }
}

// `exact`: the element with the role and name (and id, when it has one; when that finds none, without it), the nearest
// to the recorded path of several; with neither name nor id, the path's own element
fn exact(
    uia: &IUIAutomation,
    walker: &IUIAutomationTreeWalker,
    top: &IUIAutomationElement,
    role: i32,
    el: &Value,
    path: &[(String, u32)],
) -> Option<IUIAutomationElement> {
    let (name, id) = (text::field(&el["name"]), text::field(&el["id"]));
    if name.is_empty() && id.is_empty() {
        let nodes = resolve(walker, top, path);
        return nodes.last().filter(|n| nodes.len() == path.len() && pure::role_id(role_of(n)) == Some(role)).cloned();
    }
    let find = |with_id: bool| -> Option<IUIAutomationElement> {
        let mut conds = vec![condition(uia, UIA_ControlTypePropertyId, Var::int(role), PropertyConditionFlags(0))?];
        if !name.is_empty() {
            conds.push(condition(uia, UIA_NamePropertyId, Var::text(&name), PropertyConditionFlags(0))?);
        }
        if with_id {
            conds.push(condition(uia, UIA_AutomationIdPropertyId, Var::text(&id), PropertyConditionFlags(0))?);
        }
        let all = unsafe { top.FindAll(TreeScope_Descendants, &all_of(uia, conds)?) }.ok()?;
        let n = unsafe { all.Length() }.ok()?;
        let found: Vec<IUIAutomationElement> = (0..n.min(20)).filter_map(|i| unsafe { all.GetElement(i) }.ok()).collect();
        if found.len() <= 1 {
            return found.into_iter().next();
        }
        let likeness: Vec<usize> = found.iter().map(|c| pure::path_likeness(path, &path_of(uia, walker, c, top))).collect();
        let best = likeness.iter().enumerate().max_by_key(|(i, l)| (**l, std::cmp::Reverse(*i))).map(|(i, _)| i)?;
        found.into_iter().nth(best)
    };
    if id.is_empty() {
        return find(false);
    }
    find(true).or_else(|| if name.is_empty() { None } else { find(false) })
}

// `first`: the first element with the role in the list the clicked one was in (pure::list_level)
fn first_in_list(
    uia: &IUIAutomation,
    walker: &IUIAutomationTreeWalker,
    top: &IUIAutomationElement,
    role: i32,
    path: &[(String, u32)],
) -> Option<IUIAutomationElement> {
    let mut chain = vec![top.clone()];
    chain.extend(resolve(walker, top, &path[..path.len().saturating_sub(1)]));
    let counts: Vec<usize> = chain.iter().enumerate().map(|(j, n)| path.get(j).map_or(0, |(r, _)| children_with(walker, n, r, 2))).collect();
    let list = &chain[pure::list_level(&counts).min(chain.len() - 1)];
    let cond = condition(uia, UIA_ControlTypePropertyId, Var::int(role), PropertyConditionFlags(0))?;
    unsafe { list.FindFirst(TreeScope_Descendants, &cond) }.ok()
}

// Where to click an element: its centre, scrolled into view first if it's off screen; None when that isn't inside the
// app's window
fn point_of(el: &IUIAutomationElement, h: HWND) -> Option<(i32, i32)> {
    let shown = |r: &RECT| r.right > r.left && r.bottom > r.top;
    unsafe {
        let mut r = el.CurrentBoundingRectangle().ok()?;
        if !shown(&r) || el.CurrentIsOffscreen().is_ok_and(|o| o.as_bool()) {
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId) {
                let _ = p.ScrollIntoView();
                std::thread::sleep(Duration::from_millis(150));
                r = el.CurrentBoundingRectangle().ok()?;
            }
        }
        let mut w = RECT::default();
        GetWindowRect(h, &mut w).ok()?;
        let (x, y) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        (shown(&r) && x >= w.left && x < w.right && y >= w.top && y < w.bottom).then_some((x, y))
    }
}

// ---------- Try it

// The element a click looks for: "Inception" (link), the first link, the link containing "…"
fn what(a: &Value, vars: &HashMap<String, String>) -> String {
    let el = &a["el"];
    let role = pure::role_word(el["role"].as_str().unwrap_or(""));
    let name = text::field(&el["name"]);
    match a["match"].as_str() {
        Some("first") => format!("the first {role}"),
        Some("contains") => {
            let t = text::expand_vars(&text::field(&a["text"]), vars, false);
            format!("the {role} containing \"{}\"", text::clip(t.trim(), 40))
        }
        _ if name.is_empty() => format!("the {role}"),
        _ => format!("\"{}\" ({role})", text::clip(&name, 40)),
    }
}

// One line per action, for Try it's trace
pub fn dry_lines(step: &Value, vars: &HashMap<String, String>) -> Vec<String> {
    let actions = step["actions"].as_array().cloned().unwrap_or_default();
    if actions.is_empty() {
        return vec!["Nothing recorded yet".into()];
    }
    let moves = step["moves"] == true;
    let mut lines = Vec::new();
    for a in &actions {
        let app = text::field(&a["app"]);
        let inn = if app.is_empty() { String::new() } else { format!(" in {app}") };
        match a["do"].as_str().unwrap_or("") {
            "click" => {
                let verb = match (a["button"].as_str(), a["count"] == 2) {
                    (Some("right"), _) => "right-click",
                    (Some("middle"), _) => "middle-click",
                    (_, true) => "double-click",
                    _ => "click",
                };
                // Ctrl+click: the keys held, as the page names them
                let held: String = a["mods"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| match m.as_str()? {
                        "ctrl" => Some("Ctrl+"),
                        "alt" => Some("Alt+"),
                        "shift" => Some("Shift+"),
                        "win" => Some("Win+"),
                        _ => None,
                    })
                    .collect();
                let verb = format!("{held}{verb}");
                if !a["el"].is_object() {
                    let (x, y) = (a["at"][0].as_f64().unwrap_or(0.0), a["at"][1].as_f64().unwrap_or(0.0));
                    lines.push(format!("Would {verb} at {x}, {y}{inn} (position only)"));
                    continue;
                }
                lines.push(format!("Would {verb} {}{inn}", what(a, vars)));
            }
            "type" => {
                let n = key_count(&text::field(&a["text"]));
                lines.push(format!("Would type {n} key{}{inn}", if n == 1 { "" } else { "s" }));
            }
            "scroll" => {
                let up = a["delta"].as_f64().unwrap_or(0.0) > 0.0;
                let dir = match (a["horizontal"] == true, up) {
                    (true, true) => "right",
                    (true, false) => "left",
                    (false, true) => "up",
                    (false, false) => "down",
                };
                lines.push(format!("Would scroll {dir}{inn}"));
            }
            "move" if moves => {
                let path = a["path"].as_array();
                let ms = |p: Option<&Value>| p.and_then(|p| p[2].as_f64()).unwrap_or(0.0);
                let span = ms(path.and_then(|p| p.last())) - ms(path.and_then(|p| p.first()));
                lines.push(format!("Would move the mouse ({:.1} s)", span.max(0.0) / 1000.0));
            }
            _ => {}
        }
    }
    lines
}

fn key_count(spec: &str) -> usize {
    keys::parse_send(spec)
        .items
        .iter()
        .map(|i| match i {
            SendItem::Key { count, .. }
            | SendItem::StepKey { count, .. }
            | SendItem::Char { count, .. }
            | SendItem::Click { count, .. }
            | SendItem::Wheel { count, .. } => *count as usize,
            SendItem::Unicode(_) | SendItem::Asc(_) => 1,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reads the open windows' ids only, nothing comes to the front
    #[test]
    fn aumid_finds_only_its_app() {
        assert_eq!(aumid_window("Rondell.NoSuchApp_0000000000000!App"), None);
        unsafe extern "system" fn each(h: HWND, data: LPARAM) -> BOOL {
            let ids = &mut *(data.0 as *mut Vec<String>);
            if on_taskbar(h) {
                ids.extend(window_aumid(h).filter(|i| !i.is_empty()));
                ids.extend(process_aumid(h));
            }
            BOOL(1)
        }
        let mut ids: Vec<String> = Vec::new();
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let _ = EnumWindows(Some(each), LPARAM(&mut ids as *mut _ as isize));
            if com {
                CoUninitialize();
            }
        }
        for id in ids {
            assert!(aumid_window(&id).is_some() && aumid_window(&id.to_uppercase()).is_some(), "{id}");
        }
    }

    #[test]
    fn try_it_lines() {
        let step = json!({"type": "actions", "moves": false, "actions": [
            {"do": "click", "button": "left", "count": 1, "app": "chrome.exe", "at": [10, 20], "match": "exact",
             "el": {"role": "Hyperlink", "name": "Inception", "path": [["Document", 0], ["Hyperlink", 3]]}},
            {"do": "click", "button": "left", "count": 2, "app": "chrome.exe", "at": [10, 20], "match": "first", "el": {"role": "ListItem", "name": "x"}},
            {"do": "click", "button": "right", "count": 1, "app": "chrome.exe", "at": [1, 2], "match": "contains", "text": "{selection} (2010)", "el": {"role": "Hyperlink", "name": "y"}},
            {"do": "type", "text": "hi{Backspace 2}^v{Enter}", "app": "notepad.exe"},
            {"do": "scroll", "delta": -240, "at": [5, 5], "app": "notepad.exe"},
            {"do": "move", "path": [[0, 0, 100], [9, 9, 1300]], "app": "game.exe"},
            {"do": "click", "button": "left", "count": 1, "app": "game.exe", "at": [120, 340]},
            {"do": "click", "button": "left", "count": 1, "app": "explorer.exe", "at": [1, 2], "mods": ["ctrl", "shift"], "el": {"role": "ListItem", "name": "a.txt"}},
        ]});
        let vars: HashMap<String, String> = [("selection".to_string(), "Inception".to_string())].into_iter().collect();
        assert_eq!(
            dry_lines(&step, &vars),
            [
                "Would click \"Inception\" (link) in chrome.exe",
                "Would double-click the first list item in chrome.exe",
                "Would right-click the link containing \"Inception (2010)\" in chrome.exe",
                "Would type 6 keys in notepad.exe",
                "Would scroll down in notepad.exe",
                "Would click at 120, 340 in game.exe (position only)",
                "Would Ctrl+Shift+click \"a.txt\" (list item) in explorer.exe",
            ]
        );
        let mut moving = step.clone();
        moving["moves"] = true.into();
        assert_eq!(dry_lines(&moving, &vars)[5], "Would move the mouse (1.2 s)");
        assert_eq!(dry_lines(&json!({"type": "actions"}), &vars), ["Nothing recorded yet"]);
    }

    #[test]
    fn typing_into_terminals_isnt_recorded() {
        let kept = |class: &str, exe: &str| key_kept(&[class.into(), class.into()], capture::term_hosting(class, exe, false) != capture::Term::No, true);
        assert!(!kept("Chrome_WidgetWin_1", "code.exe"), "VS Code: its terminal panel can't be told from its editor");
        assert!(!kept("SunAwtFrame", "idea64.exe"));
        assert!(!kept("Chrome_WidgetWin_1", "tabby.exe"));
        assert!(!kept("ConsoleWindowClass", "cmd.exe"));
        assert!(!kept("org.wezfurlong.wezterm", "wezterm-gui.exe"));
        assert!(kept("Notepad", "notepad.exe"));
        assert!(kept("Chrome_WidgetWin_1", "chrome.exe"));
        // A terminal window inside another app's: its root isn't one, its class is
        let inside = |focus: &str| key_kept(&["WindowsForms10.Window.8.app.0.1".into(), "WindowsForms10.Window.8.app.0.1".into(), focus.into()], false, true);
        for focus in ["PuTTY", "ConsoleWindowClass", "mintty", "VirtualConsoleClass", "PseudoConsoleWindow", "org.wezfurlong.wezterm"] {
            assert!(!inside(focus), "{focus}");
        }
        assert!(inside("WindowsForms10.EDIT.app.0.1"));
        assert!(key_kept(&["Notepad".into(), "Notepad".into(), "RichEditD2DPT".into()], false, true));
        assert!(!key_kept(&["Notepad".into(), "Notepad".into(), "RichEditD2DPT".into()], false, false), "its focus can't be vouched for");
    }

    #[test]
    fn dead_keys_compose() {
        assert_eq!((compose(None, "e"), compose(Some('´'), "e"), compose(Some('¨'), "u")), ("e".to_string(), "é".to_string(), "ü".to_string()));
        assert_eq!((compose(Some('´'), " "), compose(Some('´'), "q")), ("´".to_string(), "´q".to_string()), "a space types the accent; no é-like letter: both");
    }
}
