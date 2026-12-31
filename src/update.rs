// Auto-update (docs/architecture.md, Updates): an installed Velopack copy checks services.json's updateFeedUrl shortly
// after start and then once a day on a worker, and right after a crash in a helper process. The feed and a package are
// plain GETs through http.rs (no query string, no header of ours: the check names no one); velopack's HttpSource would add
// the version and a per-install id. A newer full package is downloaded into %LOCALAPPDATA%\Rondell\update, checked against
// the feed's size and SHA-256, and must pass walk (this release's manifest and rondell.exe, no other program) before
// velopack takes it into its packages folder. The next start checks its SHA-256 and walks it again, and only then applies
// it (velopack's own apply on startup is off). Nothing is signed: an update is as good as the feed's address. A build
// without a feed never updates itself, nor does the light build (UPDATES): RustyFiles updates it.
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use semver::Version;
use velopack::{
    locator::{auto_locate_app_manifest, LocationContext, VelopackLocator, VelopackLocatorConfig},
    sources::{FileSource, NoneSource},
    UpdateCheck, UpdateManager, VelopackApp, VelopackAsset, VelopackAssetFeed,
};
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Foundation::HWND,
        System::Registry::{RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ},
        UI::WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE},
    },
};

use crate::{
    brand,
    core::{
        builtin::{sha256_file, zip, Sha256},
        spawn_job, CancelToken,
    },
    http, paths, services,
};

// The light build has no installer: nothing here checks, applies or runs a Velopack hook in it
const UPDATES: bool = cfg!(not(feature = "light"));
const FEED: &str = "releases.win.json";
const EXE: &str = "lib/app/rondell.exe";
// The programs vpk adds: the one in the install folder that starts rondell.exe, and Update.exe
const VPK_EXES: [&str; 2] = ["lib/app/Rondell_ExecutionStub.exe", "lib/app/Squirrel.exe"];
const MAIN_EXE: &str = "rondell.exe";
// lib/app/sq.version: velopack's manifest of the installed copy, so it must be the checked nuspec
const INSTALLED: &str = "lib/app/sq.version";
const NUSPEC_MAX: u64 = 64 << 10;
const DAY: u64 = 86_400;
// How long a refused package isn't fetched again: a full disk or a virus scanner can make a good one fail
const REFUSED_FOR: u64 = 7 * DAY;
// How long Update.exe may take to replace the app folder, in seconds
const APPLYING_FOR: u64 = 120;
const FEED_MAX: usize = 1 << 20;
const PACKAGE_MAX: u64 = 512 << 20;
const UNPACKED_MAX: u64 = 1 << 30;
const HOPS: usize = 5;

// A package's check: check_package, or a test's
type Check = fn(&Path, &Path, &str, &str) -> Result<(), String>;

static CHECKING: AtomicBool = AtomicBool::new(false);

// First in main: velopack's install, update and uninstall hooks run here and exit; a downloaded package is never applied
// here, apply_pending checks it first. True: Update.exe started this one, after an update or one it couldn't apply
pub fn startup() -> bool {
    if !UPDATES {
        return false;
    }
    let mut restarted = false;
    VelopackApp::build().set_auto_apply_on_startup(false).on_before_uninstall_fast_callback(|_| uninstalling()).on_restarted(|_| restarted = true).run();
    restarted
}

// The uninstall question's helper mode (main.rs)
pub const UNINSTALL_ASK: &str = "--uninstall-ask";

// Before Update.exe deletes the app folder: the Startup shortcuts that start this copy go, then the question about the
// downloaded models (uninstall_ask) is answered before the uninstall goes on, so it never sits on Velopack's "Uninstall
// complete". Update.exe (velopack 1.2.161, run_hook) waits 60 s for this hook, then kills it and carries on; the question
// gives up as No after ASK_WAIT, leaving the rest for the deletion. A test build does nothing here.
fn uninstalling() {
    if !paths::is_install() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    if let Some(app) = exe.parent() {
        forget(app);
    }
    // where an older build's question ran from, a copy of the exe left behind
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join("rondell-uninstall"));
    // copies of chats a crash may have left; nothing the user made
    let _ = std::fs::remove_dir_all(paths::antigravity_dir());
    uninstall_ask();
}

// What starts the copy in the folder `app` goes: its Startup shortcut and the rondell:// link. One that starts another copy
// stays: the installer's Rondell and RustyFiles' add-on may both be there
pub fn forget(app: &Path) {
    if let Some(dir) = paths::startup_dir() {
        crate::core::tray::remove_link(&dir, app);
    }
    let command = read_sz(&HSTRING::from(format!(r"{LINK_KEY}\shell\open\command")));
    if command.is_some_and(|c| starts_in(&c, app)) {
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(LINK_KEY)) };
    }
}

// A link's command (register_link's `"<exe>" --link "%1"`) starts a program in the folder `app`
fn starts_in(command: &str, app: &Path) -> bool {
    command.strip_prefix('"').and_then(|c| c.split_once('"')).is_some_and(|(exe, _)| crate::core::tray::inside(Path::new(exe), app))
}

// The installer's rondell.exe, if it's there
pub fn installed_exe() -> PathBuf {
    paths::local_appdata().join(brand::INSTALL_DIR).join("current").join(brand::EXE)
}

// Once RustyFiles' add-on, the only Rondell here, is being removed (rustyfiles::uninstall): what an uninstall deletes, with
// its question only when there is something to delete
pub fn delete_leftovers() {
    let _ = std::fs::remove_dir_all(paths::antigravity_dir());
    if uninstall_deletes(paths::local_dir()).iter().any(|p| p.exists()) {
        uninstall_ask();
    }
}

// The rondell:// link's key: `rondell://ring/<name>` starts `"<exe>" --link "<url>"` (main.rs, pure::launch_args)
const LINK_KEY: &str = brand::LINK_KEY;

// At start (Core::started), on a worker: an installed build registers the link for this Windows user when its command
// isn't this exe's yet, over a fresh key (another app's DelegateExecute or verbs must not win); a test build never does
// (N6, N109). Uninstall deletes the key (uninstalling).
pub fn register_link() {
    spawn_job("link", || {
        if !paths::is_install() {
            return;
        }
        let exe = crate::rustyfiles::steady_exe();
        let exe = exe.to_string_lossy();
        let command = crate::pure::launch_line(&exe, "--link", "%1");
        let key = |sub: &str| HSTRING::from(if sub.is_empty() { LINK_KEY.to_string() } else { format!(r"{LINK_KEY}\{sub}") });
        if read_sz(&key(r"shell\open\command")).as_deref() == Some(command.as_str()) {
            return;
        }
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &key("")) };
        let icon = format!("\"{exe}\",0");
        let values = [
            ("", None, brand::LINK_TYPE),
            ("", Some("URL Protocol"), ""),
            ("DefaultIcon", None, icon.as_str()),
            (r"shell\open\command", None, command.as_str()),
        ];
        let ok = values.iter().all(|(sub, name, data)| set_sz(&key(sub), *name, data));
        crate::log(&format!("link: {} {}", brand::LINK_SCHEME, if ok { "registered" } else { "couldn't be registered" }));
    });
}

// A key's value as text (None: the default value), HKCU
fn read_sz(key: &HSTRING) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, PCWSTR::null(), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as _), Some(&mut size)) };
    r.is_ok().then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).min(buf.len())]).trim_end_matches('\0').to_string())
}

fn set_sz(key: &HSTRING, name: Option<&str>, data: &str) -> bool {
    let name = name.map(HSTRING::from);
    let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    let text: Vec<u16> = data.encode_utf16().chain(Some(0)).collect();
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_SZ.0, Some(text.as_ptr() as _), (text.len() * 2) as u32) }.is_ok()
}

// How long uninstall's question waits for an answer: well inside Update.exe's 60 s for the hook
const ASK_WAIT: Duration = Duration::from_secs(30);
// MessageBoxTimeoutW's answer when the time ran out
#[cfg(test)]
const MB_TIMEDOUT: MESSAGEBOX_RESULT = MESSAGEBOX_RESULT(32000);

// MessageBoxW with a time limit: user32 exports it (since Windows XP), no SDK header or import library declares it
#[link(name = "user32", kind = "raw-dylib")]
extern "system" {
    fn MessageBoxTimeoutW(hwnd: HWND, text: PCWSTR, caption: PCWSTR, flags: MESSAGEBOX_STYLE, lang: u16, ms: u32) -> MESSAGEBOX_RESULT;
}

// Only Yes deletes: No, or no answer within ASK_WAIT, keeps everything
fn deletes(answer: MESSAGEBOX_RESULT) -> bool {
    answer == IDYES
}

// Uninstall's question (from uninstalling; `rondell.exe --uninstall-ask` shows it alone): Yes deletes only what
// uninstall_deletes lists; the settings and answers (%APPDATA%\Rondell) and the notes (%LOCALAPPDATA%\Rondell) always
// stay. A test build asks the same but only logs what Yes would delete.
pub fn uninstall_ask() {
    let what = if brand::LIGHT { "models" } else { "models and file search index" };
    let text = HSTRING::from(format!("Also delete {}'s downloaded {what}?", brand::NAME));
    let title = HSTRING::from(brand::NAME);
    let flags = MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_SETFOREGROUND | MB_TOPMOST;
    if deletes(unsafe { MessageBoxTimeoutW(HWND::default(), PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), flags, 0, ASK_WAIT.as_millis() as u32) }) {
        let list = uninstall_deletes(paths::local_dir());
        if !paths::is_install() {
            let names: Vec<String> = list.iter().map(|p| p.display().to_string()).collect();
            crate::log(&format!("uninstall: a test build deletes nothing; Yes would delete {}", names.join(", ")));
            return;
        }
        for p in list {
            let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        }
        crate::log("uninstall: models and file search index deleted");
    }
}

