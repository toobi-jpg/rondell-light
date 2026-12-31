// API keys are only handed to the page on request ("keyValue") and are never logged.
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use slint::Timer;
use windows::{
    core::{w, Interface, PCWSTR, PWSTR},
    Win32::{
        Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL, HWND, RECT},
        Security::Cryptography::{
            CryptBinaryToStringW, CryptProtectData, CryptStringToBinaryW, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB, CRYPT_STRING,
            CRYPT_STRING_BASE64, CRYPT_STRING_NOCRLF,
        },
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
            Registry::{
                RegCloseKey, RegEnumValueW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_NOEXPAND,
                RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
            },
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
            FOS_NODEREFERENCELINKS, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
        },
        UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SW_RESTORE},
    },
};

use crate::{
    app::{with, Msg},
    comp::{Comp, R},
    core::{self, keycatch, UiEvent},
    icons, look,
    panel::{Kind, Panel, Recovery},
    paths, pure, sound, store, win,
};

// Logical px
const W: f32 = 1360.0;
const H: f32 = 900.0;
// The window's corners: settings.css's --r5, which the page clips itself to
const RADIUS: f32 = 14.0;
// The welcome window's focus (core opens it at a fresh install's start; pill ids have no colon) and its smaller window
pub const WELCOME: &str = ":welcome";
const WELCOME_W: f32 = 1080.0;
const WELCOME_H: f32 = 680.0;

pub const PAGE: Kind = Kind {
    class: w!("Rondell.Settings"),
    title: w!("Rondell"),
    scheme: "settings",
    query: "",
    // A normal app window: a taskbar button, and other programs can go above it
    topmost: false,
    page: Msg::SettingsPage,
    close: || Msg::CloseSettings,
    // index.html's own policy: only the providers' hosts (the page checks keys there)
    csp: "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; font-src 'self'; connect-src https://api.anthropic.com https://generativelanguage.googleapis.com https://api.openai.com https://api.typesafe.ai; base-uri 'none'; form-action 'none'; object-src 'none'",
    assets: "settings",
    template: false,
    files: |_| true,
    drops: None,
    links: true,
    minimized: Some(Msg::SettingsMinimized),
    failed: |a| a.settings_mut().webview_failed(),
    private: false,
    esc_closes: false,
};

const SYSTEM_ENV: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");

pub struct Settings {
    page: Panel,
    open: bool, // shown, or out of the way for a recording (hidden)
    rect: R,    // the window, in screen px
    scale: f32,
    idle_since: Option<Instant>,
    focus: Option<String>,            // the pill whose editor the page opens once it has loaded
    ready: bool,                      // the page asked for its settings ("load"), so it takes ops
    kept: bool,                       // closed with the page loaded and hidden, so a reopen shows it instead of loading it again
    save_failed: bool,                // the page's last save couldn't be written
    closing: Option<Instant>,         // Alt+F4 asked the page to close (it saves first); closed anyway at this time
    hidden: bool,                     // open but out of the way while a Record and replay step records
    covered: Option<R>,               // the window's place while the gesture recorder covers its monitor
    small: bool,                      // opened at the welcome's smaller size
    catch: Option<keycatch::Catcher>, // the key catch while a hotkey recorder is open
    catches: u64,                     // the last key catch's gen
    mode: &'static str,               // "light" or "dark": what the open window shows (pure::settings_mode)
    no_blur: Option<&'static str>,    // why the floating UI can't blur the desktop, for the page's note (win::blur_off)
}

impl Settings {
    pub fn new(comp: &Comp) -> windows::core::Result<Self> {
        let page = Panel::new(&PAGE)?;
        Ok(Self {
            page,
            open: false,
            rect: R::default(),
            scale: 1.0,
            idle_since: None,
            focus: None,
            ready: false,
            kept: false,
            save_failed: false,
            closing: None,
            hidden: false,
            covered: None,
            small: false,
            catch: None,
            catches: 0,
            mode: "dark",
            no_blur: comp.no_blur(),
        })
    }

    fn screen_rect(&self) -> RECT {
        let (x, y) = (self.rect.x.round() as i32, self.rect.y.round() as i32);
        RECT { left: x, top: y, right: x + self.rect.w.round() as i32, bottom: y + self.rect.h.round() as i32 }
    }

    // `pill`: open that pill's editor (a right click in the ring). false: there's no WebView2 to show it in.
    pub fn open(&mut self, pill: Option<&str>) -> bool {
        if !self.open {
            self.ready = false;
            self.focus = None;
            self.hidden = false;
        }
        // Minimized (or closed while it was): restored before it's placed, else it comes back where it was
        if unsafe { IsIconic(self.page.hwnd) }.as_bool() {
            unsafe {
                let _ = ShowWindow(self.page.hwnd, SW_RESTORE);
            }
        }
        self.hide(false); // the tray's Settings while a step records
        if let Some(id) = pill {
            // A page still loading gets it with "loaded"
            if self.ready {
                self.reply(json!({"op": "focus", "pill": id}));
            } else {
                self.focus = Some(id.to_string());
            }
        }
        if !self.open {
            let (work, scale) = look::zoomed(win::cursor_monitor());
            self.small = pill == Some(WELCOME);
            self.rect = window_rect(work, scale, self.small);
            self.scale = scale;
            self.mode = mode_of(&store::snapshot());
            self.open = true;
            self.place_page();
            if self.kept {
                // The page answers "shown" by starting over as if loaded and asking for its settings ("load") again;
                // sent before it's visible, so the old page's last state isn't drawn first
                self.page.mark_load();
                self.reply(json!({"op": "shown", "mode": self.mode, "noBlur": self.no_blur, "look": look_json()}));
                self.page.show(true);
            } else {
                if !self.page.load(Path::new("index.html")) {
                    self.close(); // no WebView2
                    return false;
                }
                self.page.show(true);
            }
            self.kept = false;
            self.idle_since = None;
        }
        self.front();
        true
    }

    // Raised first: shown without activation it keeps its startup z-order, and a refused SetForegroundWindow doesn't raise it
    fn front(&self) {
        win::to_top(self.page.hwnd);
        unsafe {
            let _ = SetForegroundWindow(self.page.hwnd);
        }
        self.page.focus();
        // The core wins the foreground for it when Windows refuses this process
        core::emit(UiEvent::Focus(self.page.hwnd.0 as isize));
    }

    // This window (a click's root window: Core::on_hook)
    pub fn is_window(&self, h: HWND) -> bool {
        h == self.page.hwnd
    }

    // Another window became the foreground (win::watch_foreground): the page raised when it's the one. Windows skips the
    // raise when the page was already its thread's active window, left so by a refused SetForegroundWindow, so the
    // taskbar's activation would leave it under other windows
    pub fn foreground(&self, h: HWND) {
        if self.open && !self.hidden && h == self.page.hwnd {
            win::to_top(self.page.hwnd);
        }
    }

    // Alt+F4: like the page's close button, so an edit still waiting to be saved is saved first; a page that
    // doesn't answer is closed anyway
    pub fn request_close(&mut self) {
        if !self.ready || !self.open {
            return self.close();
        }
        self.page.script("document.getElementById('closeBtn').click()");
        self.closing = Some(Instant::now() + Duration::from_millis(1500));
    }

    pub fn close(&mut self) {
        core::emit(UiEvent::Practice(None)); // a closed welcome window's practice ends with it
        core::emit(UiEvent::Welcome(false)); // and so does its block on rings and pills
        with(|a| a.place_cancel()); // and a Pick on screen's ring
        self.closing = None;
        self.cover(false);
        self.stop_catch();
        if !self.open {
            return;
        }
        self.open = false;
        // A loaded page is kept, hidden, for a reopen within the minute; "hidden" makes it keep a ring's or pill's
        // edits and save, as it did when it was unloaded
        self.kept = self.ready;
        if self.kept {
            self.page.hide_keep();
            self.reply(json!({"op": "hidden"}));
        } else {
            self.page.show(false);
        }
        // WebView2 is released a minute later unless the window opens again
        self.idle_since = Some(Instant::now());
        Timer::single_shot(Duration::from_secs(61), || {
            with(|a| {
                let s = a.settings_mut();
                if !s.open && s.idle_since.is_some_and(|t| t.elapsed() >= Duration::from_secs(60)) {
                    s.page.drop_webview();
                    s.kept = false;
                    s.idle_since = None;
                }
            })
        });
    }

    // Its WebView's process died (PAGE.failed): an open window, also one hidden for a recording, loads the page again,
    // which says "load" as it did at the start; a closed one's kept page is let go
    fn webview_failed(&mut self) {
        self.ready = false;
        if self.page.recover(self.open, None) != Recovery::Reloaded {
            self.kept = false;
        } else if self.hidden {
            self.page.hide_keep();
        }
    }

    pub fn tick(&mut self) {
        if self.closing.is_some_and(|t| Instant::now() >= t) {
            self.ready = false; // a page that didn't answer isn't kept for a reopen
            self.close();
        }
    }

    // When tick() next has something to do
    pub fn wake(&self) -> Option<Instant> {
        self.closing
    }

