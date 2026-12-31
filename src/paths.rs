// Every file and folder the app uses. The app's folder (root) is the exe's, or the repository a test build runs from:
// the folder holding Rondell.defaults.json, looked for only next to the exe and in the repository layout
// (pure::root_candidates), never in any other ancestor. The app reads that file, the catalog and the notices from the
// exe itself (assets.rs), so an installed exe needs nothing beside it.
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData, FOLDERID_Startup, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
};

use crate::{brand, pure};

pub const DEFAULTS: &str = "Rondell.defaults.json";

// The folder holding Rondell.defaults.json; without one, the exe's folder
pub fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let exe = std::env::current_exe().unwrap_or_default();
        let candidates = pure::root_candidates(&exe);
        candidates.iter().find(|d| d.join(DEFAULTS).is_file()).or(candidates.first()).cloned().unwrap_or_default()
    })
}

// The build people run: an exe outside cargo's target folder, with RONDELL_DEV unset. Every other one is a test build,
// which keeps its files beside the repository and leaves the user's own files, Startup folder and link alone; a test
// run is never an install
pub fn is_install() -> bool {
    let exe = std::env::current_exe().unwrap_or_default();
    !cfg!(test) && installed(&exe, std::env::var_os("RONDELL_DEV").is_some(), cfg!(rondell_ship), |dir| dir.join("Cargo.toml").is_file())
}

// A release build (cfg rondell_ship) never reads RONDELL_DEV: set for one process, it would move the data paths (and
// answers.db into the install folder, which an update deletes). Nor does any folder called target make it a test build,
// only a repository's: an install under a Windows profile called "target" would never update
fn installed(exe: &Path, dev: bool, ship: bool, repository: impl Fn(&Path) -> bool) -> bool {
    let cargo = |d: &Path| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("target")) && (!ship || d.parent().is_some_and(&repository));
    (ship || !dev) && !exe.ancestors().skip(1).any(cargo)
}

// The user's own files: the settings file, the pills' icons, the answer pages with their history
#[derive(Debug, PartialEq)]
pub struct UserFiles {
    pub settings: PathBuf,
    pub icons: PathBuf,
    pub answers: PathBuf,
}

// The installed build keeps them in %APPDATA%\Rondell (`roaming`; the light build in its own, brand.rs); a test build, and a
// PC without that folder, in the root, so a test build never reads or writes the user's
pub fn user_files(install: bool, root: &Path, roaming: Option<&Path>) -> UserFiles {
    match roaming.filter(|_| install) {
        Some(r) => {
            let d = r.join(brand::NAME);
            UserFiles { settings: d.join(brand::SETTINGS_FILE), icons: d.join("Icons"), answers: d.join("Answers") }
        }
        None => {
            let d = root.join(brand::DEV_DIR);
            UserFiles { settings: d.join(brand::SETTINGS_FILE), icons: d.join("Icons"), answers: d.join("QuickSearch").join("Answers") }
        }
    }
}

fn user() -> &'static UserFiles {
    static USER: OnceLock<UserFiles> = OnceLock::new();
    USER.get_or_init(|| {
        let install = is_install();
        let files = user_files(install, root(), install.then(|| known_folder(&FOLDERID_RoamingAppData)).flatten().as_deref());
        // The settings file is written straight into its folder
        if let Some(d) = files.settings.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        files
    })
}

pub fn settings_file() -> PathBuf {
    user().settings.clone()
}

// The pills' own PNG icons
pub fn icons_dir() -> PathBuf {
    user().icons.clone()
}

// The answer pages, answers.db, worker.log
pub fn answers_dir() -> PathBuf {
    user().answers.clone()
}

// %LOCALAPPDATA%\Rondell: the log, WebView2's data, the built-in models with their runtime, file search's index, the
// notes with their images, the values steps keep, and small caches
pub fn local_dir() -> &'static Path {
    static LOCAL: OnceLock<PathBuf> = OnceLock::new();
    LOCAL.get_or_init(|| {
        // A test run gets a folder of its own: its log lines and files never land in the installed Rondell's
        let dir = if cfg!(test) { std::env::temp_dir().join(format!("rondell-test-local-{}", std::process::id())) } else { local_appdata().join(brand::NAME) };
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
}

// llama.cpp's llama-server, one folder per release tag (runtime\<tag>\)
pub fn runtime_dir() -> PathBuf {
    local_dir().join("runtime")
}

// The built-in models' files unless Settings names another folder (builtin.modelsDir)
pub fn default_models_dir() -> PathBuf {
    local_dir().join("models")
}

// File search's index (core/files), a cache Settings' Delete index removes
pub fn index_file() -> PathBuf {
    local_dir().join("index").join("files.db")
}

// How often each app or settings page was opened from the Find files bar (core/launcher): ids and counts
pub fn launcher_file() -> PathBuf {
    local_dir().join("launcher.json")
}

// The values Set a value steps keep between runs (core/engine/kept.rs): never in the settings file, so an export or a
// shared pill never carries them
pub fn kept_file() -> PathBuf {
    local_dir().join("kept.json")
}

// The Antigravity CLI's (core/antigravity.rs): the folder it runs in, and one for each program's chats, emptied when that
// ends: copies of what it was sent, nothing the user made. Test builds have their own
pub fn antigravity_dir() -> PathBuf {
    local_dir().join(if is_install() { "antigravity" } else { "antigravity.dev" })
}

// The notes (notes.rs). Test builds and live runs keep their own, so they never touch the user's notes.
pub fn notes_file() -> PathBuf {
    local_dir().join(if is_install() { "notes.json" } else { "notes.dev.json" })
}

// Where the panels were last left (frame.rs `keep`), a cache of positions; test builds keep their own too
pub fn panels_file() -> PathBuf {
    local_dir().join(if is_install() { "panels.json" } else { "panels.dev.json" })
}

// The notes' saved copies of pasted images (notes_files.rs), each named by its sha256; test builds keep their own too
pub fn notes_files_dir() -> PathBuf {
    local_dir().join(if is_install() { "notes-files" } else { "notes-files.dev" })
}

// Clipboard history's pinned copies (core/clipboard, DPAPI-sealed) in %APPDATA%\Rondell; test builds keep their own (T40),
// a test run its own folder
pub fn clipboard_file() -> PathBuf {
    if cfg!(test) {
        return clipboard_in(local_dir(), false);
    }
    clipboard_in(&known_folder(&FOLDERID_RoamingAppData).unwrap_or_else(local_appdata), is_install())
}

fn clipboard_in(dir: &Path, install: bool) -> PathBuf {
    dir.join(brand::NAME).join(if install { brand::CLIPBOARD_FILE } else { brand::CLIPBOARD_DEV_FILE })
}

// The running marker (crash.rs: a crash leaves it); test builds keep their own
pub fn crash_marker() -> PathBuf {
    local_dir().join(if is_install() { "running" } else { "running.dev" })
}

// The user's home folder: file search's root when Settings names none
pub fn home_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_Profile)
}

