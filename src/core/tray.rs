// The tray icon with its menu, and Start with Windows (a shortcut in the Startup folder). The icon lives on the host
// window (Rondell.Host); main.rs passes its messages to wndproc().
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

use serde_json::{json, Value};
use windows::{
    core::{w, Interface, BOOL, HSTRING, PCWSTR},
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::{
            CreateDIBSection, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
        },
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ},
            LibraryLoader::GetModuleHandleW,
            Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
        },
        UI::{
            Shell::{
                IShellLinkW, ShellLink, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
                NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetIconInfo, GetSystemMetrics, LoadImageW, PostMessageW,
                RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenuEx, HICON, ICONINFO, IMAGE_ICON, LR_DEFAULTCOLOR, MF_CHECKED,
                MF_GRAYED, MF_SEPARATOR, MF_STRING, SM_CXSMICON, SM_CYSMICON, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CLIPBOARDUPDATE, WM_CONTEXTMENU,
                WM_LBUTTONDBLCLK, WM_NULL, WM_SETTINGCHANGE,
            },
        },
    },
};

use super::Core;
use crate::{
    app::{post, App, Msg},
    brand, paths, store,
};

const WM_TRAY: u32 = WM_APP + 2; // WM_APP + 1: a second launch (main.rs)
const NIN_KEYSELECT: u32 = 0x401; // Enter on the icon (keyboard)

#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Settings = 1,
    History,
    Last,
    Startup,
    Pause,
    Restart,
    Exit,
    FileSearch, // its progress (greyed)
    FilesPause,
    Awake, // Keep awake's line (greyed)
    AwakeStop,
}

impl Item {
    fn from(id: u32) -> Option<Item> {
        [Item::Settings, Item::History, Item::Last, Item::Startup, Item::Pause, Item::Restart, Item::Exit, Item::FilesPause, Item::AwakeStop]
            .into_iter()
            .find(|i| *i as u32 == id)
    }
}

struct Tray {
    host: HWND,
    icon: HICON,
    paused_icon: HICON,
    taskbar_created: u32,
    startup: bool,
    paused: bool,
    shown: bool, // the shell took the icon
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

// At startup, on the app's host window
pub fn add(host: isize) {
    let host = HWND(host as _);
    let (icon, paused_icon) = load_icons();
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    TRAY.with(|t| *t.borrow_mut() = Some(Tray { host, icon, paused_icon, taskbar_created, startup: false, paused: false, shown: false }));
    show_icon();
    sync(&store::snapshot(), false);
}

// At exit: the icon goes at once (not when the mouse next passes over it)
pub fn remove() {
    TRAY.with(|t| {
        if let Some(t) = t.borrow_mut().take() {
            let nid = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: t.host, uID: 1, ..Default::default() };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                let _ = DestroyIcon(t.icon);
                let _ = DestroyIcon(t.paused_icon);
            }
        }
    });
}

// The settings changed (startup) or hotkeys were paused: the menu's checks, the icon and the tip follow, and the
// Startup shortcut is made or removed to match `startup`
pub fn sync(settings: &Value, paused: bool) {
    let startup = settings["startup"].as_bool().unwrap_or(false);
    let changed = TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let Some(t) = t.as_mut() else { return false };
        let changed = t.paused != paused;
        (t.startup, t.paused) = (startup, paused);
        changed
    });
    if changed {
        show_icon();
    }
    if !paths::is_install() {
        return;
    }
    // One job at a time, and only the newest sync acts: two quick toggles can't leave the older one's state
    static LATEST: AtomicU64 = AtomicU64::new(0);
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let gen = LATEST.fetch_add(1, Ordering::AcqRel) + 1;
    super::spawn_job("startup", move || {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        if LATEST.load(Ordering::Acquire) != gen {
            return;
        }
        let Some(dir) = paths::startup_dir() else { return };
        let exe = crate::rustyfiles::steady_exe();
        with_com(|| {
            if let Err(e) = sync_link(&dir, startup, &exe, exe.parent().unwrap_or(paths::root())) {
                crate::log(&format!("start with windows: {e}"));
            }
        });
    });
}