    // dx / dy are screen CSS px (screenX, which the page's zoom doesn't change) at the scale of the monitor the window is
    // on; moved onto one with another scale, the window keeps its logical size.
    fn drag(&mut self, dx: f32, dy: f32) {
        if !self.open || self.covered.is_some() {
            return;
        }
        let screen = win::window_monitor(self.page.hwnd).1;
        self.scale = screen * look::zoom();
        self.rect.x += dx * screen;
        self.rect.y += dy * screen;
        let (work, scale) = look::zoomed(win::monitor_at((self.rect.x + self.rect.w / 2.0) as i32, (self.rect.y + self.rect.h / 2.0) as i32));
        if scale != self.scale {
            let k = scale / self.scale;
            let (ww, wh) = ((work.right - work.left) as f32, (work.bottom - work.top) as f32);
            self.rect.w = (self.rect.w * k).round().min(ww);
            self.rect.h = (self.rect.h * k).round().min(wh);
            self.scale = scale;
            self.place_page();
        }
        win::move_to(self.page.hwnd, &self.screen_rect());
    }

    // The gesture recorder (op cover): the window covers its whole monitor (not just the work area, so the page measures a
    // drawing against the monitor's height), square, above the taskbar; off puts it back where and as it was
    fn cover(&mut self, on: bool) {
        if !self.open || on == self.covered.is_some() {
            return;
        }
        let r = if on {
            self.covered = Some(self.rect);
            let (m, scale) = look::zoomed(win::window_monitor_full(self.page.hwnd));
            self.scale = scale;
            R::new(m.left as f32, m.top as f32, (m.right - m.left) as f32, (m.bottom - m.top) as f32)
        } else {
            self.covered.take().unwrap_or(self.rect)
        };
        self.rect = r;
        let rect = self.screen_rect();
        let z = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe {
            let _ = SetWindowPos(self.page.hwnd, Some(z), rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE);
        }
        self.place_page();
    }

    // The welcome went on as Settings in the same window: a window opened at the welcome's size grows to the normal
    // one, centred on the monitor it's on. Instant, like cover.
    fn welcome_ended(&mut self) {
        if !self.small || self.covered.is_some() || !self.open {
            return;
        }
        self.small = false;
        let (work, scale) = look::zoomed(win::window_monitor(self.page.hwnd));
        self.scale = scale;
        self.rect = window_rect(work, scale, false);
        self.place_page();
    }

    // The page at the window's place, clipped to its rounded corners so none can be clicked. What shows there is the page's
    // own anti-aliased clip (settings.css), blended with the desktop by the see-through window (panel.rs); the region is
    // jagged, but past that clip it has nothing to cut. Square while it covers its monitor
    fn place_page(&mut self) {
        let r = self.screen_rect();
        self.page.place(r);
        let radius = self.covered.is_none().then_some(RADIUS * self.scale);
        win::set_round_region(self.page.hwnd, (r.right - r.left, r.bottom - r.top), radius);
    }

    // Settings appearance or Windows' app mode changed: an open page whose mode that changes hears it ("mode")
    pub fn set_mode(&mut self, settings: &Value) {
        if !self.open {
            return;
        }
        let mode = mode_of(settings);
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        self.reply(json!({"op": "mode", "mode": mode}));
    }

    // RustyFiles' look came, changed or went (App::relook): the page, a kept one too, takes it; for another text size the
    // open window goes back to its size there, centred
    pub fn relook(&mut self) {
        self.page.relook();
        if !self.open {
            return;
        }
        self.reply(json!({"op": "look", "look": look_json()}));
        let (work, scale) = look::zoomed(win::window_monitor(self.page.hwnd));
        if scale != self.scale && self.covered.is_none() {
            self.scale = scale;
            self.rect = window_rect(work, scale, self.small);
            self.place_page();
        }
    }

    // The desktop's blur came or went (App::fresh_glass): an open page hears it ("noBlur")
    pub fn set_no_blur(&mut self, no_blur: Option<&'static str>) {
        if no_blur == self.no_blur {
            return;
        }
        self.no_blur = no_blur;
        if self.open {
            self.reply(json!({"op": "noBlur", "noBlur": no_blur}));
        }
    }

    // The settings changed outside the page (the panel's pin, the tray): an open page picks it up
    pub fn reload(&self) {
        if self.open {
            self.reply(self.loaded());
        }
    }

    // The welcome window's practice: a pill ran, mimicked (Core::start_run); prompt: from the bar with text (never the text)
    pub fn practiced(&self, pill: &Value, prompt: bool) {
        self.reply(json!({"op": "practiced", "id": pill["id"], "label": pill["label"], "prompt": prompt}));
    }

    // The practice's ring held past the hold time (Core::practice_held), left open by a tap (Core::release) or opened by
    // the mouse gesture (gesture_ring); sub rings: practice_nav
    pub fn practice_ring(&self, ring: &str, gesture: bool) {
        self.reply(json!({"op": "practiceRing", "ring": ring, "gesture": gesture}));
    }

    // The practice's ring's tap pill ran on a quick tap
    pub fn practice_tap(&self, pill: &Value) {
        self.reply(json!({"op": "practiceTap", "id": pill["id"]}));
    }

    // The practice's sub ring opened, or its way back taken (Core::sub_ring, ring_back)
    pub fn practice_nav(&self, ring: &str, back: bool) {
        self.reply(json!({"op": "practiceNav", "ring": ring, "back": back}));
    }

    // Try it: what each step did (or would do) with the sample text
    pub fn pill_tried(&self, v: &Value) {
        self.reply(json!({"op": "pillTried", "id": v["id"], "trace": v["trace"], "result": v["result"], "error": v["error"]}));
    }

    // Run's prompt bar (App's try bar) is done: what it sent, or None. back: it had the keyboard (Enter, Escape), which
    // the page gets again
    pub fn prompt_bar(&self, id: &str, sent: Option<&str>, back: bool) {
        if back && self.open && !self.hidden {
            self.front();
        }
        self.reply(prompt_bar_reply(id, sent));
    }

    // Pick on screen is done (App::place_end): the ring's spot, or None (cancelled, refused or gone)
    pub fn ring_placed(&self, id: &str, spot: Option<(f64, f64)>) {
        self.reply(ring_placed_reply(id, spot));
    }

    // The work area and scale of the monitor the window is on (Pick on screen's ring opens there)
    pub fn monitor(&self) -> (RECT, f32) {
        win::window_monitor(self.page.hwnd)
    }

    pub fn agent_built(&self, v: &Value) {
        // status / detail: the HTTP status and the provider's whole message, for the bar's two-line error; retry /
        // quota: Google's wait in seconds and which quota ran out ("day", "minute"), for the page's error state
        self.reply(json!({"op": "agentBuilt", "id": v["id"], "text": v["text"], "error": v["error"], "status": v["status"], "detail": v["detail"], "retry": v["retry"], "quota": v["quota"]}));
    }

    pub fn local_models(&self, v: &Value) {
        self.reply(
            json!({"op": "localModels", "id": v["id"], "ok": v["ok"], "models": v["models"], "names": v["names"], "error": v["error"], "status": v["status"]}),
        );
    }

    // Built-in models: their status (core::builtin::status), a download's progress and voice input's microphones
    pub fn builtin(&self, v: &Value) {
        self.reply(v.clone());
    }

    // File search: its status (core::files::status_json)
    pub fn files(&self, v: &Value) {
        self.reply(v.clone());
    }

    // A worker's reply the page takes as it is: the music player picker's apps with sound now (core::media::apps), the
    // programs and a program's icon (core::launcher), why a file is or isn't found (core::files)
    pub fn forward(&self, v: &Value) {
        self.reply(v.clone());
    }

    // Import chats: how far it is, then how it went (core::answers::import)
    pub fn chats(&self, v: &Value) {
        self.reply(v.clone());
    }

    // A recording ended (core::actions): the window comes back with what was recorded, or why not
    pub fn actions_recorded(&mut self, v: &Value) {
        self.hide(false);
        self.reply(v.clone());
    }

    // A key catch's line (core::keycatch): to the page, unless a later start or a stop came since; its end lets it go
    pub fn key_catch(&mut self, v: &Value) {
        if self.catch.as_ref().map(|c| c.gen) != v["gen"].as_u64() {
            return;
        }
        if v.get("end").is_some() {
            self.stop_catch();
        }
        let mut v = v.clone();
        if let Some(m) = v.as_object_mut() {
            m.remove("gen");
        }
        self.reply(v);
    }

    fn stop_catch(&mut self) {
        if let Some(c) = self.catch.take() {
            core::hook::pen_catch(0);
            c.stop();
        }
    }

    // Out of the way and back, with the page as it was (Panel::show(false) would unload it)
    fn hide(&mut self, hidden: bool) {
        if !self.open || self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        if hidden {
            self.stop_catch();
        }
        if hidden {
            self.page.hide_keep();
        } else {
            self.page.show(true);
        }
        if !hidden {
            self.front();
        }
    }

    // Minimized: the page stops drawing until it's restored (Kind.minimized)
    pub fn minimized(&self, on: bool) {
        if self.open && !self.hidden {
            self.page.set_drawn(!on);
        }
    }