// What uninstall's Yes deletes, all in %LOCALAPPDATA%\Rondell (`local`): the default models folder (never a
// builtin.modelsDir of the user's), the runtimes, file search's index, the models' checks and the downloads cancelled
fn uninstall_deletes(local: &Path) -> [PathBuf; 5] {
    ["models", "runtime", "index", "models.verified.json", "models.stopped"].map(|f| local.join(f))
}

// What the last check left in …\Rondell\update.json: `checked`, when it was (Unix seconds); `refused`, the SHA-256 of a
// package that failed its checks, and `refusedAt`, when: not fetched again for REFUSED_FOR; `ready`, that of the package
// velopack holds for the next start; `applying`, when Update.exe was given it. Null or an object, whatever the file holds
fn state(local: &Path) -> serde_json::Value {
    std::fs::read(state_file(local)).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(serde_json::Value::is_object).unwrap_or_default()
}

fn keep_state(local: &Path, state: &serde_json::Value) {
    let _ = std::fs::write(state_file(local), state.to_string());
}

fn state_file(local: &Path) -> PathBuf {
    local.join("update.json")
}

// Held while a package is staged or applied, so the app and the helper (UPDATE_CHECK) never do it at once; None: the
// other one has it. A file nobody else can open: it's free again however its process ends
fn alone(local: &Path) -> Option<File> {
    File::options().write(true).create(true).truncate(false).share_mode(0).open(local.join("update.lock")).ok()
}

// At startup, before the windows: a package velopack holds (one its nuspec says is newer than this install) is applied
// (Rondell exits and Update.exe starts the new one) only if it's still the one the last check took (`ready`) and passes
// walk again, so one damaged or swapped in velopack's packages folder since is refused; else it's deleted. A test build
// or a copy Velopack didn't install has nothing to apply (N6).
pub fn apply_pending(restarted: bool) {
    if UPDATES && paths::is_install() {
        apply(paths::local_dir(), None, restarted, check_package);
    }
}

// `local` holds update.json and the staging folder; `config` is a test's install, None: this one. An update that Update.exe
// couldn't finish must not keep Rondell from opening:
// - It started this version again (`restarted`), since a program holds the app folder: applied again at once it would go
//   round without end, so the package waits for the next ordinary start.
// - It never came back (`applying` is still there; a virus scanner may stop it): Rondell would close at every start, so
//   the package is refused. Within APPLYING_FOR Update.exe may still be at work, so this start just opens.
fn apply(local: &Path, config: Option<VelopackLocatorConfig>, restarted: bool, check: Check) {
    let Ok(um) = UpdateManager::new(NoneSource {}, None, config.clone()) else { return };
    let one = alone(local);
    let Some(asset) = um.get_update_pending_restart() else { return };
    let Ok(loc) = locator(config.as_ref()) else { return };
    let (mut saved, now) = (state(local), now());
    let given = saved["applying"].as_u64();
    if one.is_none() || restarted || given.is_some_and(|t| now >= t && now - t < APPLYING_FOR) {
        if restarted {
            saved["applying"] = serde_json::Value::Null;
            keep_state(local, &saved);
        }
        crate::log(&format!("update: {} waits for the next start", asset.Version));
        return;
    }
    let pkg = loc.get_packages_dir().join(&asset.FileName);
    let why = if given.is_some() {
        saved["refused"] = saved["ready"].clone();
        saved["refusedAt"] = now.into();
        format!("refused {} (Update.exe didn't finish)", asset.Version)
    } else {
        match check_pending(&pkg, &staging(local), &um.get_app_id(), &asset.Version, saved["ready"].as_str(), check) {
            Ok(()) => {
                crate::log(&format!("update: applying {}", asset.Version));
                saved["applying"] = now.into();
                keep_state(local, &saved);
                match um.apply_updates_and_restart(&asset) {
                    Ok(()) => return,
                    // Update.exe may be damaged: velopack writes it anew when it takes the package again
                    Err(e) => format!("apply failed ({})", velopack_error(&e)),
                }
            }
            Err(why) => format!("refused {} ({why})", asset.Version),
        }
    };
    let _ = std::fs::remove_file(&pkg);
    saved["ready"] = serde_json::Value::Null;
    saved["applying"] = serde_json::Value::Null;
    keep_state(local, &saved);
    crate::log(&format!("update: {why}"));
}

// From a timer on the UI thread (shortly after start, then hourly): a check on a worker once a day has passed since the
// last one. One at a time; everything else (the feed address, the install, the time) is read on the worker (N1)
pub fn check_later() {
    if CHECKING.swap(true, Relaxed) {
        return;
    }
    let done = Checking;
    spawn_job("update", move || {
        let _done = done;
        check_if_due(false);
    });
}

struct Checking;

impl Drop for Checking {
    fn drop(&mut self) {
        CHECKING.store(false, Relaxed);
    }
}

// The check's helper mode (main.rs)
pub const UPDATE_CHECK: &str = "--update-check";

// From crash::start, when the last run ended badly: this one may not live until its own first check, so a process of its
// own looks at once and can bring the release that repairs it
pub fn check_apart() {
    if !UPDATES || !paths::is_install() {
        return;
    }
    let null = Stdio::null;
    let helper = std::env::current_exe().and_then(|exe| Command::new(exe).arg(UPDATE_CHECK).stdin(null()).stdout(null()).stderr(null()).spawn());
    if let Err(e) = helper {
        crate::log(&format!("update: the check didn't start ({})", e.kind()));
    }
}

// `at_once`: the helper's, whenever the last check was
pub fn check_if_due(at_once: bool) {
    let Some(feed) = services::get("updateFeedUrl").filter(|f| f.starts_with("https://")) else { return };
    if !UPDATES || !paths::is_install() {
        return;
    }
    check_feed(&feed, paths::local_dir(), None, now(), at_once, check_package);
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// `local`, `config` and `check` as apply's
fn check_feed(feed: &str, local: &Path, config: Option<VelopackLocatorConfig>, now: u64, at_once: bool, check: Check) {
    let Some(_one) = alone(local) else { return };
    let saved = state(local);
    if !at_once && !due(now, saved["checked"].as_u64()) {
        return;
    }
    // Not installed by Velopack (a copy run from its folder): never checks
    let Ok(um) = UpdateManager::new(NoneSource {}, None, config.clone()) else { return };
    let Ok(loc) = locator(config.as_ref()) else { return };
    let refused = saved["refused"].as_str().filter(|_| still_refused(now, saved["refusedAt"].as_u64()));
    let found = match look(feed, &um.get_app_id(), &um.get_current_version(), refused) {
        Ok(found) => found,
        // Not written as checked: the hourly timer tries again
        Err(e) => {
            crate::log(&format!("update: {e}"));
            return;
        }
    };
    let sha = found.as_ref().map(|a| a.SHA256.to_ascii_lowercase());
    let mut next = serde_json::json!({ "checked": now, "refused": refused, "refusedAt": refused.map(|_| &saved["refusedAt"]), "ready": null });
    if let Some(waiting) = um.get_update_pending_restart() {
        if sha.is_some() && sha.as_deref() == saved["ready"].as_str() {
            next["ready"] = sha.into();
            next["applying"] = saved["applying"].clone();
            keep_state(local, &next);
            return;
        }
        // Withdrawn, or a newer one takes its place
        let _ = std::fs::remove_file(loc.get_packages_dir().join(&waiting.FileName));
        crate::log(&format!("update: {} deleted, the feed no longer offers it", waiting.Version));
    }
    // Before the download: one that fails isn't repeated until the next day
    keep_state(local, &next);
    let Some(asset) = found else { return };
    let dir = staging(local);
    match fetch(feed, &um.get_app_id(), &asset, &dir, check) {
        Ok(_) => match hand_off(&asset, &dir, config) {
            Ok(()) => {
                crate::log(&format!("update: {} ready for the next start", asset.Version));
                next["ready"] = sha.into();
            }
            Err(e) => crate::log(&format!("update: {} not taken ({e})", asset.Version)),
        },
        Err(Miss::Refused(sha, e)) => {
            crate::log(&format!("update: {e}"));
            next["refused"] = sha.into();
            next["refusedAt"] = now.into();
        }
        Err(Miss::Retry(e)) => crate::log(&format!("update: {e}")),
    }
    let _ = std::fs::remove_dir_all(&dir);
    keep_state(local, &next);
}

// Why no update was taken
#[derive(Debug, PartialEq)]
enum Miss {
    // The network or a local file error: the next check tries again
    Retry(String),
    // The package itself: its SHA-256 as the feed gives it (empty until fetch fills it in) and why. update.json keeps
    // it, so that package isn't downloaded again for REFUSED_FOR
    Refused(String, String),
}

fn retry(why: impl Into<String>) -> Miss {
    Miss::Retry(why.into())
}

fn refuse(why: impl Into<String>) -> Miss {
    Miss::Refused(String::new(), why.into())
}

// Never checked, a day since, or the clock set back before the last check
fn due(now: u64, last: Option<u64>) -> bool {
    last.is_none_or(|l| now < l || now - l >= DAY)
}

// Not for good, nor when the clock was set back
fn still_refused(now: u64, at: Option<u64>) -> bool {
    at.is_some_and(|t| now >= t && now - t < REFUSED_FOR)
}

fn staging(local: &Path) -> PathBuf {
    local.join("update")
}

// The feed's newest full package of `id` past `current`; deltas, other packages and unreadable versions don't count
fn newest(feed: &VelopackAssetFeed, id: &str, current: &Version) -> Option<VelopackAsset> {
    feed.Assets
        .iter()
        .filter(|a| a.Type.eq_ignore_ascii_case("Full") && a.PackageId.eq_ignore_ascii_case(id))
        .filter_map(|a| Some((Version::parse(&a.Version).ok()?, a)))
        .filter(|(v, _)| v > current)
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, a)| a.clone())
}

