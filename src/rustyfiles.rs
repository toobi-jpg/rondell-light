// Rondell as an add-on of the file manager RustyFiles (docs/rustyfiles.md). Its store unpacks the release's ZIP into
// <root>\rondell\<version>\, names the version in <root>\rondell\installed.json, and points the junction
// <root>\rondell\current at it. It updates and removes that copy itself; this file is what Rondell does for it. The exe is
// the installer's own: where it lies says which copy it is.
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, WPARAM},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
        UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE},
    },
};

use crate::{brand, core::tray::inside, paths, update, win};

// How long Remove waits for the running copy to save and exit (App::quit takes about 2 s)
const EXIT_WAIT_MS: u32 = 10_000;

// <root>\rondell, when this exe is the store's copy
pub fn home() -> Option<&'static Path> {
    static HOME: OnceLock<Option<PathBuf>> = OnceLock::new();
    HOME.get_or_init(|| std::env::current_exe().ok().filter(|_| paths::is_install()).and_then(|exe| home_of(&exe, |f| f.is_file()))).as_deref()
}

fn home_of(exe: &Path, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let home = exe.parent()?.parent()?;
    (home.file_name()?.eq_ignore_ascii_case(brand::ID) && is_file(&home.join("installed.json"))).then(|| home.to_path_buf())
}

// This exe by a path that lasts, for what starts Rondell later (Start with Windows, the rondell:// link, Restart): each
// update of the store's copy is a new folder, so through `current`. RustyFiles' portable copy has none
pub fn steady_exe() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    home().zip(exe.file_name()).map(|(home, name)| home.join("current").join(name)).filter(|steady| steady.is_file()).unwrap_or(exe)
}

// RustyFiles' Open button started this process: it passes its theme and language, which a shortcut doesn't
pub fn opened() -> bool {
    home().is_some() && std::env::args().any(|a| a == "--theme")
}

// Another Rondell runs already. RustyFiles' update leaves the old version running: the installed one asks it to exit, and
// main waits to take its place. false: the running copy is this version, or none of the store's
pub fn ends_older() -> bool {
    let Some((home, (window, running))) = home().zip(running()) else { return false };
    let version = std::fs::read(home.join("installed.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let version = version.as_ref().and_then(|v| v["version"].as_str()).unwrap_or("");
    if !is_older(&real(&std::env::current_exe().unwrap_or_default()), &running, &real(home), version) {
        return false;
    }
    crate::log("rustyfiles: an older version runs, this one takes its place");
    unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok()
}

// Real paths (no junction): this exe is the installed version's and the running one is another version's
fn is_older(exe: &Path, running: &Path, home: &Path, version: &str) -> bool {
    !version.is_empty() && exe.parent() == Some(&home.join(version)) && inside(running, home) && running.parent() != exe.parent()
}

// RustyFiles' Remove starts the add-on's program with this argument alone, waits up to 120 s for its end, then ends what
// still runs in its folder and deletes that
pub const UNINSTALL: &str = "--uninstall";

// The store's running copy saves and exits; then what started it goes, and the downloads after a question, unless the
// installer's Rondell is there too: it uses the same ones. A second call finds nothing left to do; any other copy does
// nothing here.
pub fn uninstall() {
    let Some(home) = home() else { return };
    if let Some((window, _)) = running().filter(|(_, exe)| inside(exe, &real(home))) {
        close(window);
    }
    update::forget(home);
    if running().is_none() && !update::installed_exe().is_file() {
        update::delete_leftovers();
    }
}

// The running Rondell's host window and its program
fn running() -> Option<(HWND, PathBuf)> {
    let window = unsafe { FindWindowW(&HSTRING::from(brand::HOST_CLASS), PCWSTR::null()) }.ok()?;
    Some((window, real(Path::new(&win::process_image(window)?))))
}

// A path without junctions, as canonicalize writes it; one that can't be opened stays
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn close(window: HWND) {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return };
        if PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok() {
            WaitForSingleObject(process, EXIT_WAIT_MS);
        }
        let _ = CloseHandle(process);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "light"))]
    #[test]
    fn the_stores_copy_is_known_by_its_folder() {
        let root = r"C:\Users\Ю\AppData\Local\rustyfiles-addons";
        let installed = |f: &Path| f == Path::new(root).join("rondell").join("installed.json");
        let home = |exe: &str| home_of(Path::new(exe), installed);
        let want = Some(Path::new(root).join("rondell"));
        assert_eq!(home(&format!(r"{root}\rondell\1.1.0\rondell.exe")), want);
        assert_eq!(home(&format!(r"{root}\rondell\current\rondell.exe")), want, "through the junction");
        for other in [
            r"C:\Users\Ю\AppData\Local\RondellApp\current\rondell.exe".to_string(), // the installer's
            format!(r"{root}\hypertask\1.1.0\rondell.exe"),
            format!(r"{root}\rondell\rondell.exe"),
            r"D:\rondell\1.1.0\rondell.exe".into(), // no installed.json
            r"C:\rondell.exe".into(),
        ] {
            assert_eq!(home(&other), None, "{other}");
        }
    }

    #[test]
    fn only_the_installed_version_ends_an_older_one() {
        let home = Path::new(r"\\?\C:\a\rondell");
        let older = |exe: &str, running: &str, version: &str| is_older(Path::new(exe), Path::new(running), home, version);
        let (new, old) = (r"\\?\C:\a\rondell\1.2.0\rondell.exe", r"\\?\C:\a\rondell\1.1.0\rondell.exe");
        assert!(older(new, old, "1.2.0"));
        assert!(!older(new, new, "1.2.0"), "the same version: it opens Settings");
        assert!(!older(old, new, "1.2.0"), "an old shortcut never brings the old version back");
        assert!(!older(new, r"\\?\C:\Users\x\AppData\Local\RondellApp\current\rondell.exe", "1.2.0"), "the installer's copy stays");
        assert!(!older(new, old, ""), "no readable installed.json");
    }
}
