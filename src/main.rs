// Rondell: one exe. The UI thread runs Slint, the composition layers, the WebViews and the core (core/, driven by
// app::Msg); blocking work runs on worker threads. The map is docs/architecture.md.
#![windows_subsystem = "windows"]

mod answer;
mod app;
mod assets;
mod attach;
mod brand;
mod clip_panel;
mod comp;
mod core;
mod crash;
mod diag;
mod fonts;
mod frame;
mod http;
mod icons;
mod look;
mod mark;
mod notes;
mod notes_files;
mod panel;
mod paths;
mod perf;
mod picker;
mod pure;
mod qsguard;
mod rustyfiles;
mod saveas;
mod services;
mod settings;
mod sound;
mod store;
mod update;
mod win;

use std::{rc::Rc, sync::Mutex, time::Duration};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{
    winit_030::{winit::event::WindowEvent, EventResult, WinitWindowAccessor},
    ComponentHandle, Timer, TimerMode,
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT,
            LibraryLoader::{GetModuleHandleW, SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32},
            Threading::{CreateMutexW, WaitForSingleObject},
        },
        UI::{
            HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            WindowsAndMessaging::{
                AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, FindWindowW, GetWindowThreadProcessId, MessageBoxW, PostMessageW, RegisterClassW,
                SendMessageTimeoutW, MB_ICONERROR, MB_ICONINFORMATION, SMTO_ABORTIFHUNG, WM_APP, WM_CLOSE, WM_COPYDATA, WM_ENDSESSION, WM_QUERYENDSESSION,
                WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
};

use app::{post, App, Msg};

slint::include_modules!();

// A second launch asks the running Rondell to open Settings
const WM_SHOW_SETTINGS: u32 = WM_APP + 1;
// … or hands it a launch (--ring / --pill / --link) as WM_COPYDATA with this tag, at most this many bytes
const LAUNCH_TAG: usize = 0x524F_4C31;
const LAUNCH_MAX: u32 = 4096;
const LOG_MAX: u64 = 1024 * 1024;

fn main() {
    unsafe {
        // DLLs that are loaded later come from System32 only, never from the exe's folder or the current directory
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
    // An install starts in its own folder, and what it starts takes that over and may outlive it: an update can't replace
    // a folder that a program works in
    if let Some(home) = paths::home_dir().filter(|_| paths::is_install()) {
        let _ = std::env::set_current_dir(home);
    }
    // File search's extraction helper (PDFs, OCR: core/files/text.rs), a child of the running Rondell: nothing else starts
    if std::env::args().nth(1).as_deref() == Some("--extract") {
        core::files::extract_helper();
        return;
    }
    // Voice input's helper (core/voice/helper.rs), a child of the running Rondell: the speech model and the mic
    if std::env::args().nth(1).as_deref() == Some("--voice") {
        core::voice::voice_helper();
        return;
    }
    // The hotkey recorder's key catch (core/keycatch.rs), a child of the running Rondell while Settings records a key
    if std::env::args().nth(1).as_deref() == Some("--catch-keys") {
        core::keycatch::catch_keys_helper(std::env::args().nth(2).and_then(|h| h.parse().ok()).unwrap_or(0));
        return;
    }
    // A Find files row's Windows menu (core/engine/shellmenu.rs), a child of the running Rondell: shell extensions run there
    if std::env::args().nth(1).as_deref() == Some("--shellmenu") {
        core::engine::shellmenu::shell_menu_helper();
        return;
    }
    // RustyFiles removes its add-on: the copy it runs exits and what starts it goes, before any window
    if std::env::args().nth(1).as_deref() == Some(rustyfiles::UNINSTALL) {
        rustyfiles::uninstall();
        return;
    }
    // Uninstall's question (update.rs) alone, as the uninstall hook asks it: how a test build shows it
    if std::env::args().nth(1).as_deref() == Some(update::UNINSTALL_ASK) {
        update::uninstall_ask();
        return;
    }
    // The update check alone (update.rs), started by a Rondell whose last run ended badly
    if std::env::args().nth(1).as_deref() == Some(update::UPDATE_CHECK) {
        update::check_if_due(true);
        return;
    }
    // Velopack's install / update / uninstall hooks exit here; after the helpers, which never get its arguments
    let restarted = update::startup();
    // rondell.exe --ring / --pill / --link from another tool: the running Rondell is handed it, else this one does it
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flagged = args.first().is_some_and(|a| pure::is_launch_flag(a));
    let launch = pure::launch_args(&args);
    // Wherever a panic happens it's logged; workers catch theirs (core::spawn_job), the UI thread its messages (app.rs).
    // Only where and what kind (N3): a panic's text can quote what it was working on (a selection, a prompt).
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map_or_else(|| "unknown place".to_string(), |l| format!("{}:{}", l.file(), l.line()));
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        log(&format!("panic in {thread} at {place} ({})", panic_kind(info.payload())));
        win::hide_cursor(false); // never left hidden (an open ring hides it again on its next tick)
    }));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); // the manifest says so too
        let _mutex = CreateMutexW(None, true, &HSTRING::from(brand::MUTEX));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // The tray's Restart started this one, or RustyFiles updated the add-on: the old process is quitting, it's waited
            // for (not forever)
            let restart = (!flagged && args.iter().any(|a| a == "--restart")) || rustyfiles::ends_older();
            let owned = restart && _mutex.as_ref().is_ok_and(|m| matches!(WaitForSingleObject(*m, 10_000), WAIT_OBJECT_0 | WAIT_ABANDONED));
            // a launch it refused (a pill's link, a blank name) does nothing at all
            if !owned {
                if launch.is_some() || !flagged {
                    show_running(launch);
                }
                return;
            }
        }
        std::mem::forget(_mutex);
    }
    // A downloaded update, checked again, replaces this one before anything opens (Rondell exits)
    update::apply_pending(restarted);
    // This run's marker; one the last run left starts an update check
    crash::start();
    perf::init();
    let problem = store::init().unwrap_or_else(|e| {
        log(&format!("startup: {e}"));
        let text: Vec<u16> = format!("{} can't start: {e}", brand::NAME).encode_utf16().chain(Some(0)).collect();
        unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), &HSTRING::from(brand::NAME), MB_ICONERROR) };
        std::process::exit(1);
    });
    // Ended (killed, crashed) while a ring hid the cursor: the system cursors come back. Each ring has its own
    // hideCursor, so any ring that hides it may have left it hidden
    if store::snapshot()["rings"].as_array().is_some_and(|r| r.iter().any(|r| r["hideCursor"] == true)) {
        win::restore_cursors();
    }

    slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_window_attributes_hook(|a| {
            use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
            a.with_active(false).with_skip_taskbar(true)
        })
        .select()
        .unwrap_or_else(|e| fatal("backend", e));
    fonts::han_fallback(&mut slint::fontique_011::shared_collection());
    attach::sweep_pastes();
    core::engine::sweep_shots();
    core::engine::generate::sweep_made();

    let ui = Overlay::new().unwrap_or_else(|e| fatal("overlay", e));
    ui.set_app_name(brand::NAME.into());
    ui.on_pill_clicked(|i| post(Msg::PillClicked(i as usize)));
    ui.on_pill_edit(|i| post(Msg::EditPill(i as usize)));
    ui.on_submit(|text| post(Msg::Submit(text.to_string())));
    ui.on_cancel(|| post(Msg::Cancel));
    ui.on_prompt_edited(|| post(Msg::PromptEdited));
    ui.on_chord_key(|text| core::hook::chord_text(&text));
    ui.on_attach(|| post(Msg::Pick));
    ui.on_remove_chip(|i| post(Msg::RemoveChip(i as usize)));
    ui.on_status_answer(|send| post(Msg::AskAnswer(send)));
    ui.on_stop_runs(|| core::emit(core::UiEvent::StopRuns));
    ui.on_find_move(|key| post(Msg::FindMove(key.to_string())));
    ui.on_find_open(|i, gen, reveal| post(Msg::FindOpen(i, gen, reveal)));
    ui.on_find_copy(|i, gen| post(Msg::FindCopy(i, gen)));
    ui.on_find_key(|key| post(Msg::FindKey(app::find_pick(&key))));
    ui.on_find_act(|| post(Msg::FindAct));
    ui.on_find_hover(|| post(Msg::FindHover));
    ui.on_find_peek(|| post(Msg::FindPeek));
    ui.on_find_acts(|i, gen| post(Msg::FindActs(i, gen)));
    ui.on_acts_move(|key| post(Msg::ActsMove(key.to_string())));
    ui.on_acts_run(|i| post(Msg::ActsRun(i)));
    ui.on_acts_hover(|i| post(Msg::ActsHover(i)));
    ui.on_find_away(|| post(Msg::FindAway));
    ui.on_find_rename(|| post(Msg::FindRename));
    ui.on_rename_done(|name| post(Msg::RenameDone(name.to_string())));
    ui.on_rename_cancel(|| post(Msg::RenameCancel));
    ui.on_find_restore(|| post(Msg::FindRestore));
    ui.on_cont_go(|| post(Msg::ContGo));
    ui.on_cont_new(|| post(Msg::ContNew));
    ui.on_mic_click(|| post(Msg::Mic(core::voice::MicIn::Click)));
    ui.on_mic_press(|down| post(Msg::Mic(if down { core::voice::MicIn::Down } else { core::voice::MicIn::Up })));
    ui.on_mic_menu(|| post(Msg::MicMenu));
    ui.on_menu_pick(|i| post(Msg::MicPick(i)));
    ui.on_menu_hold_toggle(|| post(Msg::MicHold));
    ui.on_menu_close(|| post(Msg::MicMenuClose));
    ui.on_paste_files(|| match attach::from_clipboard() {
        Some(paths) => {
            post(Msg::Attach(paths));
            true
        }
        None => false,
    });
    // Files dropped on the prompt bar (winit takes OLE drops; the window region keeps them to what's shown). Renders
    // are counted at RedrawRequested: the software renderer has no set_rendering_notifier
    ui.window().on_winit_window_event(|_, event| match event {
        WindowEvent::DroppedFile(path) => {
            post(Msg::Attach(vec![path.clone()]));
            EventResult::PreventDefault
        }
        WindowEvent::RedrawRequested => {
            perf::count("render.overlay");
            EventResult::Propagate
        }
        _ => EventResult::Propagate,
    });
    // Alt+F4 acts as Escape; the window must never go away
    ui.window().on_close_requested(|| {
        post(Msg::Cancel);
        slint::CloseRequestResponse::KeepWindowShown
    });

    let header = PanelHeader::new().unwrap_or_else(|e| fatal("panel header", e));
    header.on_close_panel(|| post(Msg::ClosePanel));
    header.on_press(|| post(Msg::HeaderPress));
    header.on_drag(|dx, dy| post(Msg::HeaderDrag(dx, dy)));
    header.on_drag_end(|| post(Msg::HeaderDragEnd));
    header.on_history(|| post(Msg::PanelHistory));
    header.on_pin(|on| post(Msg::PanelPin(on)));
    header.window().on_close_requested(|| {
        post(Msg::ClosePanel);
        slint::CloseRequestResponse::KeepWindowShown
    });
    header.window().on_winit_window_event(|_, event| {
        if matches!(event, WindowEvent::RedrawRequested) {
            perf::count("render.header");
        }
        EventResult::Propagate
    });

    let comp = comp::Comp::new().unwrap_or_else(|e| fatal("compositor", e));
    let body = panel::Panel::new(&answer::BODY).unwrap_or_else(|e| fatal("panel window", e));
    let answer = answer::AnswerPanel::new(&comp, header.clone_strong(), body).unwrap_or_else(|e| fatal("answer panel", e));
    let settings = settings::Settings::new(&comp).unwrap_or_else(|e| fatal("settings window", e));
    let notes = notes::Notes::new(&comp).unwrap_or_else(|e| fatal("note window", e));
    let clip = clip_panel::ClipPanel::new(&comp).unwrap_or_else(|e| fatal("clipboard panel", e));
    let host = create_host_window().unwrap_or_else(|e| fatal("host window", e));
    app::install(App::new(ui.clone_strong(), comp, answer, settings, notes, clip, host));
    core::install(core::Core::new());
    notes::load_later();
    frame::load_kept();
    app::with(move |a| core::with(|c| c.started(a, problem, launch)));
    // A click outside closes the answer panel once it has been clicked (answer.rs foreground)
    win::watch_foreground(|h| post(Msg::Foreground(h)));

    ui.show().unwrap_or_else(|e| fatal("show overlay", e));
    header.show().unwrap_or_else(|e| fatal("show panel header", e));
    // The Slint windows' handles exist once the event loop runs; the timer stops once both are attached
    let attach = Rc::new(Timer::default());
    let (weak_ui, weak_header) = (ui.as_weak(), header.as_weak());
    let (ui_done, header_done) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
    let me = Rc::downgrade(&attach);
    attach.start(TimerMode::Repeated, Duration::from_millis(5), move || {
        if !ui_done.get() {
            if let Some(h) = weak_ui.upgrade().and_then(|ui| hwnd_of(ui.window())) {
                app::with(move |a| a.attach_overlay(h));
                ui_done.set(true);
            }
        }
        if !header_done.get() {
            if let Some(h) = weak_header.upgrade().and_then(|w| hwnd_of(w.window())) {
                app::with(move |a| a.answer_mut().attach_header(h));
                header_done.set(true);
            }
        }
        if ui_done.get() && header_done.get() {
            if let Some(t) = me.upgrade() {
                t.stop();
            }
        }
    });
    // Sent pasted bitmaps go once they're a day old, a crashed copy's screenshots once 10 minutes old, also when Rondell
    // runs for days; the update check runs once a day has passed (and a minute after start)
    let sweep = Timer::default();
    sweep.start(TimerMode::Repeated, Duration::from_secs(3600), || {
        core::spawn_job("sweep pastes", attach::sweep_pastes);
        core::spawn_job("sweep shots", core::engine::sweep_shots);
        core::spawn_job("sweep made", core::engine::generate::sweep_made);
        update::check_later();
    });
    Timer::single_shot(Duration::from_secs(60), update::check_later);
    Timer::single_shot(Duration::ZERO, || win::keep_event_window(ask_exit)); // the event loop's window exists once it runs
    slint::run_event_loop_until_quit().unwrap_or_else(|e| fatal("event loop", e));
    win::hide_cursor(false);
    core::tray::remove();
    // Nothing of ours stays held down once we're gone
    core::hook::release_stuck();
    drop((attach, sweep));
    // The WebViews, composition and child processes go now, while every thread still runs. Left in their thread-locals
    // they'd be released inside ExitProcess (the other threads gone, the loader lock held), which faults after
    // clean_exit. The core first (it may call App), the compositor's layers before the compositor
    drop(core::uninstall());
    mark::close();
    drop(app::uninstall());
    drop((ui, header));
    crash::clean_exit();
}

