// Windows' own context menu for a Find files row's file (its row act "menu"). Its entries are shell extensions, other
// programs' code, so (as N53's PDF filter) they never run in Rondell: `rondell.exe --shellmenu` is a process of its own,
// given the file on stdin ({path, x, y}: screen px), never on its command line. It fills the menu, says so ({shown}),
// shows it at the point once Rondell answers "go", says when it closes ({picked}), runs the pick, and stays while what
// the pick opened holds the shell's process reference (a Properties window) and a window of it is on screen, then ends.
// The bar keeps the foreground until the menu takes it (and the bar closes); a bar closed before Rondell's go ends the
// helper (cancel), and a menu that can't take the foreground isn't shown. Not for a program (rowacts::row_acts, N54):
// its Open and Run as administrator would start it.
use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Write},
    os::windows::{ffi::OsStrExt, io::AsRawHandle, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use windows::{
    core::{w, Interface, BOOL, HSTRING, PCSTR, PCWSTR},
    Win32::{
        Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            Com::{CoInitializeEx, IBindCtx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE},
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
            },
            LibraryLoader::GetModuleHandleW,
            Threading::{GetCurrentProcess, GetCurrentProcessId, TerminateProcess, CREATE_NO_WINDOW},
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT},
            Shell::{
                BHID_SFUIObject, IContextMenu, IContextMenu2, IContextMenu3, IShellItem, SHCreateItemFromParsingName, SHCreateThreadRef, CMF_EXTENDEDVERBS,
                CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, SEE_MASK_ASYNCOK, SEE_MASK_UNICODE,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, EnumWindows,
                GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible, MsgWaitForMultipleObjects, PeekMessageW, PostMessageW, RegisterClassW,
                SetForegroundWindow, TrackPopupMenuEx, TranslateMessage, MSG, PM_REMOVE, QS_ALLINPUT, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON,
                WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
};

use crate::core::spawn_job;

use super::rowacts::{row_acts, PROGRAM};

// The menu's command ids: the shell's entries from FIRST
const FIRST: u32 = 1;
const LAST: u32 = 0x7FFF;
// The helper is ended when its menu isn't up OPEN_WAIT after it started (an extension slow or hung filling it: the bar
// still waits for it), or still up MENU_WAIT after it showed (one hung in a submenu, or a menu nobody looks at)
const OPEN_WAIT: Duration = Duration::from_secs(5);
const MENU_WAIT: Duration = Duration::from_secs(120);
// The helper shows no menu when Rondell's "go" (sent once it keeps the helper as the bar closes) doesn't come this soon
const GO_WAIT: Duration = Duration::from_secs(2);
// A menu closed without a pick: its answer waits this long at most for the helper to end
const GONE_WAIT: Duration = Duration::from_secs(1);
// After the pick, the helper ends once no window of it was on screen this long, even with the shell's reference held
// (an extension that keeps it with nothing to show); a Properties window the user has open keeps it
const ALONE: Duration = Duration::from_secs(60);
// The pick's InvokeCommand may never return (a hung extension): the helper ends once no window of it was on screen this
// long since the pick, wherever it is
const PICKED_WAIT: Duration = Duration::from_secs(600);

#[link(name = "shlwapi")]
// (shcore.dll exports it; no SDK import library has it, so it's bound by name)
#[link(name = "shcore", kind = "raw-dylib")]
extern "system" {
    // What SHGetInstanceExplorer hands a shell extension that outlives its call (not in windows-rs)
    fn SetProcessReference(punk: *mut core::ffi::c_void);
}

// --- In Rondell (a worker) ---

// The helpers started whose menu isn't up yet: each one's process handle (as a number: it crosses threads) and whether
// it said its menu is showing. The bar keeps the foreground until then; when it closes first, they're ended (cancel).
static OPENING: Mutex<Vec<(isize, Arc<AtomicBool>)>> = Mutex::new(Vec::new());

// The bar closed (UiEvent::Cancel): a helper whose menu isn't up yet is ended, as it couldn't take the foreground now.
// One whose menu is up has it, and the bar closed because of that: its pick acts on the file alone.
pub fn cancel() {
    OPENING.lock().unwrap_or_else(|e| e.into_inner()).retain(|(h, shown)| {
        if shown.load(Ordering::SeqCst) {
            return true;
        }
        unsafe {
            let _ = TerminateProcess(HANDLE(*h as _), 1);
        }
        false
    });
}

// Starts the helper on the file at `at` and waits for the menu to close. {picked}: an entry was chosen (the helper runs
// it on its own); false too when the bar closed before the menu was up (cancel).
pub fn show(path: &Path, at: (i32, i32)) -> Result<Value, String> {
    if !row_acts(path).menu {
        return Err(PROGRAM.into());
    }
    let exe = std::env::current_exe().map_err(|_| "Couldn't start".to_string())?;
    let mut child = Command::new(exe)
        .arg("--shellmenu")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| {
            crate::log(&format!("row acts: the menu helper didn't start: {e}"));
            "Couldn't start".to_string()
        })?;
    // It ends with Rondell, crash included
    let tied = job()
        .ok_or_else(|| "no job object".to_string())
        .and_then(|j| unsafe { AssignProcessToJobObject(j, HANDLE(child.as_raw_handle())) }.map_err(|e| e.message()));
    if let Err(e) = tied {
        crate::log(&format!("row acts: the menu helper can't be tied to Rondell ({e})"));
        let _ = child.kill();
        let _ = child.wait();
        return Err("Couldn't start".into());
    }
    // Rondell has the foreground (the bar): the helper may take it, so its menu gets the keys and closes on a click away
    unsafe {
        let _ = AllowSetForegroundWindow(child.id());
    }
    let req = json!({"path": path.to_string_lossy(), "x": at.0, "y": at.1});
    let me = child.as_raw_handle() as isize;
    let up = Arc::new(AtomicBool::new(false));
    OPENING.lock().unwrap_or_else(|e| e.into_inner()).push((me, up.clone()));
    let mut stdin = child.stdin.take();
    let sent = stdin.as_mut().is_some_and(|s| writeln!(s, "{req}").and_then(|_| s.flush()).is_ok());
    // Its lines come through a reader of their own, so a helper that hangs is waited for only so long
    let (tx, lines) = mpsc::channel();
    if let (Some(out), Some(go)) = (child.stdout.take(), stdin) {
        spawn_job("menu helper", move || relay(BufReader::new(out), go, &up, tx));
    }
    let next = |wait| lines.recv_timeout(wait).unwrap_or_default();
    let mut v = if sent { next(OPEN_WAIT) } else { Value::Null };
    // Still listed unless cancel ended it (the handle stays valid while it's listed: `child` outlives it)
    let listed = {
        let mut o = OPENING.lock().unwrap_or_else(|e| e.into_inner());
        let at = o.iter().position(|(h, _)| *h == me);
        at.map(|i| o.remove(i)).is_some()
    };
    if !listed {
        return Ok(json!({"picked": false}));
    }
    let shown = v["shown"] == true;
    if shown {
        v = next(MENU_WAIT);
    }
    // The helper goes on alone: what the pick opened may stay a while
    match v["picked"].as_bool() {
        Some(picked) => {
            // Nothing picked: the helper ends at once, its window handing the foreground on; answered after that, so the
            // bar's window gets it back from whoever has it then (App::give_back_front)
            let until = Instant::now() + GONE_WAIT;
            while !picked && child.try_wait().is_ok_and(|s| s.is_none()) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(json!({"picked": picked}))
        }
        None => {
            let _ = child.kill();
            Err(if shown { "The menu stopped answering" } else { "The menu didn't open" }.into())
        }
    }
}