    // Out of Try it's Screenshot and back (engine SettingsAway): cloaked, so it keeps the focus and the page as it is
    pub fn cloak(&self, on: bool) {
        win::cloak(self.page.hwnd, on);
    }

    fn reply(&self, v: Value) {
        self.page.script(&format!("window.settingsHost && window.settingsHost({v})"));
    }

    pub fn page_message(&mut self, text: &str) {
        let v = match serde_json::from_str::<Value>(text) {
            Ok(v) => v,
            Err(e) => {
                if let Some(reply) = unreadable_save(text, &e) {
                    crate::log(&format!("settings save: {e}"));
                    self.save_failed = true;
                    self.reply(reply);
                }
                return;
            }
        };
        match v["op"].as_str().unwrap_or("") {
            "load" => {
                self.ready = true;
                self.stop_catch(); // a page (re)loading has no recorder open
                core::emit(UiEvent::Practice(None)); // nor a practice
                core::emit(UiEvent::Welcome(false)); // nor a welcome yet (it says "welcome" again as it opens one)
                store::reload(); // a file fixed since (the page's Try again) or edited outside takes over
                let mut r = self.loaded();
                if let Some(id) = self.focus.take() {
                    r["focus"] = id.into();
                }
                self.reply(r);
            }
            // About's Copy diagnostics: {id}; a worker reads the log's tail (diagnostics {text}), the page copies it
            "diagnostics" => core::emit(UiEvent::Diagnostics(v)),
            "save" => {
                let saved = store::save_page(v["settings"].clone());
                self.save_failed = saved.is_err();
                match saved {
                    // keys / apiKeys: the newly encrypted keys by provider and by named key, so the page can keep them
                    // without the plain key
                    Ok((keys, named)) => self.reply(json!({"op": "saved", "ok": true, "keys": keys, "apiKeys": named})),
                    Err(e) => {
                        crate::log(&format!("settings save: {e}"));
                        self.reply(json!({"op": "saved", "ok": false, "error": e}));
                    }
                }
            }
            // Only the variables the page lists (env_names: KEY / TOKEN / SECRET), never any other
            "keyValue" => {
                let mut r = json!({"op": "keyValue"});
                if let Some(p) = v["provider"].as_str() {
                    r["provider"] = p.into();
                    r["value"] = self.provider_key(p).into();
                } else if let Some(e) = v["env"].as_str() {
                    r["env"] = e.into();
                    r["value"] = listed_env_value(e).into();
                }
                self.reply(r);
            }
            // Build with agent: {id, preset: {provider, model}, system: [stable, volatile], message, schema, timeout};
            // the core answers with agentBuilt
            "agentBuild" => core::emit(UiEvent::AgentBuild(v)),
            // Try it: {id, pill, sample}; the core runs the pill dry and answers with pillTried
            "pillTry" => core::emit(UiEvent::PillTry(v)),
            // Run on a {prompt} pill: {id, hint}; the prompt bar opens for its text (App answers promptBarSent or
            // promptBarCancelled, once)
            "promptBar" => core::emit(UiEvent::PromptBar(v)),
            // Edit ring's Pick on screen: {id, ring, pills} as the page has them; the ring's pills open on this window's
            // monitor for dragging until ringPlaceEnd {id, save} (App answers ringPlaced {spot} or ringPlaceCancelled, once)
            "ringPlace" => with(move |a| a.place_open(&v)),
            "ringPlaceEnd" => {
                let (id, save) = (v["id"].as_str().unwrap_or("").to_string(), v["save"] == true);
                with(move |a| a.place_end(&id, save));
            }
            // Models & keys: {id, provider}; the core lists the local server's or a compatible provider's models
            // (localModels). Rust asks, not the page: local servers allow few origins, not every provider sends CORS headers
            "localModels" => core::emit(UiEvent::LocalModels(v)),
            // The pill editor: {id, models}; a worker says what each preset makes (modelMakes)
            "modelMakes" => core::emit(UiEvent::ModelMakes(v)),
            // The Antigravity CLI: a worker says whether it's there and signed in (antigravity {state})
            "antigravity" => core::emit(UiEvent::Antigravity),
            // Models → Built-in models: {id} / {model}; the core answers with builtinStatus (and builtinProgress)
            "builtinStatus" | "builtinDownload" | "builtinCancel" | "builtinRemove" => core::emit(UiEvent::Builtin(v)),
            // Its Voice input row's Microphone: {id}; a worker lists the capture devices (voiceDevices)
            "voiceDevices" => core::emit(UiEvent::VoiceDevices(v)),
            // General → File search: {id} / {paused}; the core answers with filesStatus (and sends it as indexing goes);
            // filesWhy {id, path}: why a file is or isn't found
            "filesStatus" | "filesPause" | "filesDelete" | "filesWhy" => core::emit(UiEvent::Files(v)),
            // Its Add folder…: the Windows folder picker; the page adds what comes back
            "filesFolder" => self.pick("filesFolder", folder_dialog),
            // The welcome window's Try it: {on, canned}; while on, a press over our own windows runs the stock rings
            // mimicked (N93), AI steps answering `canned` (by pill id, '*': any other), and the page hears practiced,
            // practiceRing, practiceTap, practiceNav; a press in another app does nothing (welcome). On again: the next
            // beat, so the ring or bar the last one left open closes
            "practice" => core::emit(UiEvent::Practice((v["on"] == true && self.open).then(|| v["canned"].clone()))),
            // The welcome window opened or ended ({on}): meanwhile no ring opens and no pill runs, but a practice press
            // (a page still loading after its window closed never turns either on: nothing would turn it off)
            "welcome" => core::emit(UiEvent::Welcome(v["on"] == true && self.open)),
            // Media's and a media step's player: the apps with sound now and their icons (a worker answers, mediaApps)
            // and Browse… for a player's .exe
            "mediaApps" => core::emit(UiEvent::MediaApps(v)),
            // A media step's Output: {id}; a worker lists the active sound outputs (audioOutputs)
            "audioOutputs" => core::emit(UiEvent::AudioOutputs(v)),
            // Window's App, Run's program and the apps lists: the apps open now and the installed ones, by name, with what
            // each saves (a worker answers, programs)
            "programs" => core::emit(UiEvent::Programs(v)),
            // An Auto-icon Run pill's icon: {id: its program}; a worker answers with its icon (programIcon). Browse… for a
            // Run step's program file
            "programIcon" => core::emit(UiEvent::ProgramIcon(v)),
            // Chat panel's font: the bundled and installed families (a worker answers, fonts)
            "fonts" => core::emit(UiEvent::Fonts(v)),
            // Show bookmarks: the browsers with their folders (bookmarks), and Make an editable copy's folder (bookmarkCopy;
            // a worker answers each with its op)
            "bookmarks" | "bookmarkCopy" => core::emit(UiEvent::Bookmarks(v)),
            // Clipboard history's Clear history: {id}; the unpinned copies go (a worker answers, clipboardClear {cleared})
            "clipboardClear" => core::emit(UiEvent::ClipboardClear(v)),
            "programBrowse" => self.pick("programBrowse", program_dialog),
            // An apps list's Browse… (a rule's or pill's apps, Not in, Excluded apps): an .exe's plain path; the page keeps
            // its exe's name
            "appBrowse" => self.pick("appBrowse", exe_dialog),
            // A Record and replay step's Record: {pill, step, moves, sample}. The window hides (the page keeps running)
            // while the steps before it run and the user records; actionsRecorded brings it back
            "actionsRecord" => {
                self.hide(true);
                core::emit(UiEvent::ActionsRecord(v));
            }
            // The page gave up waiting (its Cancel, its timeout): a recording ends, one getting ready is called off, so
            // the hotkeys come back; its actionsRecorded still follows
            "actionsStop" => core::actions::stop(),
            "mediaBrowse" => self.pick("mediaBrowse", exe_dialog),
            // Backup → Import chats: the Open dialog for an export (.zip, .json, .html), then {path}: a worker imports it
            // (chatsProgress, chatsImported)
            "chatsPick" => self.pick("chatsPick", chats_dialog),
            "chatsImport" => core::emit(UiEvent::ChatsImport(v)),
            // Rings → Look's play button: {sound, volume}, as the page has them now (saved or not); an event sound's switch
            // turned on plays it the same way (open, choose; System's done, error with no volume)
            "soundPlay" => {
                if let Some(s) = sound::pick(v["sound"].as_str().unwrap_or(""), v["volume"].as_f64()) {
                    sound::play(s);
                }
            }
            "iconSave" => {
                let r = self.save_icon(v["name"].as_str().unwrap_or(""), v["data"].as_str().unwrap_or(""));
                self.reply(r.unwrap_or_else(|e| json!({"op": "iconSaved", "ok": false, "error": e})));
            }
            "iconDelete" => {
                let icon = v["icon"].as_str().unwrap_or("");
                if let Some(name) = pure::icon_file(icon) {
                    if let Err(e) = std::fs::remove_file(paths::icons_dir().join(name)) {
                        crate::log(&format!("icon delete: {e}"));
                    }
                }
                self.reply(json!({"op": "iconDeleted", "icon": icon}));
            }
            // The page's own copy (navigator.clipboard) can be refused in WebView2
            "clipboard" => {
                if !win::set_clipboard_text(self.page.hwnd, v["text"].as_str().unwrap_or(""), std::time::Duration::from_millis(100), &|| false) {
                    crate::log("clipboard: couldn't set it");
                }
            }
            // Copy command / Copy link: {kind: ring | pill | link, name}; this exe's launch line or the ring's link
            "copyLaunch" => {
                let (exe, name) = (std::env::current_exe().unwrap_or_default(), v["name"].as_str().unwrap_or(""));
                let text = match v["kind"].as_str() {
                    Some("link") => Some(pure::ring_link(name)),
                    Some(kind @ ("ring" | "pill")) => Some(pure::launch_line(&exe.to_string_lossy(), &format!("--{kind}"), name)),
                    _ => None,
                };
                let ok = text.is_some_and(|t| win::set_clipboard_text(self.page.hwnd, &t, std::time::Duration::from_millis(100), &|| false));
                if !ok {
                    crate::log("copyLaunch: couldn't set the clipboard");
                }
                self.reply(json!({"op": "copyLaunch", "ok": ok}));
            }
            // The gesture recorder and a drawn `at` region: {on}; the window covers its monitor, or goes back. On replies
            // {monitor}: the device it covers, the region's monitor
            "cover" => {
                self.cover(v["on"] == true);
                if v["on"] == true {
                    self.reply(json!({"op": "cover", "monitor": win::window_monitor_name(self.page.hwnd)}));
                }
            }
            // A rule's or pill's Where: every monitor {id: device, name, primary, w, h} (physical px), by number
            "monitors" => {
                let mut monitors = win::monitors();
                monitors.sort_by_key(|m| display_number(&m.0));
                let list: Vec<Value> = monitors
                    .iter()
                    .map(|(id, m, primary)| json!({"id": id, "name": format!("Display {}", display_number(id)), "primary": primary, "w": m.right - m.left, "h": m.bottom - m.top}))
                    .collect();
                self.reply(json!({"op": "monitors", "monitors": list}));
            }
            "welcomeEnded" => self.welcome_ended(),
            // Shortcuts: {keys: [hotkey]}; which of them another program holds (core::hook::key_held: microseconds each,
            // so here on the UI thread)
            "keyProbe" => {
                let held: serde_json::Map<String, Value> =
                    v["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|k| (k.to_string(), core::hook::key_held(k).into())).collect();
                self.reply(json!({"op": "keyProbe", "held": held}));
            }
            // A hotkey recorder: {on}. While on, a helper process catches the keys Windows would act on first (Win+V) and
            // they come as keyCatch {mods, key | bad} until keyCatch {end}; started: false leaves the page its keydowns
            "keyCatch" => {
                self.stop_catch();
                if v["on"] == true {
                    self.catches += 1;
                    self.catch = keycatch::start(self.page.hwnd.0 as isize, self.catches);
                    // pen buttons come from Rondell's own raw input, a mouse's side ones from its hook, as keyCatch {pen} with the catch's gen
                    core::hook::pen_catch(self.catch.as_ref().map_or(0, |c| c.gen));
                    self.reply(json!({"op": "keyCatch", "started": self.catch.is_some()}));
                }
            }
            // A note step's Note dropdown: every note's {id, title} (the note window's, on this thread)
            "notes" => with(|a| {
                let r = a.notes_mut().list_reply();
                a.settings_mut().reply(r);
            }),
            "export" => self.export(v["settings"].clone()),
            "import" => self.import(),
            // saving: the page's last edits went out just before (in-process, so their `saved` is answered already);
            // if that save failed the window stays, showing "Couldn't save", instead of losing the edit. ring: a first run's
            // welcome is finished, so its ring opens (after close's own events: the welcome is off by then)
            "close" => {
                if v["saving"] == true && self.save_failed {
                    self.closing = None;
                    self.welcome_ended(); // a first run's Finish that couldn't save stays as Settings
                } else {
                    self.close();
                    if v["ring"] == true {
                        core::emit(UiEvent::WelcomeRing);
                    }
                }
            }
            "drag" => self.drag(v["dx"].as_f64().unwrap_or(0.0) as f32, v["dy"].as_f64().unwrap_or(0.0) as f32),
            _ => {}
        }
    }

    // Export / import run the file dialog on its own thread; the reply reaches the page afterwards.
    // Neither carries API keys: pasted keys are DPAPI-bound to this Windows user anyway.
    fn export(&self, mut settings: Value) {
        strip_export(&mut settings);
        self.dialog(true, move |path| {
            let text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
            std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(json!({"op": "exported", "ok": true, "path": path.display().to_string()}))
        });
    }

    fn import(&self) {
        self.dialog(false, |path| match read_json(path)? {
            Some(mut s) if s.is_object() => {
                strip_import(&mut s);
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                Ok(json!({"op": "imported", "ok": true, "settings": s, "name": name}))
            }
            _ => Err("That file has no Rondell settings in it.".into()),
        });
    }

    // One dialog at a time: a second click while one is open does nothing (the first one replies)
    fn dialog(&self, save: bool, then: impl FnOnce(&Path) -> Result<Value, String> + Send + 'static) {
        static OPEN: AtomicBool = AtomicBool::new(false);
        if OPEN.swap(true, Ordering::AcqRel) {
            return;
        }
        let owner = self.page.hwnd.0 as isize;
        let op = if save { "exported" } else { "imported" };
        let spawned = std::thread::Builder::new().name("settings dialog".into()).spawn(move || {
            let path = unsafe {
                let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
                let path = file_dialog(HWND(owner as _), save);
                if com {
                    CoUninitialize();
                }
                path
            };
            OPEN.store(false, Ordering::Release);
            let r = match path {
                None => json!({"op": op, "ok": false}), // cancelled
                Some(path) => then(&path).unwrap_or_else(|e| json!({"op": op, "ok": false, "error": e})),
            };
            let _ = slint::invoke_from_event_loop(move || with(|a| a.settings_mut().reply(r)));
        });
        if let Err(e) = spawned {
            OPEN.store(false, Ordering::Release);
            self.reply(json!({"op": op, "ok": false, "error": e.to_string()}));
        }
    }

    // File search's Add folder…, the music player's Browse…: the picker on its own thread; {op, path} (null: cancelled)
    fn pick(&self, op: &'static str, dialog: unsafe fn(HWND) -> Option<PathBuf>) {
        static OPEN: AtomicBool = AtomicBool::new(false);
        if OPEN.swap(true, Ordering::AcqRel) {
            return;
        }
        let owner = self.page.hwnd.0 as isize;
        let spawned = std::thread::Builder::new().name("settings picker".into()).spawn(move || {
            let path = unsafe {
                let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
                let path = dialog(HWND(owner as _));
                if com {
                    CoUninitialize();
                }
                path
            };
            OPEN.store(false, Ordering::Release);
            let r = picked(op, path.map(|p| p.display().to_string()));
            let _ = slint::invoke_from_event_loop(move || with(|a| a.settings_mut().reply(r)));
        });
        if spawned.is_err() {
            OPEN.store(false, Ordering::Release);
            self.reply(json!({"op": op, "path": null}));
        }
    }

    fn loaded(&self) -> Value {
        let mut r = json!({"op": "loaded", "settings": null, "defaults": null});
        match store::error() {
            None => r["settings"] = (*store::snapshot()).clone(),
            Some(e) => r["error"] = e.into(), // unreadable: the page must not take it for a first run
        }
        r["defaults"] = (*store::defaults()).clone();
        r["env"] = env_names().into_iter().map(|n| json!({"name": n, "set": !env_value(&n).is_empty()})).collect();
        // Windows' languages: the user's languages when Settings names none (core::route)
        r["languages"] = core::route::windows_languages().into();
        // the symbol keys' labels on the user's layout: the recorder names them by scan code (controls.js keyLabel)
        r["keyLabels"] = pure::SYMBOL_KEYS
            .iter()
            .filter_map(|(sc, name, _, _)| Some(((*name).to_string(), Value::from(core::sc_label(*sc)?))))
            .collect::<serde_json::Map<_, _>>()
            .into();
        let mut monitors = win::monitors();
        monitors.sort_by_key(|m| display_number(&m.0));
        r["monitors"] = monitors
            .iter()
            .map(|(name, m, primary)| {
                let label = format!("Display {} · {}×{}{}", display_number(name), m.right - m.left, m.bottom - m.top, if *primary { " (primary)" } else { "" });
                json!({"name": name, "label": label})
            })
            .collect();
        let mut icons = json!({});
        for name in ["claude", "gemini", "openai", "typesafe"].into_iter().chain(core::provider::COMPAT.iter().map(|c| c.id)) {
            if let Some(i) = icons::get(name) {
                let c = i.color;
                icons[name] = json!({"path": i.path, "color": format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue())});
            }
        }
        r["icons"] = icons;
        r["userIcons"] = self.user_icons().into();
        r["mode"] = self.mode.into();
        r["version"] = env!("CARGO_PKG_VERSION").into();
        r["name"] = crate::brand::NAME.into();
        r["light"] = crate::brand::LIGHT.into(); // no File search page, no Find files
        r["noBlur"] = self.no_blur.into();
        r["rustyfiles"] = look::file().is_some().into(); // the store's copy: Theme has its switch (rustyfilesLook)
        r["look"] = look_json();
        r
    }