// Startup can't go on: the reason goes to the log
fn fatal(what: &str, e: impl std::fmt::Display) -> ! {
    log(&format!("startup: {what}: {e}"));
    std::process::exit(1);
}

fn hwnd_of(window: &slint::Window) -> Option<HWND> {
    let handle = window.window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as _)),
        _ => None,
    }
}

// A panic's payload by its type, never its text (N3)
pub fn panic_kind(payload: &(dyn std::any::Any + Send)) -> &'static str {
    if payload.is::<&str>() || payload.is::<String>() {
        "message"
    } else {
        "other payload"
    }
}

// %LOCALAPPDATA%\Rondell\rondell.log, from any thread; past 1 MB the old lines move to rondell.log.old
pub fn log(s: &str) {
    use std::io::Write;
    static LOCK: Mutex<()> = Mutex::new(());
    let _one_at_a_time = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let file = paths::log_file();
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = std::fs::rename(&file, file.with_extension("log.old"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = writeln!(f, "{s}");
    }
}

// Another program closed one of our windows (taskkill without /F, an installer): the tray's Exit
pub fn ask_exit() {
    post(Msg::Call(Box::new(|a| a.quit())));
}

// Rondell already runs: it opens Settings, or does the launch another tool asked for (this process may hand it the
// foreground: the user just started it)
fn show_running(launch: Option<pure::Launch>) {
    for _ in 0..20 {
        unsafe {
            if let Ok(h) = FindWindowW(&HSTRING::from(brand::HOST_CLASS), PCWSTR::null()) {
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                match &launch {
                    // UTF-16 JSON, which the host's WM_COPYDATA reads back (launch_of)
                    Some(l) => {
                        let text: Vec<u16> = launch_json(l).encode_utf16().collect();
                        let data = COPYDATASTRUCT { dwData: LAUNCH_TAG, cbData: (text.len() * 2) as u32, lpData: text.as_ptr() as _ };
                        SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 2000, None);
                    }
                    None => {
                        let _ = PostMessageW(Some(h), WM_SHOW_SETTINGS, WPARAM(0), LPARAM(0));
                    }
                }
                return;
            }
            // The closed versions from before this repository (1.0.2 and older) have this window's name instead, and don't take
            // a launch from here: the user closes that copy
            if FindWindowW(w!("Rondel.Host"), PCWSTR::null()).is_ok() {
                let text = w!("An older Rondell is running. Right-click its icon near the clock and choose Exit. Then start this one again.");
                MessageBoxW(None, text, w!("Rondell"), MB_ICONINFORMATION);
                return;
            }
        }
        // It may be starting up
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn launch_json(l: &pure::Launch) -> String {
    match l {
        pure::Launch::Ring(name) => serde_json::json!({ "ring": name }),
        pure::Launch::Pill(name) => serde_json::json!({ "pill": name }),
        pure::Launch::Link(name) => serde_json::json!({ "link": name }),
    }
    .to_string()
}

// A second launch's WM_COPYDATA: only our tag, at most LAUNCH_MAX bytes of UTF-16 JSON {ring}, {pill} or {link}, read
// as bytes (lpData needn't be aligned for u16)
unsafe fn launch_of(lp: LPARAM) -> Option<pure::Launch> {
    let data = (lp.0 as *const COPYDATASTRUCT).as_ref()?;
    if data.dwData != LAUNCH_TAG || data.cbData > LAUNCH_MAX || data.cbData % 2 != 0 || data.lpData.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize);
    let units: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    let v: serde_json::Value = serde_json::from_str(&String::from_utf16(&units).ok()?).ok()?;
    match (v["ring"].as_str(), v["pill"].as_str(), v["link"].as_str()) {
        (Some(name), None, None) => Some(pure::Launch::Ring(name.into())),
        (None, Some(name), None) => Some(pure::Launch::Pill(name.into())),
        (None, None, Some(name)) => Some(pure::Launch::Link(name.into())),
        _ => None,
    }
}

// The app's message window: a hidden top-level window so a second launch (and the tray's TaskbarCreated) can find it,
// and logoff / shutdown reach it. Hidden on purpose (a visible one would sit in z-order next to the ring and focus
// tricks), so taskkill without /F doesn't reach it; its WM_CLOSE reaches winit's event window and the backdrop instead,
// which Exit too.
fn create_host_window() -> windows::core::Result<HWND> {
    unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_SHOW_SETTINGS => {
                post(Msg::Core(core::CoreMsg::ShowSettings { pill: None }));
                return LRESULT(0);
            }
            WM_COPYDATA => {
                if let Some(l) = launch_of(lp) {
                    post(Msg::Core(core::CoreMsg::Launch(l)));
                    return LRESULT(1);
                }
            }
            // Asked to close (WM_CLOSE from another program): Exit, not just this window gone
            WM_CLOSE => {
                ask_exit();
                return LRESULT(0);
            }
            // Logoff or shutdown: it may go ahead; once it does, Exit at once
            WM_QUERYENDSESSION => return LRESULT(1),
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    crash::clean_exit(); // first: the process may end at any moment now
                    app::end_session();
                }
                return LRESULT(0);
            }
            _ => {}
        }
        if let Some(r) = core::tray::wndproc(h, msg, wp, lp) {
            return r;
        }
        DefWindowProcW(h, msg, wp, lp)
    }
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let name = HSTRING::from(brand::HOST_CLASS);
        let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: PCWSTR(name.as_ptr()), ..Default::default() };
        RegisterClassW(&class);
        CreateWindowExW(WS_EX_TOOLWINDOW, &name, &HSTRING::from(brand::NAME), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)
    }
}