// The helper's lines to `tx`. {shown} marks it up first and only then tells it to go on (take the foreground, which
// closes the bar): a cancel before that still ends it, one after keeps it
fn relay(out: impl BufRead, mut go: impl Write, up: &AtomicBool, tx: mpsc::Sender<Value>) {
    for line in out.lines() {
        let Ok(line) = line else { break };
        let v = serde_json::from_str::<Value>(&line).unwrap_or_default();
        if v["shown"] == true {
            up.store(true, Ordering::SeqCst);
            let _ = writeln!(go, "go").and_then(|_| go.flush());
        }
        if tx.send(v).is_err() {
            break;
        }
    }
}

// The menu helpers' job object: it kills a helper when Rondell's handle closes (Rondell exits or crashes); what a pick
// starts (an app the file opens in) breaks away from it and stays. Never closed before that.
fn job() -> Option<HANDLE> {
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    JOB.get_or_init(|| new_job().map(|j| j.0 as usize)).map(|h| HANDLE(h as _))
}

fn new_job() -> Option<HANDLE> {
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as _, size).ok()?;
        Some(job)
    }
}

// --- The helper (`rondell.exe --shellmenu`) ---

thread_local! {
    // The menu up now, for its owner window's submenu messages (Open with, Send to fill in as they open)
    static MENU: RefCell<Option<(Option<IContextMenu3>, Option<IContextMenu2>)>> = const { RefCell::new(None) };
}