pub fn webview_data() -> PathBuf {
    local_dir().join("WebView2")
}

pub fn log_file() -> PathBuf {
    local_dir().join(brand::LOG_FILE)
}

// The user's Startup folder (Start with Windows)
pub fn startup_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_Startup)
}

// %LOCALAPPDATA% itself, never created here
pub fn local_appdata() -> PathBuf {
    known_folder(&FOLDERID_LocalAppData).or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from)).unwrap_or_else(std::env::temp_dir)
}

pub fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = p.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(p.0 as _));
        path.filter(|p| !p.as_os_str().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `exe` as an install, with a repository in D:\src only
    fn install(exe: &str, dev: bool, ship: bool) -> bool {
        installed(Path::new(exe), dev, ship, |d| d == Path::new(r"D:\src"))
    }

    // RONDELL_DEV makes a test build of any build but a release one
    #[test]
    fn a_release_build_ignores_rondell_dev() {
        let app = r"C:\Users\Ю\AppData\Local\RondellApp\current\rondell.exe";
        assert!(install(app, false, false) && install(app, false, true));
        assert!(!install(app, true, false), "RONDELL_DEV, a dev build");
        assert!(install(app, true, true), "RONDELL_DEV, a release build");
    }

    // A release build is a test build only in a repository's target folder, never by a Windows profile or folder that
    // happens to be called "target"; other builds take any target folder as cargo's
    #[test]
    fn a_release_build_tests_only_in_a_repository() {
        for app in [r"C:\Users\target\AppData\Local\RondellApp\current\rondell.exe", r"D:\target\RondellApp\current\rondell.exe", r"D:\src\rondell.exe"] {
            assert!(install(app, false, true) && install(app, true, true), "{app}");
        }
        for test in [r"D:\src\target\release\rondell.exe", r"D:\src\Target\fast\rondell.exe", r"D:\src\target\debug\build\x\out\rondell.exe"] {
            assert!(!install(test, false, true) && !install(test, false, false), "{test}");
        }
        assert!(!install(r"D:\x\target\fast\rondell.exe", false, false), "a dev build in any target folder");
    }

    #[cfg(not(feature = "light"))]
    #[test]
    fn only_the_install_keeps_user_files_in_appdata() {
        let (app, roaming) = (Path::new(r"D:\Apps\Rondell"), Path::new(r"C:\Users\Ю\AppData\Roaming"));
        let here = UserFiles {
            settings: PathBuf::from(r"D:\Apps\Rondell\Rondell.settings.json"),
            icons: PathBuf::from(r"D:\Apps\Rondell\Icons"),
            answers: PathBuf::from(r"D:\Apps\Rondell\QuickSearch\Answers"),
        };
        assert_eq!(
            user_files(true, app, Some(roaming)),
            UserFiles {
                settings: PathBuf::from(r"C:\Users\Ю\AppData\Roaming\Rondell\Rondell.settings.json"),
                icons: PathBuf::from(r"C:\Users\Ю\AppData\Roaming\Rondell\Icons"),
                answers: PathBuf::from(r"C:\Users\Ю\AppData\Roaming\Rondell\Answers"),
            }
        );
        // A test build, or no Roaming folder: the root
        assert_eq!(user_files(false, app, Some(roaming)), here);
        assert_eq!(user_files(true, app, None), here);
        // and this test run itself
        assert_eq!(
            (settings_file(), icons_dir(), answers_dir()),
            (root().join(brand::SETTINGS_FILE), root().join("Icons"), root().join("QuickSearch").join("Answers"))
        );
    }

    // T40: a test build's pinned clipboard copies are its own file, never the installed copy's
    #[cfg(not(feature = "light"))]
    #[test]
    fn test_builds_keep_their_own_clipboard_file() {
        let roaming = Path::new(r"C:\Users\Ю\AppData\Roaming");
        assert_eq!(clipboard_in(roaming, true), PathBuf::from(r"C:\Users\Ю\AppData\Roaming\Rondell\Rondell.clipboard.dat"));
        assert_eq!(clipboard_in(roaming, false), PathBuf::from(r"C:\Users\Ю\AppData\Roaming\Rondell\Rondell.clipboard.dev.dat"));
        assert!(clipboard_file().starts_with(local_dir()), "a test run: its own folder");
    }
}