// A package's name becomes a file name here and in velopack's folder, and a path on the feed's host
fn plain_name(name: &str) -> bool {
    name.len() <= 200
        && name.to_ascii_lowercase().ends_with("-full.nupkg")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
        && !name.starts_with('.')
}

// Where a redirect from `from` may lead: GitHub answers for a release's file with two of them, to the newest release's
// own address and from there to its file store. github.com itself may name any https address, since GitHub may move that
// store; any other host only github.com or the store as it is now. A test's server is on this PC
fn leads(from: &url::Url, to: &url::Url) -> bool {
    let host = to.host_str().unwrap_or("");
    let github = from.host_str() == Some("github.com") || host == "github.com" || host.ends_with(".githubusercontent.com");
    to.scheme() == "https" && github || cfg!(test) && host == "127.0.0.1"
}

// A GET that follows redirects itself, which http.rs never does (T1): at most HOPS, each only where `leads` allows, and
// no header of ours goes along. A 2xx body goes to `sink`, if there is one
fn get(req: &http::Request, mut sink: Option<&mut dyn FnMut(&[u8])>) -> Result<http::Response, String> {
    let mut url = req.url.to_string();
    for _ in 0..=HOPS {
        let req = http::Request { url: &url, ..*req };
        let res = match sink.as_mut() {
            Some(s) => http::send(&req, Some(&mut **s)),
            None => http::send(&req, None),
        }
        .map_err(|e| e.to_string())?;
        if !matches!(res.status, 301 | 302 | 303 | 307 | 308) {
            return Ok(res);
        }
        let from = url::Url::parse(&url).map_err(|e| e.to_string())?;
        let to = res.header("location").and_then(|l| from.join(l).ok()).ok_or("a redirect without an address")?;
        if !leads(&from, &to) {
            return Err(format!("redirected to {}", to.host_str().unwrap_or("nowhere")));
        }
        url = to.into();
    }
    Err("too many redirects".into())
}

// Fetches `<feed>/releases.win.json`: the newest full package of `id` past `current` it lists. Ok(None): nothing newer,
// or the newest is the package `refused` names (its SHA-256). Err: why, without a path (N3)
fn look(feed: &str, id: &str, current: &Version, refused: Option<&str>) -> Result<Option<VelopackAsset>, String> {
    let url = format!("{}/{FEED}", feed.trim_end_matches('/'));
    let req = http::Request { max_body: FEED_MAX, deadline: Some(Instant::now() + Duration::from_secs(60)), ..http::Request::new("GET", &url) };
    let res = get(&req, None).map_err(|e| format!("check failed ({e})"))?;
    if res.status != 200 {
        return Err(format!("check failed (HTTP {})", res.status));
    }
    // (a captive portal's page, say)
    let list: VelopackAssetFeed = serde_json::from_slice(&res.body).map_err(|_| "the feed couldn't be read")?;
    Ok(newest(&list, id, current).filter(|a| !refused.is_some_and(|r| a.SHA256.eq_ignore_ascii_case(r))))
}

// Downloads `asset`, which look found, into `dir` against the feed's size and SHA-256 and runs `check` on it (package,
// `dir`, `id`, the feed's version). Err: why, without a path (N3); nothing is left in `dir` then
fn fetch(feed: &str, id: &str, asset: &VelopackAsset, dir: &Path, check: Check) -> Result<PathBuf, Miss> {
    let sha = asset.SHA256.to_ascii_lowercase();
    let named = |m: Miss| match m {
        Miss::Refused(_, why) => Miss::Refused(sha.clone(), format!("refused {} ({why})", asset.Version)),
        Miss::Retry(why) => Miss::Retry(format!("{} not taken ({why})", asset.Version)),
    };
    if !plain_name(&asset.FileName) || asset.Size == 0 || asset.Size > PACKAGE_MAX || sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(named(refuse("the feed's entry")));
    }
    std::fs::create_dir_all(dir).map_err(|e| retry(format!("no update folder ({})", e.kind())))?;
    let pkg = dir.join(&asset.FileName);
    let part = dir.join(format!("{}.part", asset.FileName));
    let fetched = download(&format!("{}/{}", feed.trim_end_matches('/'), asset.FileName), &part, asset.Size).and_then(|sum| {
        if sum == sha {
            Ok(())
        } else {
            Err(refuse("checksum"))
        }
    });
    if let Err(e) = fetched {
        let _ = std::fs::remove_file(&part);
        return Err(named(e));
    }
    let checked = std::fs::rename(&part, &pkg)
        .map_err(|e| retry(format!("couldn't keep the package ({})", e.kind())))
        .and_then(|_| check(&pkg, dir, id, &asset.Version).map_err(refuse));
    if let Err(e) = checked {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&pkg);
        return Err(named(e));
    }
    Ok(pkg)
}

// The body into `to`, never past `size` bytes; its SHA-256. Only a body larger than the feed says refuses the package;
// a short or failed one is the network's
fn download(url: &str, to: &Path, size: u64) -> Result<String, Miss> {
    let mut file = File::create(to).map_err(|e| retry(format!("couldn't write the package ({})", e.kind())))?;
    let mut sha = Sha256::new().map_err(retry)?;
    let (stop, mut got, mut failed) = (CancelToken::new(), 0u64, None);
    let req = http::Request { cancel: Some(&stop), deadline: Some(Instant::now() + Duration::from_secs(3600)), ..http::Request::new("GET", url) };
    let mut sink = |b: &[u8]| {
        got += b.len() as u64;
        let wrote = if got > size {
            Err(refuse("larger than the feed says"))
        } else {
            file.write_all(b).map_err(|e| retry(format!("couldn't write the package ({})", e.kind())))
        };
        match wrote {
            Ok(()) => sha.update(b),
            Err(e) => {
                failed.get_or_insert(e);
                stop.cancel();
            }
        }
    };
    let res = get(&req, Some(&mut sink));
    if let Some(e) = failed {
        return Err(e);
    }
    let res = res.map_err(|e| retry(format!("download failed ({e})")))?;
    if res.status != 200 {
        return Err(retry(format!("download failed (HTTP {})", res.status)));
    }
    if got != size {
        return Err(retry("the package isn't the feed's size"));
    }
    file.sync_all().map_err(|e| retry(format!("couldn't write the package ({})", e.kind())))?;
    Ok(sha.hex())
}

// A downloaded package, once its size and SHA-256 are the feed's
fn check_package(pkg: &Path, dir: &Path, id: &str, version: &str) -> Result<(), String> {
    walk(pkg, dir, id, version, &exe_version)
}

// The pending package at startup: still the bytes that were taken (`ready`), then the same `check` (check_package)
fn check_pending(pkg: &Path, dir: &Path, id: &str, version: &str, ready: Option<&str>, check: Check) -> Result<(), String> {
    let sum = sha256_file(pkg, &CancelToken::new(), &mut |_| {}).map_err(|_| "package unreadable")?;
    if ready != Some(sum.as_str()) {
        return Err("not the package that was downloaded".into());
    }
    check(pkg, dir, id, version)
}

// The release a program says it is (VERSIONINFO's ProductVersion: Cargo.toml's, rondell.rc)
fn exe_version(file: &Path) -> Option<String> {
    crate::core::media::version_value(&file.to_string_lossy(), "ProductVersion")
}

// What an entry may be: anything else refuses the package
enum Kind {
    Program,  // EXE and VPK_EXES, no other
    Manifest, // the top-level nuspec, the only entry ending ".nuspec" (velopack reads the first, anywhere)
    Data,     // vpk's metadata and sq.version: never a program
}

// Every entry of `pkg` (N104), as velopack's zip crate lists it too (zip::package_entries): the programs are rondell.exe
// and the two vpk adds, and rondell.exe's own version (`version_of`, on a copy taken out into `dir`) is `version`, so an
// older exe can't come as a newer release; the nuspec is `id`'s, `version` and starts rondell.exe (manifest_ok), and
// sq.version is that nuspec byte for byte; everything else is data that isn't a program. A name that isn't plain, one
// twice (any case), another entry ending ".nuspec" or more than UNPACKED_MAX unpacked refuses the package too.
fn walk(pkg: &Path, dir: &Path, id: &str, version: &str, version_of: &dyn Fn(&Path) -> Option<String>) -> Result<(), String> {
    let mut f = File::open(pkg).map_err(|e| format!("package unreadable ({})", e.kind()))?;
    let entries = zip::package_entries(&mut f).map_err(|_| "package unreadable")?;
    let _ = std::fs::create_dir_all(dir);
    let (mut names, mut total, mut manifests, mut main) = (HashSet::new(), 0u64, 0, false);
    let (mut nuspec, mut installed) = (None, None);
    for e in &entries {
        let n = e.name.as_str();
        let kind = kind_of(n).ok_or_else(|| format!("{n:?} isn't allowed"))?;
        if !names.insert(n.to_lowercase()) {
            return Err(format!("{n:?} twice"));
        }
        total = total.saturating_add(e.size);
        if total > UNPACKED_MAX {
            return Err("too large unpacked".into());
        }
        match kind {
            Kind::Program if n == EXE => {
                let file = dir.join("check.exe");
                let r = take_out(&f, e, &file).and_then(|_| same_version(version_of(&file), version));
                let _ = std::fs::remove_file(&file);
                r.map_err(|why| format!("{n}: {why}"))?;
                main = true;
            }
            Kind::Program => read_entry(&f, e, |_| Ok(()))?,
            Kind::Manifest | Kind::Data => {
                let is_manifest = matches!(kind, Kind::Manifest);
                manifests += is_manifest as u32;
                // the nuspec and sq.version are kept whole for manifest_ok; anything else only its first two bytes
                let whole = is_manifest || n == INSTALLED;
                if whole && e.size > NUSPEC_MAX {
                    return Err(format!("{n}: too large"));
                }
                let mut head: Vec<u8> = Vec::new();
                read_entry(&f, e, |b| {
                    head.extend(b.iter().take(if whole { b.len() } else { 2 - head.len().min(2) }));
                    Ok(())
                })?;
                if head.starts_with(b"MZ") {
                    return Err(format!("{n}: a program"));
                }
                if is_manifest {
                    nuspec = Some(head);
                } else if whole {
                    installed = Some(head);
                }
            }
        }
    }
    if manifests != 1 {
        return Err("not one nuspec".into());
    }
    if !main {
        return Err("no rondell.exe in the package".into());
    }
    let nuspec = nuspec.unwrap_or_default();
    manifest_ok(&nuspec, id, version)?;
    if installed.as_ref() != Some(&nuspec) {
        return Err("sq.version isn't the nuspec".into());
    }
    Ok(())
}