// The shell's process reference count (SHCreateThreadRef): the helper ends when it's back to 0
static REFS: AtomicI32 = AtomicI32::new(0);

pub fn shell_menu_helper() {
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    let req: Value = serde_json::from_str(&line).unwrap_or_default();
    let at = (req["x"].as_i64().unwrap_or(0) as i32, req["y"].as_i64().unwrap_or(0) as i32);
    let mut said = false;
    let mut say = |line: Value| {
        said = true;
        let mut out = std::io::stdout();
        let _ = writeln!(out, "{line}").and_then(|_| out.flush());
    };
    let go = || heard(BufReader::new(std::io::stdin()), GO_WAIT);
    let shown = unsafe { menu(Path::new(req["path"].as_str().unwrap_or("")), at, &mut say, go) };
    if shown.is_err() && !said {
        let mut out = std::io::stdout();
        let _ = writeln!(out, "{}", json!({"failed": true})).and_then(|_| out.flush());
    }
}

// Whether "go" comes on `input` within `wait` (read on a thread of its own: a pipe read has no timeout)
fn heard(mut input: impl BufRead + Send + 'static, wait: Duration) -> bool {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = input.read_line(&mut line);
        let _ = tx.send(line);
    });
    rx.recv_timeout(wait).is_ok_and(|l| l.trim() == "go")
}