    // [{icon: "file:<name>.png", url: "data:…"}], by name
    fn user_icons(&self) -> Vec<Value> {
        let Ok(dir) = std::fs::read_dir(paths::icons_dir()) else { return Vec::new() };
        let mut files: Vec<(String, PathBuf)> = dir
            .flatten()
            .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.len() as usize <= pure::ICON_MAX_BYTES))
            .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
            .filter(|(n, _)| pure::icon_file(&format!("file:{n}")).is_some())
            .collect();
        files.sort_by_key(|(n, _)| n.to_lowercase());
        files
            .into_iter()
            .filter_map(|(n, path)| {
                let bytes = std::fs::read(path).ok()?;
                Some(json!({"icon": format!("file:{n}"), "url": format!("data:image/png;base64,{}", b64_encode(&bytes)?)}))
            })
            .take(200)
            .collect()
    }

    // Writes Icons\<name>.png (name-2, name-3… when taken) from the page's base64 PNG
    fn save_icon(&self, name: &str, data: &str) -> Result<Value, String> {
        let dir = paths::icons_dir();
        // base64 is 4 characters for 3 bytes: anything longer can't be within the limit
        if data.len() > pure::ICON_MAX_BYTES / 3 * 4 + 8 {
            return Err("That image is too large (512 KB at most).".into());
        }
        let bytes = b64_decode(data).ok_or("That image couldn't be read.")?;
        if bytes.len() > pure::ICON_MAX_BYTES {
            return Err("That image is too large (512 KB at most).".into());
        }
        if !pure::is_png(&bytes) {
            return Err("That isn't a PNG image.".into());
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let base = pure::icon_name(name);
        for n in 1..1000 {
            let file = format!("{}.png", pure::numbered(&base, n));
            let path = dir.join(&file);
            // create_new: a name that's taken is never overwritten
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    use std::io::Write;
                    if let Err(e) = f.write_all(&bytes) {
                        drop(f);
                        let _ = std::fs::remove_file(&path);
                        return Err(format!("{}: {e}", path.display()));
                    }
                    let url = format!("data:image/png;base64,{}", b64_encode(&bytes).unwrap_or_default());
                    return Ok(json!({"op": "iconSaved", "ok": true, "icon": format!("file:{file}"), "url": url}));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Err("Too many icons with that name.".into())
    }

    fn provider_key(&self, name: &str) -> String {
        let settings = store::snapshot();
        let p = &settings["providers"][name];
        match p["keySource"].as_str() {
            Some("paste") => p["key"].as_str().and_then(unprotect).unwrap_or_default(),
            Some("env") => listed_env_value(p["env"].as_str().unwrap_or("")),
            _ => String::new(),
        }
    }
}

// RustyFiles' look for the page's previews (Look::page_json); null: Rondell's own
fn look_json() -> Value {
    look::current().map_or(Value::Null, |l| l.page_json())
}

// Light or dark: RustyFiles' look's, else settings appearance, "system" Windows' app mode (a registry read)
fn mode_of(settings: &Value) -> &'static str {
    if let Some(look) = look::current() {
        return if look.light { "light" } else { "dark" };
    }
    pure::settings_mode(settings["appearance"].as_str().unwrap_or("system"), core::light_theme())
}