// The host window's messages for the tray; None: not the tray's
pub fn wndproc(_h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let created = TRAY.with(|t| t.borrow().as_ref().map(|t| t.taskbar_created)).unwrap_or(0);
    if msg == created && created != 0 {
        // Explorer restarted (or the taskbar came up after us): the icon is added again
        reload_icons(true);
        return Some(LRESULT(0));
    }
    // The taskbar turned light or dark: the icon in the other ink, and App sees what else changed (transparency effects
    // too broadcast it; the message goes on to others)
    if msg == WM_SETTINGCHANGE && lp.0 != 0 && unsafe { PCWSTR(lp.0 as _).to_string() }.is_ok_and(|s| s == "ImmersiveColorSet") {
        reload_icons(false);
        post(Msg::ColorsChanged);
        return None;
    }
    // Clipboard history's listener (core/clipboard): read on a worker, never here (N1)
    if msg == WM_CLIPBOARDUPDATE {
        super::send(super::CoreMsg::ClipChanged);
        return Some(LRESULT(0));
    }
    if msg != WM_TRAY {
        return None;
    }
    // NOTIFYICON_VERSION_4: the event in the low word of lParam, the anchor point in wParam
    match (lp.0 as u32) & 0xFFFF {
        WM_CONTEXTMENU => {
            let (x, y) = ((wp.0 & 0xFFFF) as i16 as i32, ((wp.0 >> 16) & 0xFFFF) as i16 as i32);
            if let Some(item) = menu(x, y) {
                command(item);
            }
        }
        // The default item: Settings…
        WM_LBUTTONDBLCLK | NIN_KEYSELECT => command(Item::Settings),
        _ => {}
    }
    Some(LRESULT(0))
}

// Handled after the window message, through App's queue (the menu's own loop may have run App's messages meanwhile)
fn command(item: Item) {
    post(Msg::Call(Box::new(move |app| super::with(|c| c.tray_command(app, item)))));
}

impl Core {
    fn tray_command(&mut self, app: &mut App, item: Item) {
        match item {
            Item::Settings => app.open_settings(None),
            Item::History => self.on_msg(app, super::CoreMsg::ShowAnswers { last: false }),
            Item::Last => self.on_msg(app, super::CoreMsg::ShowAnswers { last: true }),
            Item::Startup => {
                let on = !self.settings["startup"].as_bool().unwrap_or(false);
                if let Err(e) = store::update(|s| {
                    s.insert("startup".into(), on.into());
                }) {
                    crate::log(&format!("start with windows: {e}"));
                    app.hud(&format!("Start with Windows: {}", e.chars().take(50).collect::<String>()), 3000);
                }
            }
            Item::Pause => self.set_paused(!self.paused),
            Item::FilesPause => super::files::set_paused(!super::files::paused()),
            Item::FileSearch | Item::Awake => {}
            Item::AwakeStop => {
                super::system::keep_awake(None);
            }
            Item::Restart => {
                // The new process waits for this one to end (main.rs, --restart)
                match std::process::Command::new(crate::rustyfiles::steady_exe()).arg("--restart").spawn() {
                    Ok(_) => app.command(json!({"cmd": "quit"})),
                    Err(e) => {
                        crate::log(&format!("restart: {e}"));
                        app.hud(&format!("Restart: {}", e.to_string().chars().take(50).collect::<String>()), 3000);
                    }
                }
            }
            Item::Exit => app.command(json!({"cmd": "quit"})),
        }
    }
}

fn reload_icons(added_again: bool) {
    let (icon, paused_icon) = load_icons();
    TRAY.with(|t| {
        if let Some(t) = t.borrow_mut().as_mut() {
            unsafe {
                let _ = DestroyIcon(std::mem::replace(&mut t.icon, icon));
                let _ = DestroyIcon(std::mem::replace(&mut t.paused_icon, paused_icon));
            }
            if added_again {
                t.shown = false;
            }
        }
    });
    show_icon();
}

// The ring alone in the taskbar's ink (rondell.rc: 2 white on a dark taskbar, 3 near-black on a light one)
fn load_icons() -> (HICON, HICON) {
    unsafe {
        let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let instance = GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).ok();
        let id = if light_taskbar() { 3 } else { 2 };
        let icon = LoadImageW(instance, PCWSTR(id as _), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_default();
        let paused = faded(icon).unwrap_or(icon);
        (icon, paused)
    }
}