unsafe fn menu(path: &Path, (x, y): (i32, i32), say: &mut impl FnMut(Value), go: impl FnOnce() -> bool) -> windows::core::Result<()> {
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    let mut keep = None;
    SHCreateThreadRef(REFS.as_ptr(), &mut keep)?;
    if let Some(k) = &keep {
        SetProcessReference(k.as_raw());
    }
    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
    let name = HSTRING::from(crate::brand::SHELL_MENU_CLASS);
    let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: PCWSTR(name.as_ptr()), ..Default::default() };
    RegisterClassW(&class);
    // Never shown: it owns the menu and gets its messages
    let owner = CreateWindowExW(WS_EX_TOOLWINDOW, &name, w!(""), WS_POPUP, x, y, 0, 0, None, None, Some(instance), None)?;
    let file: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(file.as_ptr()), None::<&IBindCtx>)?;
    let cm: IContextMenu = item.BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject)?;
    let h = CreatePopupMenu()?;
    // Shift held: the extended entries, as Explorer shows them
    let flags = CMF_NORMAL | if GetAsyncKeyState(VK_SHIFT.0 as i32) < 0 { CMF_EXTENDEDVERBS } else { 0 };
    let filled = cm.QueryContextMenu(h, 0, FIRST, LAST, flags).ok();
    let mut picked = false;
    if filled.is_ok() {
        MENU.with(|m| *m.borrow_mut() = Some((cm.cast().ok(), cm.cast().ok())));
        // Said before the menu takes the foreground, which closes the bar; Rondell's go comes once it keeps the helper
        // then (cancel). None within GO_WAIT: no menu
        say(json!({"shown": true}));
        // A menu without the foreground gets no keys and never closes on a click away, so none then (the bar closed
        // first, by Escape or a click elsewhere, and Rondell no longer had the foreground to give): {picked: false}
        let front = go() && (SetForegroundWindow(owner).as_bool() || GetForegroundWindow() == owner);
        let cmd = if front { TrackPopupMenuEx(h, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, x, y, owner, None).0 as u32 } else { 0 };
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        picked = (FIRST..=LAST).contains(&cmd);
        say(json!({"picked": picked}));
        if picked {
            // Ended at once (no unloading of the extension that hangs it), the main thread wherever it is
            std::thread::spawn(|| {
                until_alone(PICKED_WAIT, Duration::from_secs(1), shows_a_window);
                let _ = TerminateProcess(GetCurrentProcess(), 0);
            });
            let id = (cmd - FIRST) as usize;
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE | SEE_MASK_ASYNCOK,
                hwnd: owner,
                lpVerb: PCSTR(id as *const u8),
                lpVerbW: PCWSTR(id as *const u16),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: POINT { x, y },
                ..Default::default()
            };
            let _ = cm.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO);
        }
        MENU.with(|m| *m.borrow_mut() = None);
    }
    let _ = DestroyMenu(h);
    SetProcessReference(std::ptr::null_mut());
    drop((cm, item, keep));
    // Nothing picked: its owner goes now, so it doesn't hold the foreground while an extension keeps the helper (ALONE)
    if !picked {
        let _ = DestroyWindow(owner);
    }
    // What the pick opened (a Properties window, a copy's progress) took its own reference and holds it while it's up;
    // one that holds it with no window on screen for ALONE ends with the helper
    let mut msg = MSG::default();
    let mut seen = Instant::now();
    while REFS.load(Ordering::SeqCst) > 0 && seen.elapsed() < ALONE {
        MsgWaitForMultipleObjects(None, false, 250, QS_ALLINPUT);
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if shows_a_window() {
            seen = Instant::now();
        }
    }
    if picked {
        let _ = DestroyWindow(owner);
    }
    filled
}

// Returns once `shows` has been false for `wait`, asked every `step`
fn until_alone(wait: Duration, step: Duration, shows: impl Fn() -> bool) {
    let mut seen = Instant::now();
    while seen.elapsed() < wait {
        std::thread::sleep(step);
        if shows() {
            seen = Instant::now();
        }
    }
}

// Whether a window of the helper (any thread's: a Properties window runs on its own) is on screen
fn shows_a_window() -> bool {
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == GetCurrentProcessId() && IsWindowVisible(h).as_bool() {
            *(lp.0 as *mut bool) = true;
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut found = false;
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut bool as isize));
    }
    found
}