// The window in screen px: its logical size at the monitor's scale, no bigger than the work area, centred in it
fn window_rect(work: RECT, scale: f32, welcome: bool) -> R {
    let (ww, wh) = ((work.right - work.left) as f32, (work.bottom - work.top) as f32);
    let (lw, lh) = if welcome { (WELCOME_W, WELCOME_H) } else { (W, H) };
    let (w, h) = ((lw * scale).round().min(ww), (lh * scale).round().min(wh));
    R::new(work.left as f32 + ((ww - w) / 2.0).round(), work.top as f32 + ((wh - h) / 2.0).round(), w, h)
}

fn display_number(device: &str) -> u32 {
    device.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(0)
}

// The page's reply to a save the JSON reader refused (too deep, or half a character the page let through): as one that can't be
// written, so it says Couldn't save and the window stays. The page writes `op` first. Any other message goes as it did
fn unreadable_save(text: &str, e: &serde_json::Error) -> Option<Value> {
    text.starts_with(r#"{"op":"save""#).then(|| json!({"op": "saved", "ok": false, "error": e.to_string()}))
}

// Ok(None) = the file doesn't exist
fn read_json(file: &Path) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(text.trim_start_matches('\u{feff}')).map(Some).map_err(|e| format!("{}: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

// The page's one answer to promptBar: the text only when it was sent
fn prompt_bar_reply(id: &str, sent: Option<&str>) -> Value {
    match sent {
        Some(text) => json!({"op": "promptBarSent", "id": id, "text": text}),
        None => json!({"op": "promptBarCancelled", "id": id}),
    }
}

// A picker's answer; File search's says whether the folder is local (store::local_root: never a share, device path or
// mapped network drive), so the page refuses one before saving drops it
fn picked(op: &str, path: Option<String>) -> Value {
    let local = (op == "filesFolder").then(|| path.as_deref().map(store::local_root)).flatten();
    let mut r = json!({"op": op, "path": path});
    if let Some(local) = local {
        r["local"] = local.into();
    }
    r
}

// The page's one answer to ringPlace: the spot only when it was kept
fn ring_placed_reply(id: &str, spot: Option<(f64, f64)>) -> Value {
    match spot {
        Some((x, y)) => json!({"op": "ringPlaced", "id": id, "spot": {"x": x, "y": y}}),
        None => json!({"op": "ringPlaceCancelled", "id": id}),
    }
}

fn strip_keys(settings: &mut Value) {
    if let Some(providers) = settings.get_mut("providers").and_then(Value::as_object_mut) {
        for p in providers.values_mut().filter_map(Value::as_object_mut) {
            p.remove("plainKey");
            if p.contains_key("key") {
                p.insert("key".into(), "".into());
            }
        }
    }
    // Named keys keep their name and host
    for k in settings.get_mut("apiKeys").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
        k.remove("plainKey");
        k.insert("key".into(), "".into());
    }
    // Every text in a step (its lanes walked on their own) without key-shaped values (pure::key_shapes, T45); picture
    // data (an Ask AI step's pics, what follows ";base64," in a whole "data:image/…;base64,…") stays whole: its base64 is
    // full of runs that look like keys. The options before it don't (agent.js PICTURE_HEAD is the same rule)
    fn picture_head(s: &str) -> Option<&str> {
        let (kind, data) = s.strip_prefix("data:image/")?.split_once(";base64,")?;
        let ok = !kind.is_empty()
            && kind.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+;=-".contains(&b))
            && data.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b));
        ok.then(|| &s[..s.len() - data.len()])
    }
    fn shapes(v: &mut Value) {
        match v {
            Value::String(s) => {
                *s = match picture_head(s) {
                    Some(head) => pure::strip_key_shapes(head) + &s[head.len()..],
                    None => pure::strip_key_shapes(s),
                }
            }
            Value::Array(a) => a.iter_mut().for_each(shapes),
            Value::Object(o) => o.values_mut().for_each(shapes),
            _ => {}
        }
    }
    // An API call's secrets, then key-shaped values anywhere
    each_step(settings, |st| {
        if st["type"] == "api" {
            if let Some(h) = st["headers"].as_str().map(strip_api_headers) {
                st["headers"] = h.into();
            }
            if let Some(u) = st["url"].as_str().map(strip_api_url) {
                st["url"] = u.into();
            }
            if let Some(b) = st["body"].as_str().map(strip_api_body) {
                st["body"] = b.into();
            }
        }
        for (_, v) in st.as_object_mut().into_iter().flatten().filter(|(k, _)| !["yesSteps", "noSteps", "pics"].contains(&k.as_str())) {
            shapes(v);
        }
    });
}

// Each step of every pill and every lane, an Ask AI's kept but unused ones too (3 levels; the page's exportSettings and
// blankApiSecrets walk the same)
fn each_step(settings: &mut Value, f: fn(&mut Value)) {
    fn walk(steps: Option<&mut Value>, depth: u32, f: fn(&mut Value)) {
        for st in steps.and_then(Value::as_array_mut).into_iter().flatten() {
            f(st);
            if depth < 3 {
                walk(st.get_mut("yesSteps"), depth + 1, f);
                walk(st.get_mut("noSteps"), depth + 1, f);
            }
        }
    }
    // Every pill list: the rings', the library's own and its rings'
    for rings in ["/rings", "/library/rings"] {
        for ring in settings.pointer_mut(rings).and_then(Value::as_array_mut).into_iter().flatten() {
            for pill in ring.get_mut("pills").and_then(Value::as_array_mut).into_iter().flatten() {
                walk(pill.get_mut("steps"), 1, f);
            }
        }
    }
    for pill in settings.pointer_mut("/library/pills").and_then(Value::as_array_mut).into_iter().flatten() {
        walk(pill.get_mut("steps"), 1, f);
    }
}