// Windows' mode for the taskbar and Start (SystemUsesLightTheme); missing = dark
fn light_taskbar() -> bool {
    let (mut light, mut size) = (0u32, 4u32);
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let read =
        unsafe { RegGetValueW(HKEY_CURRENT_USER, key, w!("SystemUsesLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut light as *mut u32 as _), Some(&mut size)) };
    read.is_ok() && light == 1
}

// The paused icon: the same ring at 40 % (design-core)
unsafe fn faded(icon: HICON) -> Option<HICON> {
    let mut info = ICONINFO::default();
    GetIconInfo(icon, &mut info).ok()?;
    let free = |info: &ICONINFO| {
        let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
        let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
    };
    let mut bm = BITMAP::default();
    if info.hbmColor.is_invalid() || GetObjectW(HGDIOBJ(info.hbmColor.0), size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as _)) == 0 {
        free(&info);
        return None;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight);
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(None);
    let read = GetDIBits(dc, info.hbmColor, 0, h as u32, Some(px.as_mut_ptr() as _), &mut bmi, DIB_RGB_COLORS);
    let mut bits = std::ptr::null_mut();
    let dib = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
    ReleaseDC(None, dc);
    let (true, Ok(dib)) = (read == h, dib) else {
        free(&info);
        return None;
    };
    fade_pixels(&mut px);
    std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
    let faint = ICONINFO { fIcon: BOOL(1), hbmColor: dib, ..info };
    let made = CreateIconIndirect(&faint).ok();
    let _ = DeleteObject(HGDIOBJ(dib.0));
    free(&info);
    made
}

// BGRA, straight alpha: the colour kept, 40 % as opaque
fn fade_pixels(px: &mut [u8]) {
    for p in px.as_chunks_mut::<4>().0 {
        p[3] = (p[3] as u32 * 2 / 5) as u8;
    }
}

// Adds the icon, or updates its picture and tip
fn show_icon() {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let Some(t) = t.as_mut() else { return };
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: t.host,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: if t.paused { t.paused_icon } else { t.icon },
            ..Default::default()
        };
        let tip: Vec<u16> = format!("{}{}", brand::NAME, if t.paused { " (paused)" } else { "" }).encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        unsafe {
            if t.shown {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            } else if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
                t.shown = true;
            }
            // else: no taskbar yet (early at logon); TaskbarCreated adds it
        }
    });
}