// The owner window: the menu's submenu and drawing messages go to the shell's menu (IContextMenu3, else 2)
unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        let menu = MENU.with(|m| m.borrow().clone());
        match menu {
            Some((Some(m3), _)) => {
                let mut r = LRESULT(0);
                if m3.HandleMenuMsg2(msg, wp, lp, Some(&mut r)).is_ok() {
                    return r;
                }
            }
            Some((None, Some(m2))) if m2.HandleMenuMsg(msg, wp, lp).is_ok() => {
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(h, msg, wp, lp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{Foundation::CloseHandle, System::JobObjects::QueryInformationJobObject};

    // The helper's job: what's in it ends when the handle closes (Rondell's exit); what it starts may break away
    #[test]
    fn the_helper_ends_with_rondell() {
        let job = new_job().unwrap();
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        unsafe { QueryInformationJobObject(Some(job), JobObjectExtendedLimitInformation, &mut info as *mut _ as _, size, None) }.unwrap();
        assert_eq!(info.BasicLimitInformation.LimitFlags, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK);
        // cmd waits on its stdin, as the helper on a hung extension
        let mut child = Command::new("cmd").arg("/k").stdin(Stdio::piped()).stdout(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap();
        unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) }.unwrap();
        assert!(child.try_wait().unwrap().is_none());
        unsafe { CloseHandle(job) }.unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(child.try_wait().unwrap().is_some(), "killed with the job");
    }

    // The bar closing ends a helper whose menu isn't up yet (cmd waiting on its stdin stands in for one), never one whose
    // menu is: that one has the foreground
    #[test]
    fn the_bar_closing_ends_a_menu_not_up_yet() {
        let start = || Command::new("cmd").arg("/k").stdin(Stdio::piped()).stdout(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap();
        let (mut waiting, mut up) = (start(), start());
        let entry = |c: &std::process::Child, shown| (c.as_raw_handle() as isize, Arc::new(AtomicBool::new(shown)));
        OPENING.lock().unwrap().extend([entry(&waiting, false), entry(&up, true)]);
        cancel();
        let until = Instant::now() + Duration::from_secs(5);
        while waiting.try_wait().unwrap().is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(waiting.try_wait().unwrap().is_some(), "ended");
        assert!(up.try_wait().unwrap().is_none(), "its menu is up: kept");
        assert_eq!(OPENING.lock().unwrap().len(), 1, "the one kept is still show()'s to take");
        OPENING.lock().unwrap().clear();
        let _ = up.kill();
    }

    // The helper's go is written only once {shown} marked it up (what cancel reads), once, and for no other line
    #[test]
    fn the_go_comes_once_the_helper_is_kept() {
        // What it was told, and whether a write came while it wasn't up
        struct Go<'a>(&'a AtomicBool, Vec<u8>, bool);
        impl Write for Go<'_> {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.2 |= !self.0.load(Ordering::SeqCst);
                self.1.extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let up = AtomicBool::new(false);
        let mut go = Go(&up, Vec::new(), false);
        let (tx, lines) = mpsc::channel();
        relay(&b"{\"failed\":true}\n"[..], &mut go, &up, tx.clone());
        assert!(go.1.is_empty() && !up.load(Ordering::SeqCst), "no menu: no go");
        relay(&b"{\"shown\":true}\n{\"picked\":false}\n"[..], &mut go, &up, tx);
        assert_eq!((go.1.as_slice(), go.2), (&b"go\n"[..], false), "after it's up");
        assert_eq!(lines.try_iter().collect::<Vec<_>>(), [json!({"failed": true}), json!({"shown": true}), json!({"picked": false})]);
    }

    // The helper shows its menu only on a go within the wait: a closed pipe, another line or one too late is no menu
    #[test]
    fn the_helper_waits_for_go_only_so_long() {
        let wait = Duration::from_secs(2);
        assert!(heard(&b"go\n"[..], wait));
        assert!(!heard(&b""[..], wait) && !heard(&b"{}\n"[..], wait));
        struct Late;
        impl std::io::Read for Late {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                std::thread::sleep(Duration::from_secs(20));
                b[..3].copy_from_slice(b"go\n");
                Ok(3)
            }
        }
        // Its line comes long after any wait for a core: one that waited for it takes the whole 20 s
        let t = Instant::now();
        assert!(!heard(BufReader::new(Late), Duration::from_millis(50)));
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    // The deadline after a pick runs from the last time a window of the helper showed
    #[test]
    fn a_hung_pick_ends_once_alone() {
        let (wait, step) = (Duration::from_millis(60), Duration::from_millis(5));
        let t = Instant::now();
        until_alone(wait, step, || false);
        assert!(t.elapsed() >= wait && t.elapsed() < Duration::from_secs(2));
        let asked = std::cell::Cell::new(0);
        let t = Instant::now();
        until_alone(wait, step, || {
            asked.set(asked.get() + 1);
            asked.get() <= 30
        });
        assert!(asked.get() > 30 && t.elapsed() >= step * 30 + wait, "a window kept it");
    }
}