// What an exported file leaves out: keys, and a picked note's title, which is the note's first line (N71). An import still
// reads one that a file has
fn strip_export(settings: &mut Value) {
    strip_keys(settings);
    each_step(settings, |st| {
        if let Some(o) = st.as_object_mut() {
            o.remove("noteTitle");
        }
    });
}

// The (start, end) of each secret-looking value: a run of 20 or more A-Z a-z 0-9 _ - holding an uppercase letter, a
// lowercase letter and a digit (a pasted key or token; a slug or a UUID isn't one)
fn secret_runs(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let run = b[i..].iter().take_while(|&&c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-').count();
        let r = &b[i..i + run];
        if run >= 20 && [u8::is_ascii_uppercase, u8::is_ascii_lowercase, u8::is_ascii_digit].iter().all(|f| r.iter().any(f)) {
            out.push((i, i + run));
        }
        i += run.max(1);
    }
    out
}

// The text without its secret-looking values
fn strip_secret_runs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for (start, end) in secret_runs(text) {
        out.push_str(&text[pos..start]);
        pos = end;
    }
    out.push_str(&text[pos..]);
    out
}

// The (start, end) of each saved key's reference, {key.<name>} (agent.js KEY_REF): it carries no key
fn key_refs(s: &str) -> Vec<(usize, usize)> {
    s.match_indices("{key.")
        .filter_map(|(i, _)| {
            let name = &s[i + 5..];
            let end = name.find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')).unwrap_or(name.len());
            (end > 0 && name.as_bytes()[0].is_ascii_lowercase() && name[end..].starts_with('}')).then_some((i, i + 5 + end + 1))
        })
        .collect()
}

// A secret-named value holding a key's reference: its references, leading whitespace, an auth scheme word at its start
// with the spaces after it, and everything but letters and digits stay ("Basic {key.u}:hunter2" → "Basic {key.u}:"), so
// the share still names the key and nothing typed beside it travels. In a JSON string (`json`) a backslash escape is one
// unit: \" \\ \/ stay, \n \t \u… go whole, so the share stays valid JSON. None: it holds no reference.
fn keep_refs(value: &str, json: bool) -> Option<String> {
    let refs = key_refs(value);
    if refs.is_empty() {
        return None;
    }
    let lead = value.len() - value.trim_start().len();
    let rest = &value[lead..];
    let word = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
    const SCHEMES: [&str; 7] = ["bearer", "basic", "token", "bot", "key", "apikey", "digest"];
    let spaces = rest[word..].len() - rest[word..].trim_start_matches(' ').len();
    let kept = if spaces > 0 && SCHEMES.iter().any(|s| rest[..word].eq_ignore_ascii_case(s)) { lead + word + spaces } else { lead };
    let mut out = value[..kept].to_string();
    let mut refs = refs.into_iter().peekable();
    let mut i = kept;
    while i < value.len() {
        if let Some(&(start, end)) = refs.peek().filter(|r| r.0 <= i) {
            refs.next();
            if start == i {
                out.push_str(&value[start..end]);
                i = end;
            }
            continue;
        }
        let c = value[i..].chars().next().unwrap_or(' ');
        if json && c == '\\' {
            let next = value[i + 1..].chars().next();
            let len = 1 + next.map_or(0, char::len_utf8);
            if next.is_some_and(|n| !n.is_ascii_alphanumeric()) {
                out.push_str(&value[i..i + len]);
            }
            i += len;
            continue;
        }
        if !c.is_ascii_alphanumeric() {
            out.push(c);
        }
        i += c.len_utf8();
    }
    Some(out)
}

// name=value pairs split by & with a secret name's value emptied ("api_key=&page=2"), or cut to its references
fn strip_pairs(pairs: &str) -> String {
    let pair = |p: &str| match p.split_once('=') {
        Some((name, value)) if pure::secret_name(name) => format!("{name}={}", keep_refs(value, false).unwrap_or_default()),
        _ => p.to_string(),
    };
    pairs.split('&').map(pair).collect::<Vec<_>>().join("&")
}

// An API call's header lines (split at \n) with a secret name's or a secret-looking value blanked ("Authorization:",
// its \r gone too) or a secret name's cut to its references, the rest as they were (tests/fixtures/api-call.json "strip")
fn strip_api_headers(headers: &str) -> String {
    let line = |l: &str| match l.split_once(':') {
        Some((name, value)) if pure::secret_name(name) && !key_refs(value).is_empty() => format!("{name}:{}", keep_refs(value, false).unwrap_or_default()),
        Some((_, value)) if !key_refs(value).is_empty() => l.to_string(),
        Some((name, value)) if pure::secret_name(name) || !secret_runs(value).is_empty() => format!("{name}:"),
        _ => l.to_string(),
    };
    headers.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

// An API call's URL with a secret query parameter's value blanked ("?api_key=&page=2") and secret-looking values
// removed (a bot token in the path), the rest as it was
fn strip_api_url(url: &str) -> String {
    let url = match url.split_once('?') {
        Some((base, rest)) => {
            let (query, fragment) = rest.split_once('#').map_or((rest, None), |(q, f)| (q, Some(f)));
            format!("{base}?{}{}", strip_pairs(query), fragment.map(|f| format!("#{f}")).unwrap_or_default())
        }
        None => url.to_string(),
    };
    strip_secret_runs(&url)
}

// An API call's body with secrets blanked: in JSON (past leading whitespace a { or [) a string value under a secret key
// becomes "", else name=value pairs as a URL's query; then secret-looking values removed. The body is a template, not
// always valid JSON, so it's scanned for "string" literals rather than parsed.
fn strip_api_body(body: &str) -> String {
    if !body.trim_start().starts_with(['{', '[']) {
        return strip_secret_runs(&strip_pairs(body));
    }
    let b = body.as_bytes();
    // The end (past the closing quote) of the string literal opening at i; None: unclosed
    let string_end = |i: usize| {
        let mut j = i + 1;
        while j < b.len() {
            match b[j] {
                b'\\' => j += 2,
                b'"' => return Some(j + 1),
                _ => j += 1,
            }
        }
        None
    };
    let skip_ws = |mut j: usize| {
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        j
    };
    let mut out = String::with_capacity(body.len());
    let mut pos = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'"' {
            i += 1;
            continue;
        }
        let Some(end) = string_end(i) else { break };
        let key = &body[i + 1..end - 1];
        i = end;
        let colon = skip_ws(end);
        if colon < b.len() && b[colon] == b':' && pure::secret_name(key) {
            let value = skip_ws(colon + 1);
            if let Some(value_end) = (value < b.len() && b[value] == b'"').then(|| string_end(value)).flatten() {
                out.push_str(&body[pos..value]);
                out.push_str(&format!("\"{}\"", keep_refs(&body[value + 1..value_end - 1], true).unwrap_or_default()));
                pos = value_end;
                i = value_end;
            }
        }
    }
    out.push_str(&body[pos..]);
    strip_secret_runs(&out)
}

// What an imported file never sets here: keys, and the models folder (a share in a file would send this PC's sign-in
// there, and its files could change between their check and their load)
fn strip_import(settings: &mut Value) {
    strip_keys(settings);
    if let Some(o) = settings.as_object_mut() {
        o.remove("builtin");
    }
}

// The Windows Save / Open dialog for a settings file; None = cancelled
unsafe fn file_dialog(owner: HWND, save: bool) -> Option<PathBuf> {
    let d: IFileDialog = if save {
        let s: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        s.cast().ok()?
    } else {
        let o: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        o.cast().ok()?
    };
    d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Settings (*.json)"), pszSpec: w!("*.json") }]).ok()?;
    d.SetDefaultExtension(w!("json")).ok()?;
    d.SetOptions(d.GetOptions().ok()? | FOS_FORCEFILESYSTEM | if save { FOS_OVERWRITEPROMPT } else { FOS_FILEMUSTEXIST }).ok()?;
    if save {
        d.SetFileName(w!("Rondell settings.json")).ok()?;
    }
    d.Show(Some(owner)).ok()?;
    let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = name.to_string().ok();
    CoTaskMemFree(Some(name.0 as _));
    path.map(PathBuf::from)
}

// The Windows folder picker; None = cancelled
unsafe fn folder_dialog(owner: HWND) -> Option<PathBuf> {
    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
    d.Show(Some(owner)).ok()?;
    let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = name.to_string().ok();
    CoTaskMemFree(Some(name.0 as _));
    path.map(PathBuf::from)
}

// A chat export to import: ChatGPT's or Claude's ZIP or conversations.json, Google Takeout's ZIP or Gemini Apps
// MyActivity file; None = cancelled
unsafe fn chats_dialog(owner: HWND) -> Option<PathBuf> {
    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Chat exports (*.zip, *.json, *.html)"), pszSpec: w!("*.zip;*.json;*.html") }]).ok()?;
    d.SetOptions(d.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST).ok()?;
    d.Show(Some(owner)).ok()?;
    let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = name.to_string().ok();
    CoTaskMemFree(Some(name.0 as _));
    path.map(PathBuf::from)
}