// Where an entry fits, by its name; None: not allowed. Exact names, in vpk's own case
fn kind_of(n: &str) -> Option<Kind> {
    if !plain_entry(n) {
        return None;
    }
    let lower = n.to_ascii_lowercase();
    // velopack installs from the first entry ending ".nuspec" (its case) wherever it is: only the top-level one may
    if lower.ends_with(".nuspec") {
        return (!n.contains('/') && n.ends_with(".nuspec")).then_some(Kind::Manifest);
    }
    if n == EXE || VPK_EXES.contains(&n) {
        return Some(Kind::Program);
    }
    match n.split_once('/') {
        _ if n == INSTALLED => Some(Kind::Data),
        None if n == "[Content_Types].xml" || n == "setup.ico" => Some(Kind::Data),
        Some(("_rels", f)) if !f.contains('/') && lower.ends_with(".rels") => Some(Kind::Data),
        _ => None,
    }
}

// A relative name of plain parts: no backslash, drive or stream, no leading '/', no empty, "." or ".." part, none
// ending in a dot or space (Windows drops them, so two names could be one file), no control character. ASCII only (the
// zip crate reads a name without the UTF-8 flag as CP437), and none ending "__symlink": velopack makes a link of any
// name its `.__symlink$` matches, the dot any character
fn plain_entry(n: &str) -> bool {
    n.len() <= 260
        && n.is_ascii()
        && !n.to_ascii_lowercase().ends_with("__symlink")
        && !n.contains(['\\', ':'])
        && !n.chars().any(char::is_control)
        && n.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !p.ends_with(['.', ' ']))
}

// The nuspec, read by velopack's own parser (the last of an element wins, at any depth): velopack joins its mainExe onto
// the install folder unchecked and starts it, so it must be `id`'s, this release's and exactly rondell.exe
fn manifest_ok(nuspec: &[u8], id: &str, version: &str) -> Result<(), String> {
    let text = std::str::from_utf8(nuspec).map_err(|_| "the nuspec is unreadable")?;
    let m = velopack::bundle::read_manifest_from_string(text).map_err(|_| "the nuspec is unreadable")?;
    if !m.id.eq_ignore_ascii_case(id) {
        return Err("the nuspec names another package".into());
    }
    if Version::parse(version).ok().as_ref() != Some(&m.version) {
        return Err(format!("the nuspec isn't {version}"));
    }
    if m.main_exe != MAIN_EXE {
        return Err(format!("the nuspec's mainExe isn't {MAIN_EXE}"));
    }
    Ok(())
}

// rondell.exe's own version is the release's
fn same_version(got: Option<String>, want: &str) -> Result<(), String> {
    match (got.as_deref().and_then(|g| Version::parse(g).ok()), Version::parse(want)) {
        (Some(g), Ok(w)) if g == w => Ok(()),
        _ => Err(format!("its version is {}, not {want}", got.as_deref().unwrap_or("unknown"))),
    }
}

fn take_out(f: &File, e: &zip::Entry, to: &Path) -> Result<(), String> {
    let mut out = File::create(to).map_err(|e| format!("couldn't take it out ({})", e.kind()))?;
    read_entry(f, e, |b| out.write_all(b).map_err(|e| format!("couldn't take it out ({})", e.kind())))
}

// An entry's bytes as they inflate, into `sink`; it must hold exactly the size the directory says
fn read_entry(f: &File, e: &zip::Entry, mut sink: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    let mut r = zip::stream(f.try_clone().map_err(|_| "package unreadable")?, e)?.take(e.size + 1);
    let (mut buf, mut got) = (vec![0u8; 1 << 16], 0u64);
    loop {
        let n = r.read(&mut buf).map_err(|_| "package unreadable")?;
        if n == 0 {
            break;
        }
        got += n as u64;
        sink(&buf[..n])?;
    }
    if got != e.size {
        return Err(format!("{:?} isn't the size it says", e.name));
    }
    Ok(())
}

// Gives velopack the checked package: a feed of just it in `dir` (FileSource), its check (which must offer that version)
// and its download, which copies it into velopack's packages folder and checks size and SHA-256 again. `config` is a
// test's install; None: this one
fn hand_off(asset: &VelopackAsset, dir: &Path, config: Option<VelopackLocatorConfig>) -> Result<(), String> {
    let loc = locator(config.as_ref())?;
    // velopack keeps a file that has this name already, even one a power cut left damaged
    let _ = std::fs::remove_file(loc.get_packages_dir().join(&asset.FileName));
    let channel = Some(loc.get_manifest_channel()).filter(|c| !c.is_empty()).unwrap_or_else(|| "win".into());
    let list = VelopackAssetFeed { Assets: vec![asset.clone()] };
    let json = serde_json::to_vec(&list).map_err(|_| "feed not written")?;
    std::fs::write(dir.join(format!("releases.{channel}.json")), json).map_err(|e| format!("feed not written ({})", e.kind()))?;
    let um = UpdateManager::new(FileSource::new(dir), None, config).map_err(|e| velopack_error(&e))?;
    match um.check_for_updates().map_err(|e| velopack_error(&e))? {
        UpdateCheck::UpdateAvailable(info) if info.TargetFullRelease.Version == asset.Version => {
            um.download_updates(&info, None).map_err(|e| velopack_error(&e))
        }
        _ => Err("velopack saw no update".into()),
    }
}

// Where velopack's folders are; `config` as hand_off's
fn locator(config: Option<&VelopackLocatorConfig>) -> Result<VelopackLocator, String> {
    match config {
        Some(c) => VelopackLocator::new(c),
        None => auto_locate_app_manifest(LocationContext::FromCurrentExe),
    }
    .map_err(|e| velopack_error(&e))
}