// The menu at the click; Some: the item chosen
fn menu(x: i32, y: i32) -> Option<Item> {
    let (host, startup, paused) = TRAY.with(|t| t.borrow().as_ref().map(|t| (t.host, t.startup, t.paused)))?;
    unsafe {
        let m = CreatePopupMenu().ok()?;
        let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(m, MF_STRING, Item::Settings as usize, w!("Settings…"));
        let _ = AppendMenuW(m, MF_STRING, Item::History as usize, w!("History"));
        let _ = AppendMenuW(m, MF_STRING, Item::Last as usize, w!("Last answer"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, check(startup), Item::Startup as usize, w!("Start with Windows"));
        let _ = AppendMenuW(m, check(paused), Item::Pause as usize, w!("Pause hotkeys"));
        // File search, when it's on: its progress and its own pause (while there's work to pause)
        if let Some((line, files_pause)) = super::files::tray() {
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            let line: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
            let _ = AppendMenuW(m, MF_STRING | MF_GRAYED, Item::FileSearch as usize, PCWSTR(line.as_ptr()));
            if let Some(files_paused) = files_pause {
                let _ = AppendMenuW(m, check(files_paused), Item::FilesPause as usize, w!("Pause file search"));
            }
        }
        // While a System step keeps the PC awake: until when, and a way to stop it
        if let Some(line) = super::system::tray() {
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            let line: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
            let _ = AppendMenuW(m, MF_STRING | MF_GRAYED, Item::Awake as usize, PCWSTR(line.as_ptr()));
            let _ = AppendMenuW(m, MF_STRING, Item::AwakeStop as usize, w!("Stop keeping awake"));
        }
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, Item::Restart as usize, w!("Restart"));
        let _ = AppendMenuW(m, MF_STRING, Item::Exit as usize, w!("Exit"));
        let _ = SetMenuDefaultItem(m, Item::Settings as u32, 0);
        // Without the foreground the menu wouldn't close on a click elsewhere; WM_NULL after it: KB135788
        let _ = SetForegroundWindow(host);
        let id = TrackPopupMenuEx(m, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, x, y, host, None).0 as u32;
        let _ = PostMessageW(Some(host), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        Item::from(id)
    }
}

// --- Start with Windows: a shortcut in the user's Startup folder (a .lnk) ---

fn with_com(f: impl FnOnce()) {
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        f();
        if com {
            CoUninitialize();
        }
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(Some(0)).collect()
}

// Rondell.lnk → the exe when wanted (written only when missing or pointing elsewhere), gone otherwise
fn sync_link(dir: &Path, want: bool, exe: &Path, workdir: &Path) -> Result<(), String> {
    let link = dir.join(brand::STARTUP_LINK);
    if !want {
        return match std::fs::remove_file(&link) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", link.display())),
            _ => Ok(()),
        };
    }
    if link.exists() && read_link(&link).is_some_and(|(target, args)| same_path(&target, exe) && args.is_empty()) {
        return Ok(());
    }
    write_link(&link, exe, workdir).map_err(|e| format!("{}: {e}", link.display()))
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

// (target, arguments)
fn read_link(link: &Path) -> Option<(PathBuf, String)> {
    unsafe {
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        sl.cast::<IPersistFile>().ok()?.Load(PCWSTR(wide(link.as_os_str()).as_ptr()), STGM_READ).ok()?;
        let mut target = [0u16; 1024];
        sl.GetPath(&mut target, std::ptr::null_mut(), 0).ok()?;
        let mut args = [0u16; 1024];
        sl.GetArguments(&mut args).ok()?;
        let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        Some((PathBuf::from(s(&target)), s(&args)))
    }
}

fn write_link(link: &Path, exe: &Path, workdir: &Path) -> windows::core::Result<()> {
    unsafe {
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let exe_w = wide(exe.as_os_str());
        sl.SetPath(PCWSTR(exe_w.as_ptr()))?;
        sl.SetArguments(w!(""))?;
        sl.SetWorkingDirectory(PCWSTR(wide(workdir.as_os_str()).as_ptr()))?;
        sl.SetDescription(&HSTRING::from(brand::NAME))?;
        sl.SetIconLocation(PCWSTR(exe_w.as_ptr()), 0)?;
        sl.cast::<IPersistFile>()?.Save(PCWSTR(wide(link.as_os_str()).as_ptr()), true)
    }
}

// Uninstall (update.rs): the shortcut goes when it starts a program in the app folder being deleted (`app`); another
// copy's, or one the user pointed elsewhere, stays
pub fn remove_link(dir: &Path, app: &Path) {
    with_com(|| {
        let link = dir.join(brand::STARTUP_LINK);
        if read_link(&link).is_some_and(|(target, _)| inside(&target, app)) {
            let _ = std::fs::remove_file(&link);
        }
    });
}

// `target` is a file in `folder` or below it (letter case aside; never through a "..")
pub fn inside(target: &Path, folder: &Path) -> bool {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase().replace('/', "\\");
    let (t, f) = (lower(target), lower(folder));
    let f = f.trim_end_matches('\\');
    !f.is_empty() && t.strip_prefix(f).is_some_and(|rest| rest.len() > 1 && rest.starts_with('\\')) && !t.split('\\').any(|c| c == "..")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rondell-tray-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    // Uninstall removes a shortcut only when it starts something in the app folder being deleted
    #[test]
    fn only_links_into_the_app_folder_go() {
        let app = Path::new(r"C:\Users\Ю\AppData\Local\RondellApp\current");
        let ok = |t: &str| inside(Path::new(t), app);
        assert!(ok(r"C:\Users\Ю\AppData\Local\RondellApp\current\rondell.exe"));
        assert!(ok(r"c:\users\ю\appdata\local\rondellapp\CURRENT\sub\rondell.exe"));
        assert!(ok("C:/Users/Ю/AppData/Local/RondellApp/current/rondell.exe"));
        assert!(inside(Path::new(r"C:\Users\Ю\AppData\Local\RondellApp\current\rondell.exe"), Path::new(r"C:\Users\Ю\AppData\Local\RondellApp\current\")));
        assert!(!ok(r"C:\Users\Ю\AppData\Local\RondellApp\current"));
        assert!(!ok(r"C:\Users\Ю\AppData\Local\RondellApp\current2\rondell.exe"));
        assert!(!ok(r"C:\Users\Ю\AppData\Local\RondellApp\current\..\..\Other\rondell.exe"));
        assert!(!ok(r"D:\Apps\Rondell\rondell.exe"));
        assert!(!ok(r"C:\Program Files\Other\other.exe"));
        assert!(!ok(""));
        assert!(!inside(Path::new(r"C:\x\rondell.exe"), Path::new("")));
    }

    #[test]
    fn paused_keeps_the_ink_at_40_percent() {
        let mut px = [255, 255, 255, 255, 10, 20, 30, 0];
        fade_pixels(&mut px);
        assert_eq!(px, [255, 255, 255, 102, 10, 20, 30, 0]);
    }

    #[test]
    fn uninstall_removes_the_shortcut_into_its_folder_only() {
        let d = temp_dir("uninstall");
        let exe = std::env::current_exe().unwrap();
        let app = exe.parent().unwrap();
        let link = d.join(brand::STARTUP_LINK);
        with_com(|| {
            write_link(&link, &exe, &d).unwrap();
            write_link(&d.join("Other.lnk"), &exe, &d).unwrap();
        });
        remove_link(&d, app);
        assert!(!link.exists() && d.join("Other.lnk").exists(), "Rondell's goes, another name stays");
        with_com(|| write_link(&link, &d.join("elsewhere.exe"), &d).unwrap());
        remove_link(&d, app);
        assert!(link.exists(), "one that starts another copy stays");
        std::fs::write(&link, b"x").unwrap();
        remove_link(&d, app);
        assert!(link.exists(), "a file that isn't a shortcut stays");
        let _ = std::fs::remove_dir_all(&d);
    }

    // RustyFiles' store: the shortcut through its `current` junction outlives an update, and Remove still finds it
    #[test]
    fn a_shortcut_through_a_junction_keeps_that_path() {
        // In its long form, as a shortcut keeps it: %TEMP% can hold a short name (RUNNER~1 on GitHub)
        let long = temp_dir("junction").canonicalize().unwrap();
        let d = PathBuf::from(long.to_str().unwrap().trim_start_matches(r"\\?\"));
        let home = d.join("rondell");
        for version in ["1.1.0", "1.2.0"] {
            std::fs::create_dir_all(home.join(version)).unwrap();
            std::fs::write(home.join(version).join("rondell.exe"), version).unwrap();
        }
        let current = home.join("current");
        let point = |version: &str| {
            let _ = std::fs::remove_dir(&current);
            let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&current).arg(home.join(version)).output().unwrap();
            assert!(made.status.success(), "{made:?}");
        };
        point("1.1.0");
        let exe = current.join("rondell.exe");
        with_com(|| sync_link(&d, true, &exe, &current).unwrap());
        point("1.2.0");
        with_com(|| {
            let (target, _) = read_link(&d.join(brand::STARTUP_LINK)).unwrap();
            assert!(same_path(&target, &exe), "{target:?}");
            assert_eq!(std::fs::read_to_string(target).unwrap(), "1.2.0");
        });
        remove_link(&d, &home);
        assert!(!d.join(brand::STARTUP_LINK).exists());
        let _ = std::fs::remove_dir(&current);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn startup_link_follows_the_setting() {
        let d = temp_dir("link");
        let exe = std::env::current_exe().unwrap();
        with_com(|| {
            sync_link(&d, true, &exe, &d).unwrap();
            let (target, args) = read_link(&d.join(brand::STARTUP_LINK)).unwrap();
            assert!(same_path(&target, &exe), "{target:?}");
            assert_eq!(args, "");
            // Up to date: not written again
            let before = std::fs::metadata(d.join(brand::STARTUP_LINK)).unwrap().modified().unwrap();
            sync_link(&d, true, &exe, &d).unwrap();
            assert_eq!(std::fs::metadata(d.join(brand::STARTUP_LINK)).unwrap().modified().unwrap(), before);
            sync_link(&d, false, &exe, &d).unwrap();
            assert!(!d.join(brand::STARTUP_LINK).exists());
            sync_link(&d, false, &exe, &d).unwrap();
        });
        let _ = std::fs::remove_dir_all(&d);
    }
}