// A program for the music player or an apps list (a Store app's folder can't be opened: the pages list the open ones);
// None = cancelled
unsafe fn exe_dialog(owner: HWND) -> Option<PathBuf> {
    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Programs (*.exe)"), pszSpec: w!("*.exe") }]).ok()?;
    d.SetOptions(d.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST).ok()?;
    d.Show(Some(owner)).ok()?;
    let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = name.to_string().ok();
    CoTaskMemFree(Some(name.0 as _));
    path.map(PathBuf::from)
}

// A Run step's program: programs, shortcuts and scripts first, or any file; saved as Settings' app pickers save it
// (launch::start_name: an exe Windows finds by name keeps only its name); None = cancelled
unsafe fn program_dialog(owner: HWND) -> Option<PathBuf> {
    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    d.SetFileTypes(&[
        COMDLG_FILTERSPEC { pszName: w!("Programs and shortcuts"), pszSpec: w!("*.exe;*.lnk;*.bat;*.cmd;*.ps1;*.msc;*.url;*.appref-ms;*.com;*.vbs;*.cpl") },
        COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") },
    ])
    .ok()?;
    // A shortcut is picked as itself, not followed to its target
    d.SetOptions(d.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_NODEREFERENCELINKS).ok()?;
    d.Show(Some(owner)).ok()?;
    let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = name.to_string().ok();
    CoTaskMemFree(Some(name.0 as _));
    path.map(|p| PathBuf::from(core::engine::launch::start_name(&p)))
}

fn env_names() -> Vec<String> {
    let mut names: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).collect();
    names.extend(reg_value_names(HKEY_CURRENT_USER, w!("Environment")));
    names.extend(reg_value_names(HKEY_LOCAL_MACHINE, SYSTEM_ENV));
    names.retain(|n| {
        let n = n.to_ascii_uppercase();
        n.contains("KEY") || n.contains("TOKEN") || n.contains("SECRET")
    });
    names.sort_by_key(|n| n.to_ascii_uppercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

// The page and the providers' keys may read a variable only if it's one env_names() lists
pub(crate) fn listed_env_value(name: &str) -> String {
    if env_names().iter().any(|n| n.eq_ignore_ascii_case(name)) {
        env_value(name)
    } else {
        String::new()
    }
}

// Looked up in this order: process, then HKCU\Environment, then the system environment
pub(crate) fn env_value(name: &str) -> String {
    if name.is_empty() {
        return String::new();
    }
    if let Some(v) = std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()).filter(|v| !v.is_empty()) {
        return v;
    }
    reg_string(HKEY_CURRENT_USER, w!("Environment"), name)
        .filter(|v| !v.is_empty())
        .or_else(|| reg_string(HKEY_LOCAL_MACHINE, SYSTEM_ENV, name))
        .unwrap_or_default()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn reg_value_names(root: HKEY, subkey: PCWSTR) -> Vec<String> {
    let mut names = Vec::new();
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(root, subkey, None, KEY_READ, &mut key) != ERROR_SUCCESS {
            return names;
        }
        let mut buf = vec![0u16; 16384];
        for i in 0.. {
            let mut len = buf.len() as u32;
            if RegEnumValueW(key, i, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        let _ = RegCloseKey(key);
    }
    names
}

fn reg_string(root: HKEY, subkey: PCWSTR, name: &str) -> Option<String> {
    let name = wide(name);
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    unsafe {
        let mut size = 0u32;
        if RegGetValueW(root, subkey, PCWSTR(name.as_ptr()), flags, None, None, Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u16; size as usize / 2 + 1];
        size = (buf.len() * 2) as u32;
        if RegGetValueW(root, subkey, PCWSTR(name.as_ptr()), flags, None, Some(buf.as_mut_ptr() as _), Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

// DPAPI, for store.rs's save of pasted keys
pub(crate) fn protect(plain: &str) -> Option<String> {
    b64_encode(&seal(plain.as_bytes())?)
}

pub(crate) fn unprotect(b64: &str) -> Option<String> {
    String::from_utf8(unseal(&b64_decode(b64)?)?).ok()
}

// The same as bytes, for files too large for base64 (clipboard history's pinned copies)
pub(crate) fn seal(plain: &[u8]) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: plain.len() as u32, pbData: plain.as_ptr() as *mut u8 };
    unsafe { dpapi(|out| CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, out)) }
}

pub(crate) fn unseal(sealed: &[u8]) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: sealed.len() as u32, pbData: sealed.as_ptr() as *mut u8 };
    unsafe { dpapi(|out| CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, out)) }
}