// What went wrong, without velopack's text: it names paths under the user's folder (N3)
fn velopack_error(e: &velopack::Error) -> String {
    use velopack::Error as E;
    match e {
        E::FileNotFound(_) => "file not found",
        E::Io(_) => "file error",
        E::ChecksumInvalid(..) => "checksum",
        E::SizeInvalid(..) => "size",
        E::Zip(_) | E::InvalidPackage(_) => "package unreadable",
        E::Network(_) => "network",
        E::Json(_) | E::Semver(_) => "feed unreadable",
        E::NotInstalled(_) => "not installed",
        E::NotSupported(_) | E::Other(_) => "velopack",
        E::Win32(_) => "Windows error",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use std::{
        io::Read,
        net::TcpListener,
        sync::{Arc, Mutex},
    };

    use super::*;

    const ID: &str = "Rondell";

    fn nuspec(version: &str) -> String {
        nuspec_with(ID, version, "rondell.exe")
    }

    // An uninstall leaves the rondell:// link of another copy alone
    #[test]
    fn a_links_command_names_its_copy() {
        let app = Path::new(r"C:\Users\Ю\AppData\Local\rustyfiles-addons\rondell");
        let line = |exe: &str| crate::pure::launch_line(exe, "--link", "%1");
        assert!(starts_in(&line(r"C:\Users\Ю\AppData\Local\rustyfiles-addons\rondell\current\rondell.exe"), app));
        assert!(!starts_in(&line(r"C:\Users\Ю\AppData\Local\RondellApp\current\rondell.exe"), app));
        for odd in ["", "\"", "rondell.exe --link", r#""" --link"#] {
            assert!(!starts_in(odd, app), "{odd}");
        }
    }

    // The nuspec vpk writes (RondellApp-1.0.0-full.nupkg's, byte for byte, line ends mixed as vpk leaves them)
    fn nuspec_with(id: &str, version: &str, main: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<package xmlns=\"http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd\">\n<metadata>\n\
             <id>{id}</id>\n<title>Rondell</title>\n<description>Rondell</description>\n<authors>Rondell</authors>\n<version>{version}</version>\n\
             <channel>win</channel>\n<mainExe>{main}</mainExe>\n<os>win</os>\n<rid>win-x64</rid>\n<runtimeDependencies>webview2,vcredist143-x64</runtimeDependencies>\r\n\
             <shortcutLocations>Desktop,StartMenuRoot</shortcutLocations>\r\n<shortcutAumid>velopack.{id}</shortcutAumid>\r\n\
             <machineArchitecture>x64</machineArchitecture>\n</metadata>\n</package>"
        )
    }

    // The smallest package: the nuspec, its sq.version and lib/app/rondell.exe (here a few bytes that name no version)
    fn nupkg(version: &str) -> Vec<u8> {
        let spec = nuspec(version);
        zipped(&[(&format!("{ID}.nuspec"), spec.as_bytes()), (EXE, b"MZ no version"), ("lib/app/sq.version", spec.as_bytes())])
    }

    fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
        use ::zip::{write::SimpleFileOptions, ZipWriter};
        let mut z = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in files {
            z.start_file(*name, SimpleFileOptions::default()).unwrap();
            z.write_all(body).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    // Every entry a real package holds (RondellApp-1.0.2-full.nupkg)
    fn as_vpk_makes_it() -> Vec<(String, Vec<u8>)> {
        [
            ("[Content_Types].xml", b"<?xml?>".to_vec()),
            ("_rels/.rels", b"<?xml?>".to_vec()),
            (&format!("{ID}.nuspec") as &str, nuspec("1.0.1").into_bytes()),
            ("setup.ico", b"\0\0\x01\0".to_vec()),
            ("lib/app/Rondell_ExecutionStub.exe", b"MZ stub".to_vec()),
            (EXE, b"MZ 1.0.1".to_vec()),
            ("lib/app/sq.version", nuspec("1.0.1").into_bytes()),
            ("lib/app/Squirrel.exe", b"MZ update".to_vec()),
        ]
        .into_iter()
        .map(|(n, b)| (n.to_string(), b))
        .collect()
    }

    // The walk, where rondell.exe's version is what follows "MZ " in it
    fn fake_walk(files: &[(String, Vec<u8>)], version: &str) -> Result<(), String> {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = temp(&format!("walk-{}", N.fetch_add(1, Relaxed)));
        let pkg = dir.join("p-full.nupkg");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&pkg, zipped(&files.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect::<Vec<_>>())).unwrap();
        let version_of = |f: &Path| String::from_utf8(std::fs::read(f).unwrap()).ok()?.strip_prefix("MZ ").map(str::to_string);
        let r = walk(&pkg, &dir, ID, version, &version_of);
        assert_eq!(files_in(&dir), ["p-full.nupkg"], "the program taken out is deleted");
        let _ = std::fs::remove_dir_all(&dir);
        r
    }

    fn sha256(b: &[u8]) -> String {
        let mut h = Sha256::new().unwrap();
        h.update(b);
        h.hex()
    }

    fn asset(id: &str, version: &str, kind: &str, file: &str, body: &[u8]) -> serde_json::Value {
        serde_json::json!({"PackageId": id, "Version": version, "Type": kind, "FileName": file, "SHA1": "", "SHA256": sha256(body), "Size": body.len()})
    }

    // A feed on 127.0.0.1: path → body ("-> <address>": a redirect there), anything else a 404; every request's head is kept
    fn serve(files: Vec<(String, Vec<u8>)>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}/feed", listener.local_addr().unwrap().port());
        let heads = Arc::new(Mutex::new(Vec::new()));
        let seen = heads.clone();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut head = Vec::new();
                let mut buf = [0u8; 4096];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                seen.lock().unwrap().push(head);
                let reply = match files.iter().find(|(p, _)| *p == path) {
                    Some((_, body)) if body.starts_with(b"-> ") => {
                        let to = std::str::from_utf8(&body[3..]).unwrap();
                        format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
                    }
                    Some((_, body)) => {
                        [format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes(), body.clone()].concat()
                    }
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = s.write_all(&reply);
            }
        });
        (base, heads)
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rondell-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn files_in(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
    }

    fn accept(_: &Path, _: &Path, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }

    // look and fetch, one after the other
    fn stage(feed: &str, id: &str, current: &Version, dir: &Path, refused: Option<&str>, check: Check) -> Result<Option<(VelopackAsset, PathBuf)>, Miss> {
        let Some(asset) = look(feed, id, current, refused).map_err(retry)? else { return Ok(None) };
        fetch(feed, id, &asset, dir, check).map(|pkg| Some((asset, pkg)))
    }

    // An install of 1.0.0 in `root`, whose Update.exe is no program Windows starts
    fn install(root: &Path) -> VelopackLocatorConfig {
        let current = root.join("current");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(root.join("Update.exe"), b"").unwrap();
        std::fs::write(current.join("sq.version"), nuspec("1.0.0")).unwrap();
        VelopackLocatorConfig {
            RootAppDir: root.into(),
            UpdateExePath: root.join("Update.exe"),
            PackagesDir: root.join("packages"),
            ManifestPath: current.join("sq.version"),
            CurrentBinaryDir: current,
            IsPortable: true,
        }
    }

    fn package(version: &str) -> String {
        format!("Rondell-{version}-full.nupkg")
    }

    // A feed of these versions; the package of one in `gone` isn't there
    fn feed_of(versions: &[&str], gone: &[&str]) -> (String, Arc<Mutex<Vec<String>>>) {
        let list: Vec<_> = versions.iter().map(|v| asset(ID, v, "Full", &package(v), &nupkg(v))).collect();
        let mut files = vec![("/feed/releases.win.json".to_string(), serde_json::json!({ "Assets": list }).to_string().into_bytes())];
        files.extend(versions.iter().filter(|v| !gone.contains(v)).map(|v| (format!("/feed/{}", package(v)), nupkg(v))));
        serve(files)
    }

    // An install that has checked `versions` once, at NOW
    const NOW: u64 = 1_000_000_000;

    fn checked(root: &Path, versions: &[&str]) -> VelopackLocatorConfig {
        let config = install(root);
        check_feed(&feed_of(versions, &[]).0, root, Some(config.clone()), NOW, false, accept);
        config
    }

    fn packages(root: &Path) -> Vec<String> {
        files_in(&root.join("packages")).into_iter().filter(|f| f.ends_with(".nupkg")).collect()
    }

    #[test]
    fn a_package_as_vpk_makes_it_passes() {
        assert_eq!(fake_walk(&as_vpk_makes_it(), "1.0.1"), Ok(()));
    }

    // Anything vpk doesn't put into a package refuses it
    #[test]
    fn every_entry_is_checked() {
        let with = |name: &str, body: &[u8]| {
            let mut files = as_vpk_makes_it();
            files.push((name.to_string(), body.to_vec()));
            files
        };
        let cases = [
            // velopack writes any *Squirrel.exe over Update.exe at download
            (with("lib/app/other/Squirrel.exe", b"MZ"), "\"lib/app/other/Squirrel.exe\" isn't allowed"),
            (with("lib/app/Squirrel.EXE", b"MZ"), "\"lib/app/Squirrel.EXE\" isn't allowed"),
            (with("lib/app/x.DLL", b"MZ"), "\"lib/app/x.DLL\" isn't allowed"),
            (with("lib/app/Rondell.defaults.json", b"{}"), "\"lib/app/Rondell.defaults.json\" isn't allowed"),
            (with("lib/app/services.json", b"{}"), "\"lib/app/services.json\" isn't allowed"),
            (with("evil.exe", b"MZ"), "\"evil.exe\" isn't allowed"),
            (with("lib/app/SQ.version", b"x"), "\"lib/app/SQ.version\" isn't allowed"),
            (with("_rels/.RELS", b"<?xml?>"), "\"_rels/.RELS\" twice"),
            (with("lib\\app\\rondell.exe", b"MZ"), "\"lib\\\\app\\\\rondell.exe\" isn't allowed"),
            (with("lib/app/../rondell.exe", b"MZ"), "\"lib/app/../rondell.exe\" isn't allowed"),
            (with("/lib/app/rondell.exe", b"MZ"), "\"/lib/app/rondell.exe\" isn't allowed"),
            (with("lib/app/rondell.exe.", b"MZ"), "\"lib/app/rondell.exe.\" isn't allowed"),
            (with("C:/rondell.exe", b"MZ"), "\"C:/rondell.exe\" isn't allowed"),
            // a program named as data
            (with("_rels/x.rels", b"MZ"), "_rels/x.rels: a program"),
            (with("Other.nuspec", b"<x/>"), "not one nuspec"),
            // velopack installs from the first entry ending ".nuspec", wherever it is in the package
            (with("lib/app/x.nuspec", nuspec_with(ID, "1.0.1", "evil.exe").as_bytes()), "\"lib/app/x.nuspec\" isn't allowed"),
            (with("_rels/x.nuspec", b"<x/>"), "\"_rels/x.nuspec\" isn't allowed"),
            (with("Other.NUSPEC", b"<x/>"), "\"Other.NUSPEC\" isn't allowed"),
            // velopack would make it a link to the path it holds
            (with("lib/app/rondell.exe.__symlink", b"C:/Windows/evil.exe"), "\"lib/app/rondell.exe.__symlink\" isn't allowed"),
            (with("lib/app/é.txt", b"x"), "\"lib/app/é.txt\" isn't allowed"),
        ];
        for (files, want) in cases {
            assert_eq!(fake_walk(&files, "1.0.1"), Err(want.to_string()));
        }
        // An older rondell.exe offered as a newer release; one without the main exe
        assert_eq!(fake_walk(&as_vpk_makes_it(), "1.0.2"), Err("lib/app/rondell.exe: its version is 1.0.1, not 1.0.2".into()));
        let no_exe: Vec<_> = as_vpk_makes_it().into_iter().filter(|(n, _)| n != EXE).collect();
        assert_eq!(fake_walk(&no_exe, "1.0.1"), Err("no rondell.exe in the package".into()));
    }

    // Velopack starts the nuspec's mainExe joined onto the install folder, and sq.version becomes the installed manifest:
    // a package with nothing but its manifest changed is refused
    #[test]
    fn the_manifest_is_this_release_and_starts_rondell_exe() {
        let spec = |files: &mut Vec<(String, Vec<u8>)>, nuspec: &str, installed: &str| {
            for (n, b) in files.iter_mut() {
                if n.ends_with(".nuspec") {
                    *b = nuspec.as_bytes().to_vec();
                } else if n == "lib/app/sq.version" {
                    *b = installed.as_bytes().to_vec();
                }
            }
        };
        let with = |nuspec: String| {
            let mut files = as_vpk_makes_it();
            spec(&mut files, &nuspec, &nuspec);
            files
        };
        let main = "the nuspec's mainExe isn't rondell.exe";
        for exe in [
            r"C:\Windows\evil.exe",
            r"\\host\share\rondell.exe",
            r"..\..\evil.exe",
            "../rondell.exe",
            "evil.exe",
            "Rondell_ExecutionStub.exe",
            "rondell.exe ",
            "Rondell.exe",
        ] {
            assert_eq!(fake_walk(&with(nuspec_with(ID, "1.0.1", exe)), "1.0.1"), Err(main.into()), "{exe}");
        }
        // velopack's parser keeps the last mainExe, as this check does
        let twice = nuspec("1.0.1").replace("<os>", "<mainExe>evil.exe</mainExe><os>");
        assert_eq!(fake_walk(&with(twice), "1.0.1"), Err(main.into()));
        assert_eq!(fake_walk(&with(nuspec_with("Other", "1.0.1", "rondell.exe")), "1.0.1"), Err("the nuspec names another package".into()));
        assert_eq!(fake_walk(&with(nuspec_with(ID, "1.0.2", "rondell.exe")), "1.0.1"), Err("the nuspec isn't 1.0.1".into()));
        assert_eq!(fake_walk(&with("<package/>".into()), "1.0.1"), Err("the nuspec is unreadable".into()));
        let mut other = as_vpk_makes_it();
        spec(&mut other, &nuspec("1.0.1"), &nuspec_with(ID, "1.0.1", "evil.exe"));
        assert_eq!(fake_walk(&other, "1.0.1"), Err("sq.version isn't the nuspec".into()));
        let no_installed: Vec<_> = as_vpk_makes_it().into_iter().filter(|(n, _)| n != "lib/app/sq.version").collect();
        assert_eq!(fake_walk(&no_installed, "1.0.1"), Err("sq.version isn't the nuspec".into()));
    }

    // The nuspec vpk wrote for a real package (RondellApp-1.0.0-full.nupkg) passes
    #[test]
    fn the_real_packages_manifest_passes() {
        assert_eq!(manifest_ok(nuspec_with("RondellApp", "1.0.0", "rondell.exe").as_bytes(), "RondellApp", "1.0.0"), Ok(()));
        assert_eq!(manifest_ok(nuspec_with("RondellApp", "1.0.0", "rondell.exe").as_bytes(), "rondellapp", "1.0.0"), Ok(()));
    }

    // The walk on a package vpk made, and the feed beside it: installed copies would refuse a package that fails here, or
    // never see it (docs/releasing.md)
    //   RONDELL_REAL_PKG=<…\RondellApp-x.y.z-full.nupkg> cargo test the_real_package_passes_the_walk -- --ignored
    #[test]
    #[ignore]
    fn the_real_package_passes_the_walk() {
        let pkg = PathBuf::from(std::env::var("RONDELL_REAL_PKG").expect("RONDELL_REAL_PKG"));
        let name = pkg.file_name().unwrap().to_str().unwrap();
        let version = name.strip_prefix("RondellApp-").and_then(|n| n.strip_suffix("-full.nupkg")).expect("RondellApp-<version>-full.nupkg");
        assert!(plain_name(name));
        let dir = temp("real");
        assert_eq!(check_package(&pkg, &dir, "RondellApp", version), Ok(()));
        let feed: VelopackAssetFeed = serde_json::from_slice(&std::fs::read(pkg.with_file_name(FEED)).unwrap()).unwrap();
        let listed = newest(&feed, "RondellApp", &Version::new(0, 0, 0)).expect("the feed lists the package");
        assert_eq!((listed.FileName.as_str(), listed.Version.as_str(), listed.Size), (name, version, pkg.metadata().unwrap().len()));
        assert_eq!(listed.SHA256.to_ascii_lowercase(), sha256_file(&pkg, &CancelToken::new(), &mut |_| {}).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A published release, as an installed copy of an older version fetches it (the whole package, over the network):
    //   RONDELL_REAL_FEED=https://github.com/<owner>/<repository>/releases/latest/download cargo test the_real_feed -- --ignored
    #[test]
    #[ignore]
    fn the_real_feed_has_a_package_that_passes() {
        let feed = std::env::var("RONDELL_REAL_FEED").expect("RONDELL_REAL_FEED");
        let dir = temp("feed");
        let (got, _) = stage(&feed, "RondellApp", &Version::new(0, 0, 0), &dir, None, check_package).unwrap().expect("a package");
        println!("{} {} bytes {}", got.FileName, got.Size, got.SHA256);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_stay_plain() {
        assert!(plain_entry("lib/app/rondell.exe") && plain_entry("[Content_Types].xml") && plain_entry("_rels/.rels"));
        for bad in [
            "",
            "a//b",
            "./a",
            "a/./b",
            "a/../b",
            "a\\b",
            "c:a",
            "a:stream",
            "/a",
            "a/",
            "a ",
            "a.",
            "a\u{1}b",
            "a/é.dll",
            "a\u{FFFD}",
            "a.__symlink",
            "a__symlink",
            "A.__SYMLINK",
        ] {
            assert!(!plain_entry(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_newest_full_package_of_ours_past_this_version() {
        let feed: VelopackAssetFeed = serde_json::from_str(
            r#"{"assets": [
                {"packageId": "Rondell", "version": "1.0.1", "type": "Full", "fileName": "a-full.nupkg"},
                {"PackageId": "Rondell", "Version": "1.2.0", "Type": "Full", "FileName": "b-full.nupkg"},
                {"PackageId": "Rondell", "Version": "1.3.0", "Type": "Delta", "FileName": "c-delta.nupkg"},
                {"PackageId": "Other", "Version": "9.0.0", "Type": "Full", "FileName": "d-full.nupkg"},
                {"PackageId": "Rondell", "Version": "not a version", "Type": "Full", "FileName": "e-full.nupkg"},
                {"PackageId": "Rondell", "Version": "0.9.0", "Type": "Full", "FileName": "f-full.nupkg"}
            ]}"#,
        )
        .unwrap();
        let v = |s: &str| Version::parse(s).unwrap();
        assert_eq!(newest(&feed, ID, &v("1.0.0")).map(|a| a.FileName), Some("b-full.nupkg".into()));
        assert_eq!(newest(&feed, "rondell", &v("1.1.0")).map(|a| a.Version), Some("1.2.0".into()));
        assert!(newest(&feed, ID, &v("1.2.0")).is_none() && newest(&feed, ID, &v("2.0.0")).is_none());
    }

    #[test]
    fn package_names_stay_plain() {
        assert!(plain_name("Rondell-1.0.1-full.nupkg") && plain_name("Rondell-1.0.1-beta.2-full.nupkg"));
        for bad in [
            "../Rondell-1.0.1-full.nupkg",
            "a/b-full.nupkg",
            "a\\b-full.nupkg",
            "x-full.nupkg?id=1",
            "c:x-full.nupkg",
            ".x-full.nupkg",
            "x.nupkg",
            "x-delta.nupkg",
        ] {
            assert!(!plain_name(bad), "{bad}");
        }
    }

    // Uninstall's Yes: only the downloads, the index and the models' checks in %LOCALAPPDATA%\Rondell; never that folder
    // itself, the notes, the log, the settings (%APPDATA%\Rondell) or anything else of the user's
    #[test]
    fn uninstall_deletes_only_downloads_and_the_index() {
        let local = paths::local_dir();
        let list = uninstall_deletes(local);
        let index = paths::index_file().parent().unwrap().to_path_buf();
        assert_eq!(list, [paths::default_models_dir(), paths::runtime_dir(), index, local.join("models.verified.json"), local.join("models.stopped")]);
        assert!(list.iter().all(|p| p.parent() == Some(local)), "{list:?}");
        let kept = [
            paths::notes_file(),
            paths::notes_files_dir(),
            paths::kept_file(),
            paths::launcher_file(),
            paths::log_file(),
            paths::webview_data(),
            paths::settings_file(),
        ];
        assert!(kept.iter().all(|k| !list.iter().any(|p| k.starts_with(p))), "{list:?}");
    }

    // The rondell:// link's command is `"<exe>" --link "%1"`
    #[test]
    fn the_links_command_quotes_the_exe_and_the_link() {
        assert_eq!(crate::pure::launch_line(r"C:\Rondell\current\rondell.exe", "--link", "%1"), r#""C:\Rondell\current\rondell.exe" --link "%1""#);
    }

    // The question is answered inside the uninstall hook, before Update.exe goes on (it kills the hook at 60 s);
    // only Yes deletes, and a question left unanswered gives up as No with time left to delete after a late Yes
    #[test]
    fn uninstall_asks_inside_the_hooks_time_and_only_yes_deletes() {
        assert!(deletes(IDYES));
        assert!(!deletes(windows::Win32::UI::WindowsAndMessaging::IDNO) && !deletes(MB_TIMEDOUT));
        assert!(ASK_WAIT <= Duration::from_secs(30), "{ASK_WAIT:?}");
    }

    #[test]
    fn a_check_is_due_once_a_day() {
        assert!(due(1_000_000, None) && due(1_000_000, Some(1_000_000 - DAY)) && due(1_000_000, Some(1_000_001)));
        assert!(!due(1_000_000, Some(1_000_000)) && !due(1_000_000, Some(1_000_000 - DAY + 1)));
    }

    // The real fetch, pick, download and SHA-256 path against a fake feed: the newer package is fetched with plain GETs
    // (no query, no header of ours), and as its rondell.exe isn't that version it's refused, so nothing is left to apply
    #[test]
    fn a_newer_package_is_fetched_and_one_that_fails_is_refused() {
        let body = nupkg("1.0.1");
        let name = "Rondell-1.0.1-full.nupkg";
        let feed = serde_json::json!({"Assets": [
            asset(ID, "1.0.1", "Full", name, &body),
            asset(ID, "1.0.0", "Full", "Rondell-1.0.0-full.nupkg", b"old"),
            asset("Other", "5.0.0", "Full", "Other-5.0.0-full.nupkg", b"other"),
        ]});
        let (base, heads) = serve(vec![("/feed/releases.win.json".into(), feed.to_string().into_bytes()), (format!("/feed/{name}"), body.clone())]);
        let current = Version::parse("1.0.0").unwrap();
        let dir = temp("fake");
        let (got, pkg) = stage(&base, ID, &current, &dir, None, accept).unwrap().unwrap();
        assert_eq!((got.Version.as_str(), std::fs::read(&pkg).unwrap()), ("1.0.1", body.clone()));
        let Err(Miss::Refused(sha, e)) = stage(&base, ID, &current, &dir, None, check_package) else { panic!("not refused") };
        assert_eq!(e, "refused 1.0.1 (lib/app/rondell.exe: its version is unknown, not 1.0.1)");
        assert_eq!(sha, sha256(&body));
        assert!(files_in(&dir).is_empty(), "{:?}", files_in(&dir));
        // Remembered: the next day's check reads only the feed
        assert!(matches!(stage(&base, ID, &current, &dir, Some(&sha), check_package), Ok(None)));
        let heads = heads.lock().unwrap();
        assert_eq!(heads.len(), 5);
        for h in heads.iter() {
            assert!(h.starts_with("GET /feed/") && !h.lines().next().unwrap().contains('?'), "{h}");
            let names: Vec<String> = h.lines().skip(1).filter_map(|l| l.split_once(':')).map(|(n, _)| n.trim().to_ascii_lowercase()).collect();
            assert!(names.iter().all(|n| ["host", "user-agent", "connection"].contains(&n.as_str())), "{names:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn older_equal_and_other_packages_are_ignored() {
        let feed = serde_json::json!({"Assets": [
            asset(ID, "1.0.0", "Full", "Rondell-1.0.0-full.nupkg", b"same"),
            asset(ID, "0.9.0", "Full", "Rondell-0.9.0-full.nupkg", b"old"),
            asset(ID, "2.0.0", "Delta", "Rondell-2.0.0-delta.nupkg", b"delta"),
            asset("Other", "5.0.0", "Full", "Other-5.0.0-full.nupkg", b"other"),
        ]});
        let (base, heads) = serve(vec![("/feed/releases.win.json".into(), feed.to_string().into_bytes())]);
        let dir = temp("older");
        assert!(stage(&base, ID, &Version::parse("1.0.0").unwrap(), &dir, None, accept).unwrap().is_none());
        assert_eq!(heads.lock().unwrap().len(), 1, "only the feed was asked for");
        assert!(!dir.exists());
    }

    #[test]
    fn a_wrong_checksum_or_size_is_refused() {
        let body = nupkg("1.0.1");
        let name = "Rondell-1.0.1-full.nupkg";
        let mut wrong = asset(ID, "1.0.1", "Full", name, &body);
        wrong["SHA256"] = sha256(b"something else").into();
        let mut short = asset(ID, "1.0.1", "Full", name, &body);
        short["Size"] = (body.len() - 1).into();
        let current = Version::parse("1.0.0").unwrap();
        let refused = |entry: &serde_json::Value, why: &str| Miss::Refused(entry["SHA256"].as_str().unwrap().into(), format!("refused 1.0.1 ({why})"));
        for (entry, why) in [(wrong.clone(), refused(&wrong, "checksum")), (short.clone(), refused(&short, "larger than the feed says"))] {
            let feed = serde_json::json!({ "Assets": [entry] });
            let (base, _) = serve(vec![("/feed/releases.win.json".into(), feed.to_string().into_bytes()), (format!("/feed/{name}"), body.clone())]);
            let dir = temp("sum");
            assert_eq!(stage(&base, ID, &current, &dir, None, accept).unwrap_err(), why);
            assert!(files_in(&dir).is_empty(), "{:?}", files_in(&dir));
            let _ = std::fs::remove_dir_all(&dir);
        }
        let (base, _) = serve(vec![("/feed/releases.win.json".into(), b"<html>".to_vec())]);
        assert_eq!(stage(&base, ID, &current, &temp("bad"), None, accept).unwrap_err(), retry("the feed couldn't be read"));
    }

    // The network's failures are tried again
    #[test]
    fn only_the_package_itself_is_refused() {
        let body = nupkg("1.0.1");
        let feed = serde_json::json!({ "Assets": [asset(ID, "1.0.1", "Full", "Rondell-1.0.1-full.nupkg", &body)] });
        let (base, _) = serve(vec![("/feed/releases.win.json".into(), feed.to_string().into_bytes())]);
        let current = Version::parse("1.0.0").unwrap();
        let dir = temp("retry");
        assert_eq!(stage(&base, ID, &current, &dir, None, accept).unwrap_err(), retry("1.0.1 not taken (download failed (HTTP 404))"));
        assert!(matches!(stage("https://127.0.0.1:1/feed", ID, &current, &dir, None, accept), Err(Miss::Retry(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A release's address at GitHub redirects twice: from github.com to any https address (GitHub may move its file
    // store), from anywhere else to github.com and that store only
    #[test]
    fn redirects_lead_to_github_only() {
        let leads = |from: &str, to: &str| leads(&url::Url::parse(from).unwrap(), &url::Url::parse(to).unwrap());
        let (github, store) = ("https://github.com/a/b/releases/latest/download/x", "https://release-assets.githubusercontent.com/x");
        for ok in
            ["https://github.com/a/b/releases/download/v1.0.1/releases.win.json", "https://release-assets.githubusercontent.com/x?sp=r", "https://GITHUB.com/a"]
        {
            assert!(leads(github, ok) && leads(store, ok), "{ok}");
        }
        for elsewhere in [
            "https://example.com/github.com",
            "https://github.com.example.com/a",
            "https://notgithub.com/a",
            "https://githubusercontent.com.example.com/a",
            "https://evilgithubusercontent.com/a",
            "https://github.com@example.com/a",
            "https://api.github.com/a",
        ] {
            assert!(leads(github, elsewhere), "{elsewhere}");
            for from in [store, "https://github.com.example.com/a", "https://github.com@example.com/a", "https://api.github.com/a"] {
                assert!(!leads(from, elsewhere), "{from} to {elsewhere}");
            }
        }
        for never in ["http://github.com/a/b", "http://example.com/a", "file:///C:/a"] {
            assert!(!leads(github, never) && !leads(store, never), "{never}");
        }
    }

    // The feed and the package behind redirects, a relative one and a whole address; nothing of ours goes along
    #[test]
    fn a_release_behind_redirects_is_fetched() {
        let body = nupkg("1.0.1");
        let name = "Rondell-1.0.1-full.nupkg";
        let feed = serde_json::json!({ "Assets": [asset(ID, "1.0.1", "Full", name, &body)] }).to_string().into_bytes();
        let (store, there) = serve(vec![("/feed/f?sig=1".into(), feed), ("/feed/p?sig=2".into(), body.clone())]);
        let (base, here) = serve(vec![
            ("/feed/releases.win.json".into(), b"-> /v1.0.1/f".to_vec()),
            ("/v1.0.1/f".into(), format!("-> {store}/f?sig=1").into_bytes()),
            (format!("/feed/{name}"), format!("-> {store}/p?sig=2").into_bytes()),
        ]);
        let dir = temp("redirect");
        let (_, pkg) = stage(&base, ID, &Version::parse("1.0.0").unwrap(), &dir, None, accept).unwrap().unwrap();
        assert_eq!(std::fs::read(&pkg).unwrap(), body);
        let (here, there) = (here.lock().unwrap(), there.lock().unwrap());
        assert_eq!((here.len(), there.len()), (3, 2));
        for h in here.iter().chain(there.iter()) {
            let names: Vec<String> = h.lines().skip(1).filter_map(|l| l.split_once(':')).map(|(n, _)| n.trim().to_ascii_lowercase()).collect();
            assert!(names.iter().all(|n| ["host", "user-agent", "connection"].contains(&n.as_str())), "{names:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A redirect to another host ends the check before that host hears of it, for the feed and for the package; so do
    // redirects without end
    #[test]
    fn a_redirect_elsewhere_is_not_followed() {
        let body = nupkg("1.0.1");
        let name = "Rondell-1.0.1-full.nupkg";
        let feed = serde_json::json!({ "Assets": [asset(ID, "1.0.1", "Full", name, &body)] }).to_string().into_bytes();
        let (other, heard) = serve(vec![("/feed/releases.win.json".into(), feed.clone()), (format!("/feed/{name}"), body)]);
        let other = other.replace("127.0.0.1", "localhost");
        let (current, dir) = (Version::parse("1.0.0").unwrap(), temp("elsewhere"));
        let why = |files: Vec<(String, Vec<u8>)>| stage(&serve(files).0, ID, &current, &dir, None, accept).unwrap_err();
        assert_eq!(
            why(vec![("/feed/releases.win.json".into(), format!("-> {other}/releases.win.json").into_bytes())]),
            retry("check failed (redirected to localhost)")
        );
        assert_eq!(
            why(vec![("/feed/releases.win.json".into(), feed), (format!("/feed/{name}"), format!("-> {other}/{name}").into_bytes())]),
            retry("1.0.1 not taken (download failed (redirected to localhost))")
        );
        assert!(heard.lock().unwrap().is_empty() && files_in(&dir).is_empty());
        let (base, asked) = serve(vec![("/feed/releases.win.json".into(), b"-> releases.win.json".to_vec())]);
        assert_eq!(stage(&base, ID, &current, &dir, None, accept).unwrap_err(), retry("check failed (too many redirects)"));
        assert_eq!(asked.lock().unwrap().len(), HOPS + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // At startup the pending package is still the one that was downloaded, by its SHA-256, and only then walked again
    #[test]
    fn a_pending_package_is_checked_again() {
        let dir = temp("pending");
        std::fs::create_dir_all(&dir).unwrap();
        let (pkg, body) = (dir.join("p-full.nupkg"), nupkg("1.0.1"));
        std::fs::write(&pkg, &body).unwrap();
        let sum = sha256(&body);
        let check = |ready: Option<&str>| check_pending(&pkg, &dir, ID, "1.0.1", ready, check_package).unwrap_err();
        assert_eq!(check(None), "not the package that was downloaded");
        assert_eq!(check(Some(&sha256(b"another"))), "not the package that was downloaded");
        assert_eq!(check(Some(&sum)), "lib/app/rondell.exe: its version is unknown, not 1.0.1", "the walk's own reason");
        std::fs::remove_file(&pkg).unwrap();
        assert_eq!(check(Some(&sum)), "package unreadable");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Velopack takes a checked package from the staging folder into a (test) install's packages folder, where the next
    // start finds it pending
    #[test]
    fn velopack_takes_the_staged_package() {
        let root = temp("vl");
        let config = install(&root);
        let body = nupkg("1.0.1");
        let name = "Rondell-1.0.1-full.nupkg";
        let feed = serde_json::json!({ "Assets": [asset(ID, "1.0.1", "Full", name, &body)] });
        let (base, _) = serve(vec![("/feed/releases.win.json".into(), feed.to_string().into_bytes()), (format!("/feed/{name}"), body)]);
        let dir = root.join("update");
        let (got, _) = stage(&base, ID, &Version::parse("1.0.0").unwrap(), &dir, None, accept).unwrap().unwrap();
        hand_off(&got, &dir, Some(config.clone())).unwrap();
        let pending = UpdateManager::new(NoneSource {}, None, Some(config)).unwrap().get_update_pending_restart().unwrap();
        assert_eq!((pending.Version.as_str(), pending.FileName.as_str()), ("1.0.1", name));
        assert!(root.join("packages").join(name).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    // After a power cut a damaged file can have the package's name in velopack's folder: velopack would keep that one
    #[test]
    fn a_damaged_file_gives_way_to_the_package() {
        let root = temp("damaged");
        let config = install(&root);
        let file = root.join("packages").join(package("1.0.1"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, [0; 64]).unwrap();
        let (base, _) = feed_of(&["1.0.1"], &[]);
        let dir = root.join("update");
        let (got, _) = stage(&base, ID, &Version::parse("1.0.0").unwrap(), &dir, None, accept).unwrap().unwrap();
        hand_off(&got, &dir, Some(config)).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), nupkg("1.0.1"));
        let _ = std::fs::remove_dir_all(&root);
    }

    // Update.exe couldn't replace the app folder and started this version again: the package waits. The next ordinary
    // start tries again; when Update.exe itself doesn't start, the package goes, and the next check takes it (and with it
    // Update.exe) anew
    #[test]
    fn a_failed_update_neither_loops_nor_stays() {
        let root = temp("apply");
        let config = checked(&root, &["1.0.1"]);
        let ready = state(&root);
        assert_eq!(ready["ready"], sha256(&nupkg("1.0.1")));
        let mut given = ready.clone();
        given["applying"] = 1.into();
        keep_state(&root, &given);
        apply(&root, Some(config.clone()), true, accept);
        assert_eq!((packages(&root), &state(&root)["ready"]), (vec![package("1.0.1")], &ready["ready"]), "restarted by Update.exe");
        assert!(state(&root)["applying"].is_null(), "and it may try again");
        let held = alone(&root).unwrap();
        apply(&root, Some(config.clone()), false, accept);
        assert_eq!((packages(&root), &state(&root)["ready"]), (vec![package("1.0.1")], &ready["ready"]), "the helper is at work");
        drop(held);
        apply(&root, Some(config.clone()), false, accept);
        assert!(packages(&root).is_empty() && state(&root)["ready"].is_null() && state(&root)["checked"] == NOW);
        check_feed(&feed_of(&["1.0.1"], &[]).0, &root, Some(config), NOW + DAY, false, accept);
        assert_eq!((packages(&root), &state(&root)["ready"]), (vec![package("1.0.1")], &sha256(&nupkg("1.0.1")).into()));
        let _ = std::fs::remove_dir_all(&root);
    }

    // Update.exe took the package and never came back: a start right after it just opens, a later one refuses the package,
    // and no check takes it again for a week
    #[test]
    fn an_update_that_never_finished_goes() {
        let root = temp("stopped");
        let config = checked(&root, &["1.0.1"]);
        let (sha, start) = (state(&root)["ready"].clone(), now());
        let given = |at: u64| {
            let mut s = state(&root);
            s["applying"] = at.into();
            keep_state(&root, &s);
        };
        given(start);
        apply(&root, Some(config.clone()), false, accept);
        assert_eq!((packages(&root), &state(&root)["applying"]), (vec![package("1.0.1")], &start.into()), "Update.exe may be at work");
        let base = feed_of(&["1.0.1"], &[]).0;
        let check = |day: u64| {
            check_feed(&base, &root, Some(config.clone()), start + day * DAY, false, accept);
            packages(&root)
        };
        assert_eq!((check(1), &state(&root)["applying"]), (vec![package("1.0.1")], &start.into()), "a check between keeps it");
        given(start - APPLYING_FOR);
        apply(&root, Some(config.clone()), false, accept);
        let s = state(&root);
        assert_eq!((packages(&root), &s["refused"], s["ready"].is_null(), s["applying"].is_null()), (vec![], &sha, true, true));
        assert_eq!((check(2), check(9)), (vec![], vec![package("1.0.1")]));
        // a file that isn't ours never stops the start
        std::fs::write(state_file(&root), "[1]").unwrap();
        apply(&root, Some(config.clone()), false, accept);
        assert!(packages(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    // A package that waits is only as good as the feed: read again each day, it keeps, replaces or withdraws it
    #[test]
    fn a_waiting_package_follows_the_feed() {
        let root = temp("waiting");
        let config = checked(&root, &["1.0.1"]);
        let mut day = NOW;
        let mut next = |base: &str| {
            day += DAY;
            check_feed(base, &root, Some(config.clone()), day, false, accept);
            (packages(&root), state(&root)["ready"].as_str().map(str::to_string), state(&root)["checked"] == day)
        };
        let has = |v: &str| (vec![package(v)], Some(sha256(&nupkg(v))));
        let (base, heads) = feed_of(&["1.0.1"], &[]);
        let (files, ready) = has("1.0.1");
        assert_eq!(next(&base), (files.clone(), ready.clone(), true), "the same one");
        assert_eq!(heads.lock().unwrap().len(), 1, "only the feed was asked for");
        assert_eq!(next(&serve(vec![]).0), (files, ready, false), "no feed: kept, and tried again within the hour");
        let (files, ready) = has("1.0.2");
        assert_eq!(next(&feed_of(&["1.0.1", "1.0.2"], &[]).0), (files, ready, true), "a newer one");
        let (files, ready) = has("1.0.1");
        assert_eq!(next(&feed_of(&["1.0.1"], &[]).0), (files, ready, true), "the newer one withdrawn");
        assert_eq!(next(&feed_of(&["1.0.3"], &["1.0.3"]).0), (vec![], None, true), "withdrawn, and the new one can't be fetched");
        let (files, ready) = has("1.0.1");
        assert_eq!(next(&feed_of(&["1.0.1"], &[]).0), (files, ready, true));
        assert_eq!(next(&feed_of(&["1.0.0"], &[]).0), (vec![], None, true), "nothing newer than this copy");
        let _ = std::fs::remove_dir_all(&root);
    }

    // After a run that ended badly the helper looks the same day, but never while the app does
    #[test]
    fn the_helper_checks_at_once_and_alone() {
        let root = temp("helper");
        let config = checked(&root, &[]);
        let (base, heads) = feed_of(&["1.0.1"], &[]);
        let check = |at_once: bool| {
            check_feed(&base, &root, Some(config.clone()), NOW + 60, at_once, accept);
            (heads.lock().unwrap().len(), packages(&root).len())
        };
        assert_eq!(check(false), (0, 0), "checked today");
        let app = alone(&root).unwrap();
        assert_eq!(check(true), (0, 0), "the app is at work");
        drop(app);
        assert_eq!(check(true), (2, 1));
        let _ = std::fs::remove_dir_all(&root);
    }

    // A good package can fail here once (a full disk, a virus scanner): it's fetched again a week later
    #[test]
    fn a_refusal_expires() {
        fn full_disk(_: &Path, _: &Path, _: &str, _: &str) -> Result<(), String> {
            Err("couldn't take it out (storage full)".into())
        }
        let root = temp("refusal");
        let config = install(&root);
        let (base, heads) = feed_of(&["1.0.1"], &[]);
        let check = |now: u64, check: Check| {
            check_feed(&base, &root, Some(config.clone()), now, false, check);
            (heads.lock().unwrap().len(), packages(&root).len())
        };
        assert_eq!(check(NOW, full_disk), (2, 0));
        assert_eq!(check(NOW + DAY, accept), (3, 0), "only the feed was asked for");
        assert_eq!(check(NOW + 6 * DAY, accept), (4, 0), "since the refusal, not since the last check");
        assert_eq!(check(NOW + 7 * DAY, accept), (6, 1));
        assert!(!still_refused(NOW, None) && !still_refused(NOW, Some(NOW + 1)), "no date, or the clock set back");
        let _ = std::fs::remove_dir_all(&root);
    }

    // The hourly timer doesn't fetch 30 MB again and again
    #[test]
    fn a_failed_download_counts_as_the_days_check() {
        let root = temp("failed");
        let config = install(&root);
        let (base, heads) = feed_of(&["1.0.1"], &["1.0.1"]);
        let check = |now: u64| {
            check_feed(&base, &root, Some(config.clone()), now, false, accept);
            heads.lock().unwrap().len()
        };
        assert_eq!((check(NOW), check(NOW + 3600), check(NOW + DAY)), (2, 2, 4));
        let _ = std::fs::remove_dir_all(&root);
    }
}