// One line, no line breaks
pub(crate) fn b64_encode(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let flags = CRYPT_STRING(CRYPT_STRING_BASE64.0 | CRYPT_STRING_NOCRLF);
    unsafe {
        let mut len = 0u32;
        if !CryptBinaryToStringW(bytes, flags, None, &mut len).as_bool() {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        if !CryptBinaryToStringW(bytes, flags, Some(PWSTR(buf.as_mut_ptr())), &mut len).as_bool() {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn b64_decode(b64: &str) -> Option<Vec<u8>> {
    let text: Vec<u16> = b64.trim().encode_utf16().collect();
    if text.is_empty() {
        return None;
    }
    unsafe {
        let mut len = 0u32;
        CryptStringToBinaryW(&text, CRYPT_STRING_BASE64, None, &mut len, None, None).ok()?;
        let mut buf = vec![0u8; len as usize];
        CryptStringToBinaryW(&text, CRYPT_STRING_BASE64, Some(buf.as_mut_ptr()), &mut len, None, None).ok()?;
        buf.truncate(len as usize);
        Some(buf)
    }
}

// Runs a DPAPI call and copies its output out of the LocalAlloc'd blob
unsafe fn dpapi(call: impl FnOnce(*mut CRYPT_INTEGER_BLOB) -> windows::core::Result<()>) -> Option<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    call(&mut out).ok()?;
    let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
    LocalFree(Some(HLOCAL(out.pbData as _)));
    Some(bytes)
}

#[cfg(test)]
mod tests {
    // A save the JSON reader refuses gets the reply of one that can't be written (no message but a save has one to wait for)
    #[test]
    fn a_save_that_cant_be_read_says_so() {
        let refused = |text: &str| unreadable_save(text, &serde_json::from_str::<Value>(text).unwrap_err());
        let deep = format!(r#"{{"op":"save","settings":{}{}}}"#, "[".repeat(200), "]".repeat(200));
        for text in [r#"{"op":"save","settings":{"name":"a\ud800b"}}"#, deep.as_str()] {
            let reply = refused(text).unwrap();
            assert_eq!((reply["op"].as_str(), reply["ok"].as_bool()), (Some("saved"), Some(false)), "{reply}");
            assert!(!reply["error"].as_str().unwrap().is_empty());
        }
        assert_eq!(refused(r#"{"op":"keyValue","env":"\ud800"}"#), None);
    }

    use super::*;

    #[test]
    fn ring_placed_replies() {
        assert_eq!(ring_placed_reply("p1", Some((0.25, 0.1235))), json!({"op": "ringPlaced", "id": "p1", "spot": {"x": 0.25, "y": 0.1235}}));
        assert_eq!(ring_placed_reply("p2", None), json!({"op": "ringPlaceCancelled", "id": "p2"}), "no spot when it was cancelled");
    }

    #[test]
    fn prompt_bar_replies() {
        assert_eq!(prompt_bar_reply("r1", Some("hello")), json!({"op": "promptBarSent", "id": "r1", "text": "hello"}));
        assert_eq!(prompt_bar_reply("r1", Some("")), json!({"op": "promptBarSent", "id": "r1", "text": ""}), "an empty Enter is still sent");
        assert_eq!(prompt_bar_reply("r2", None), json!({"op": "promptBarCancelled", "id": "r2"}), "no text when it closed");
    }

    // File search's folder picker says a share or device path isn't local (the page refuses it); other pickers don't
    #[test]
    fn a_picked_folder_says_if_its_local() {
        assert_eq!(picked("filesFolder", Some(r"C:\Users".into())), json!({"op": "filesFolder", "path": r"C:\Users", "local": true}));
        for p in [r"\\nas\photos", "//nas/photos", r"\\?\C:\x"] {
            assert_eq!(picked("filesFolder", Some(p.into()))["local"], false, "{p}");
        }
        assert_eq!(picked("filesFolder", None), json!({"op": "filesFolder", "path": null}), "cancelled");
        assert_eq!(picked("chatsPick", Some(r"\\nas\chats.zip".into())), json!({"op": "chatsPick", "path": r"\\nas\chats.zip"}));
    }

    #[test]
    fn window_rects() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        assert_eq!(window_rect(work, 1.0, false), R::new(280.0, 70.0, 1360.0, 900.0));
        assert_eq!(window_rect(work, 1.0, true), R::new(420.0, 180.0, 1080.0, 680.0), "the welcome's smaller window");
        let big = RECT { left: 0, top: 0, right: 2560, bottom: 1400 };
        assert_eq!(window_rect(big, 1.5, false), R::new(260.0, 25.0, 2040.0, 1350.0), "logical px times the scale");
        assert_eq!(window_rect(big, 1.5, true), R::new(470.0, 190.0, 1620.0, 1020.0));
        let small = RECT { left: 0, top: 0, right: 1280, bottom: 680 };
        assert_eq!(window_rect(small, 1.0, false), R::new(0.0, 0.0, 1280.0, 680.0), "capped to the work area");
        assert_eq!(window_rect(small, 1.5, true), R::new(0.0, 0.0, 1280.0, 680.0));
        let second = RECT { left: -1920, top: 200, right: 0, bottom: 1240 };
        assert_eq!(window_rect(second, 1.0, false), R::new(-1640.0, 270.0, 1360.0, 900.0), "centred on a second monitor");
    }

    #[test]
    fn import_drops_keys_and_models_folder() {
        let mut s = json!({"hotkeys": ["^F9"], "builtin": {"modelsDir": r"\\host\share"}, "providers": {"openai": {"key": "sk-x", "plainKey": "sk-y", "keySource": "paste"}},
            "apiKeys": [{"name": "github", "host": "api.github.com", "key": "blob", "plainKey": "ghp_x"}]});
        strip_import(&mut s);
        let keys = json!([{"name": "github", "host": "api.github.com", "key": ""}]);
        assert_eq!(
            s,
            json!({"hotkeys": ["^F9"], "providers": {"openai": {"key": "", "keySource": "paste"}}, "apiKeys": keys}),
            "a named key keeps its name and host"
        );
    }

    // What looks like a pasted key: one rule with settings/agent.js keyShapes (tests/fixtures/key-shapes.json "cases", T45)
    #[test]
    fn key_shaped_values() {
        let file: Value = serde_json::from_str(include_str!("../tests/fixtures/key-shapes.json")).unwrap();
        for c in file["cases"].as_array().unwrap() {
            let text = c["text"].as_str().unwrap();
            let found: Vec<&str> = pure::key_shapes(text).into_iter().map(|(s, e)| &text[s..e]).collect();
            assert_eq!(json!(found), c["found"], "{text}");
            assert_eq!(pure::strip_key_shapes(text), c["stripped"].as_str().unwrap(), "{text}");
        }
    }

    // On top of the API call's name-based blanking, export and import take key-shaped values out of every text of every
    // step, lanes and nested fields too
    #[test]
    fn export_drops_key_shaped_values() {
        let run = json!({"type": "run", "id": "s1", "command": "tool.exe", "args": "--key sk-proj-abcdefghijklmnop1234 --v"});
        let api = json!({"type": "api", "id": "s2", "method": "POST", "url": "https://x.test/hooks/k9x8w7v6u5t4s3r2q1p0onmlkjihgfedcbaz", "body": "{\"path\": \"/k9x8w7v6u5t4s3r2q1p0onmlkjihgfedcbaz\"}"});
        let note = json!({"type": "note", "id": "s3", "what": "token ghp_abcdefghijklmnopqrstuvwxyz0123456789 {key.github}"});
        let pic = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk";
        // (and the step's own pics: {name: {format, data}}, raw base64)
        let raw = pic.trim_start_matches("data:image/png;base64,");
        let ask = json!({"type": "ai", "model": "jev", "questions": [{"id": "q1", "text": "Bearer abcdefghijklmnopqrstuvwxyz?", "pics": [pic]}, {"id": "q2"}], "noSteps": [note],
            "pics": {"rondel-pic-1": {"format": "png", "data": raw}}});
        // (text that only starts like picture data isn't)
        let said = json!({"type": "note", "what": "data: my key is sk-proj-abcdefghijklmnop1234"});
        let mixed = json!({"type": "note", "what": "data:image/png;base64, my key is sk-proj-abcdefghijklmnop1234"});
        let svg = format!("data:image/svg+xml;charset=utf-8;base64,{raw}");
        let drawn = json!({"type": "note", "what": svg});
        let keyed = json!({"type": "note", "what": format!("data:image/png;token=ghp_abcdefghijklmnopqrstuvwxyz0123456789;base64,{raw}")});
        let mut s = json!({"rings": [{"pills": [{"steps": [run, {"type": "if", "yesSteps": [api, ask]}, said, mixed, drawn, keyed]}]}]});
        strip_keys(&mut s);
        let steps = &s["rings"][0]["pills"][0]["steps"];
        assert_eq!(steps[2]["what"], "data: my key is ");
        assert_eq!(steps[3]["what"], "data:image/png;base64, my key is ");
        assert_eq!(steps[4]["what"], svg.as_str(), "a picture's data with options stays whole");
        assert_eq!(steps[5]["what"], format!("data:image/png;token=;base64,{raw}"), "a key in its options goes, its data stays");
        assert_eq!(steps[0]["args"], "--key  --v");
        let api = &steps[1]["yesSteps"][0];
        assert_eq!((&api["url"], &api["body"]), (&json!("https://x.test/hooks/"), &json!("{\"path\": \"/\"}")));
        let ask = &steps[1]["yesSteps"][1];
        assert_eq!(ask["questions"][0]["text"], "Bearer ?");
        assert!(!pure::key_shapes(pic).is_empty() && ask["questions"][0]["pics"][0] == pic, "picture data stays byte-identical");
        assert_eq!(ask["pics"]["rondel-pic-1"]["data"], raw, "a step's pictures too");
        assert_eq!(ask["noSteps"][0]["what"], "token  {key.github}", "a reference stays");
        let lib = &serde_json::from_str::<Value>(include_str!("../tests/fixtures/key-shapes.json")).unwrap()["library"];
        let mut s = lib["in"].clone();
        strip_keys(&mut s);
        assert_eq!(s, lib["out"], "library pills and library rings' pills too");
    }

    // A picked note's title stays out of an export in every pill list and lane; an import keeps one that is there
    #[test]
    fn export_drops_note_titles() {
        let settings = |title: Option<&str>| {
            let mut note = json!({"type": "note", "id": "s1", "note": "00000000000000a1", "what": "Tea"});
            if let Some(t) = title {
                note["noteTitle"] = t.into();
            }
            let ask = json!({"type": "ai", "model": "jev", "questions": [{"id": "q1"}, {"id": "q2"}], "yesSteps": [note], "noSteps": [note]});
            let pill = json!({"id": "p", "steps": [note, {"type": "if", "yesSteps": [note], "noSteps": [ask]}]});
            json!({"rings": [{"id": "r", "pills": [pill]}], "library": {"pills": [pill], "rings": [{"id": "l", "pills": [pill]}]}})
        };
        let mut s = settings(Some("Groceries"));
        strip_export(&mut s);
        assert_eq!(s, settings(None));
        let mut s = settings(Some("Groceries"));
        strip_import(&mut s);
        assert_eq!(s, settings(Some("Groceries")));
    }

    // An export blanks an API call's secret header, query and body values in every pill, lanes too (the page's share
    // judges the same cases); a missing body stays missing
    #[test]
    fn export_blanks_api_secrets() {
        let file: Value = serde_json::from_str(include_str!("../tests/fixtures/api-call.json")).unwrap();
        for c in file["strip"].as_array().unwrap() {
            let step = |url: &Value, headers: &Value, body: &Value| {
                let mut st = json!({"type": "api", "id": "s2", "method": "POST", "url": url, "headers": headers});
                if !body.is_null() {
                    st["body"] = body.clone();
                }
                st
            };
            let api = step(&c["url"], &c["headers"], &c["body"]);
            let want = step(&c["strippedUrl"], &c["strippedHeaders"], &c["strippedBody"]);
            let lane = |st: &Value| json!({"type": "if", "yesSteps": [{"type": "ask", "mode": "yesno", "noSteps": [st]}]});
            let mut s = json!({"rings": [{"id": "r", "pills": [{"id": "p", "steps": [api, lane(&api)]}]}]});
            strip_keys(&mut s);
            assert_eq!(s["rings"][0]["pills"][0]["steps"], json!([want, lane(&want)]), "{}", c["headers"]);
        }
        let deep = json!({"type": "api", "headers": "Token: t"});
        let mut s =
            json!({"rings": [{"pills": [{"steps": [{"type": "if", "yesSteps": [{"type": "if", "yesSteps": [{"type": "if", "yesSteps": [deep]}]}]}]}]}]});
        let before = s.clone();
        strip_keys(&mut s);
        assert_eq!(s, before, "below the 3rd level no step runs");
        // an Ask AI with two questions keeps its lanes unused: blanked all the same
        let kept = |h: &str| json!({"type": "ai", "model": "jev", "questions": [{"id": "q1"}, {"id": "q2"}], "yesSteps": [{"type": "api", "headers": h}]});
        let mut s = json!({"rings": [{"pills": [{"steps": [kept("Token: t")]}]}]});
        strip_keys(&mut s);
        assert_eq!(s["rings"][0]["pills"][0]["steps"][0], kept("Token:"));
        let mut s = file["library"]["in"].clone();
        strip_keys(&mut s);
        assert_eq!(s, file["library"]["out"], "library pills and library rings' pills too");
    }
}
