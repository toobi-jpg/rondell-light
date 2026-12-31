// The launcher's catalog for the Find files bar ([`docs/find-files.md`]) and Settings' app pickers (programs):
// the installed apps (apps.rs, the shell's Apps folder) and the Windows settings pages (winsettings.rs), ranked by name
// (rank.rs). Built on a worker 10 s after start and again on demand when it's older than 60 s, or 5 s after a failed
// enumeration (doubling to 5 min); one that hangs past 10 s is abandoned and the old catalog stays. find() and get() only
// read the snapshot, from any thread. The log
// gets counts and times, never names.
pub mod apps;
pub mod icon;
pub mod rank;
pub mod winsettings;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde_json::{json, Value};

use self::rank::Key;
use super::spawn_job;
use crate::{paths, pure};

const FIRST_BUILD: Duration = Duration::from_secs(10);
const STALE: Duration = Duration::from_secs(60);
const WATCHDOG: Duration = Duration::from_secs(10);
// Enumerations left hanging before the catalog stops trying until the next start
const MAX_HUNG: u32 = 2;
// After a failed enumeration the next waits this long, doubling with each failure up to MAX_RETRY
const RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    App,
    Setting,
}

pub struct Entry {
    pub id: String,   // an app's AppsFolder parsing name; a setting's link
    pub name: String, // as shown: Windows' display language where known
    pub kind: Kind,
    pub area: String, // a setting's ("Accounts"), in English
    pub file: String, // what launch::shell_open gets
    pub params: String,
    pub target: (String, String), // an app's shortcut target and arguments as written (Settings' app pickers)
    // The name as shown, then in other languages (a setting's in English and the user's others, one of Windows' own
    // Store apps' in English): each ranks as the name
    names: Vec<Key>,
    aliases: Vec<Key>,  // an app's shortcut file names, exe names, App Paths names
    keywords: Vec<Key>, // a setting's (rank::keyword)
}

fn keys(list: &[String]) -> Vec<Key> {
    list.iter().map(|a| Key::new(a)).filter(|k| !k.is_empty()).collect()
}

impl Entry {
    fn new(id: String, name: String, kind: Kind, area: String, file: String, params: String, aliases: &[String]) -> Entry {
        let names = vec![Key::new(&name)];
        Entry { id, name, kind, area, file, params, target: Default::default(), names, aliases: keys(aliases), keywords: Vec::new() }
    }

    fn app(a: apps::App) -> Entry {
        let item = format!("shell:AppsFolder\\{}", a.id);
        let english = apps::inbox_name(&a.id);
        let mut e = Entry { target: (a.path, a.args), ..Entry::new(item.clone(), a.name, Kind::App, String::new(), item, String::new(), &a.aliases) };
        // Camera's English name finds Kamera as surely as the Camera settings page
        e.names.extend(english.map(Key::new));
        e
    }

    fn score(&self, q: &Key) -> f32 {
        self.names.iter().map(|n| rank::score(q, n, &self.aliases)).fold(rank::keyword(q, &self.keywords), f32::max)
    }

    // What launch::reveal shows for an app: its target when that's a file here, else its item in the Apps folder (a
    // Store app has no target)
    pub fn location(&self) -> &str {
        let t = std::path::Path::new(&self.target.0);
        if t.is_absolute() && t.is_file() {
            &self.target.0
        } else {
            &self.id
        }
    }
}

// What a picked Find files row does (UiEvent::Launch): Ctrl+Enter on an app shows its file, never starting it or counting
// a launch (N54); a settings page has no file and opens
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Show,
    Open, // started, and its launch count goes up
}

pub fn act(kind: Kind, reveal: bool) -> Act {
    if reveal && kind == Kind::App {
        Act::Show
    } else {
        Act::Open
    }
}

// Matches for a query: above the files (≥ rank::ABOVE_FILES, at most rank::MAX_ABOVE) and the weaker ones worth showing
#[derive(Default)]
pub struct Found {
    pub above: Vec<Arc<Entry>>,
    #[cfg_attr(not(test), allow(dead_code))] // the bar lists only those above
    pub below: Vec<Arc<Entry>>,
}

#[derive(Default)]
struct State {
    apps: Vec<Arc<Entry>>,
    settings: Vec<Arc<Entry>>,
    built: Option<Instant>, // the apps' last enumeration
    building: Option<(u64, Instant)>,
    generation: u64,
    hung: u32,
    tries: u32,             // enumerations started since the last that succeeded
    retry: Option<Instant>, // the next may start from then (none succeeded yet, or one failed, hung or panicked)
    launches: Option<HashMap<String, u32>>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

// At startup: the settings pages, then the apps, on a worker 10 s later
pub fn start(settings: &Value) {
    // Rondell Light has no launcher: Settings' app pickers list the apps when they open (installed)
    if crate::brand::LIGHT {
        return;
    }
    let languages = super::route::user_languages(settings);
    spawn_job("launcher", move || {
        std::thread::sleep(FIRST_BUILD);
        build_settings(&languages);
        kick();
    });
}

fn build_settings(languages: &[String]) {
    let t = Instant::now();
    let mut list = winsettings::list(crate::win::windows_build());
    // Without another language than English there's nothing to look up
    let other = super::route::windows_languages().iter().chain(languages).any(|l| l != "en");
    let named = match winsettings::index_refs() {
        Ok(refs) if other => winsettings::localize(&mut list, &refs, languages),
        Ok(_) => 0,
        Err(e) => {
            crate::log(&format!("launcher: Windows' settings index: {e}"));
            0
        }
    };
    let entries: Vec<Arc<Entry>> = list
        .into_iter()
        .map(|s| {
            let (file, params) = winsettings::open_args(&s.link);
            let mut local = s.local.into_iter();
            // Shown in Windows' display language when the index had it; English and the rest still find it
            let shown = local.next();
            let mut others: Vec<String> = local.collect();
            let name = match shown {
                Some(n) => {
                    others.push(s.name);
                    n
                }
                None => s.name,
            };
            let mut e = Entry::new(s.link, name, Kind::Setting, s.area, file, params, &[]);
            e.names.extend(keys(&others));
            e.keywords = keys(&s.keywords);
            Arc::new(e)
        })
        .collect();
    crate::log(&format!("launcher: {} settings pages, {named} with names from Windows, in {} ms", entries.len(), t.elapsed().as_millis()));
    with(|s| s.settings = entries);
}

// A new enumeration of the apps when one is due, unless one is running (and hasn't hung)
fn kick() {
    let Some(generation) = with(|s| begin(s, Instant::now())) else { return };
    // A panic clears it too, so the next find can try again
    struct Done(u64);
    impl Drop for Done {
        fn drop(&mut self) {
            with(|s| {
                if s.building.is_some_and(|(g, _)| g == self.0) {
                    s.building = None;
                }
            });
        }
    }
    let started = spawn_job("launcher apps", move || {
        let _done = Done(generation);
        let t = Instant::now();
        let found = apps::enumerate().map(|(list, counts)| (list.into_iter().map(|a| Arc::new(Entry::app(a))).collect(), counts));
        let ms = t.elapsed().as_millis();
        let launches = load_launches();
        with(|s| finished(s, generation, found, ms, launches));
    });
    if !started {
        with(|s| s.building = None);
    }
}

// Due: no snapshot or an old one, and the last start's wait (RETRY, doubling per failure) is over
fn due(s: &State, now: Instant) -> bool {
    s.built.is_none_or(|b| now.saturating_duration_since(b) > STALE) && s.retry.is_none_or(|r| now >= r)
}

// kick's start under the lock: the new enumeration's generation, or None when none is due or one still runs
fn begin(s: &mut State, now: Instant) -> Option<u64> {
    if !due(s, now) {
        return None;
    }
    if let Some((_, since)) = s.building {
        if now.saturating_duration_since(since) < WATCHDOG || s.hung >= MAX_HUNG {
            return None;
        }
        s.hung += 1;
        crate::log("launcher: the apps' enumeration hung; the old catalog stays");
    }
    s.generation += 1;
    s.building = Some((s.generation, now));
    // Until it succeeds, the next waits 5 s, 10 s, 20 s … up to MAX_RETRY
    s.retry = Some(now + RETRY.saturating_mul(1 << s.tries.min(10)).min(MAX_RETRY));
    s.tries += 1;
    Some(s.generation)
}

// An enumeration's result into the catalog; a failure keeps the old one and its retry time
fn finished(s: &mut State, generation: u64, found: Result<(Vec<Arc<Entry>>, apps::Counts), String>, ms: u128, launches: HashMap<String, u32>) {
    // A newer enumeration started while this one hung: its result is the one kept
    if s.generation != generation {
        return;
    }
    s.building = None;
    s.launches.get_or_insert(launches);
    match found {
        Ok((list, counts)) => {
            crate::log(&format!(
                "launcher: {} apps ({} merged, {} English names, {} shortcuts) in {ms} ms (Apps folder {} ms, shortcuts {} ms)",
                counts.apps, counts.merged, counts.english, counts.shortcuts, counts.folder_ms, counts.shortcuts_ms
            ));
            s.apps = list;
            s.built = Some(Instant::now());
            s.hung = 0;
            s.tries = 0;
            s.retry = None;
        }
        Err(e) => crate::log(&format!("launcher: the apps' enumeration failed: {e}")),
    }
}

// The query's matches, best first (any thread; an old snapshot, or none after a failed enumeration's wait, starts a new
// enumeration and it answers from what it has)
pub fn find(query: &str) -> Found {
    let q = Key::new(query);
    if q.is_empty() {
        return Found::default();
    }
    let (entries, launches, started) = with(|s| {
        let all: Vec<Arc<Entry>> = s.apps.iter().chain(&s.settings).cloned().collect();
        (all, s.launches.clone().unwrap_or_default(), s.generation > 0)
    });
    // The first one is launcher::start's
    if started {
        kick();
    }
    ranked(&q, entries, &launches)
}

fn ranked(q: &Key, entries: Vec<Arc<Entry>>, launches: &HashMap<String, u32>) -> Found {
    let _p = crate::perf::span("launcher.ranked");
    // Apps before settings and shorter names first among equals
    let mut matches: Vec<(f32, u32, Arc<Entry>)> =
        entries.into_iter().map(|e| (e.score(q), launches.get(&e.id).copied().unwrap_or(0), e)).filter(|m| m.0 > 0.0).collect();
    matches.sort_by_key(|m| (m.2.kind == Kind::Setting, m.2.name.chars().count()));
    let (above, mut below) = rank::pick(matches);
    below.truncate(rank::MAX_ABOVE);
    Found { above, below }
}

// An entry by its id (an app's "shell:AppsFolder\…", a setting's link)
pub fn get(id: &str) -> Option<Arc<Entry>> {
    with(|s| s.apps.iter().chain(&s.settings).find(|e| e.id == id).cloned())
}

// The installed apps (a worker) and whether an enumeration that can still finish is running; never waits: none yet or an
// old snapshot starts one, as find does. One running past WATCHDOG counts as hung, so a caller never waits on it.
fn installed() -> (Vec<Arc<Entry>>, bool) {
    kick();
    with(|s| (s.apps.clone(), s.built.is_none() && s.building.is_some_and(|(_, since)| since.elapsed() < WATCHDOG)))
}

// Settings' app pickers (Window's App, Run's program, the apps lists; a worker, op programs): the apps with a window open
// now and the installed ones, by name, each with what picking it saves in Run (`run`) and Window (`window`), null where
// that step couldn't start it (pure::open_app_values, pure::installed_app_values; a path as launch::start_name shortens
// it), an open one's exe name (`exe`, lowercase: what an apps list saves, so kept when neither step could start it), icon
// (a PNG data URL, null when it has none) and window title. `pending`: the installed apps are still being listed (the
// page asks again)
pub fn programs() -> Value {
    let (entries, pending) = installed();
    let mut apps: Vec<(String, String, Option<String>)> = entries
        .iter()
        .map(|e| {
            let (run, window) = pure::installed_app_values(&e.id, &e.target.0, &e.target.1);
            (e.name.clone(), run, window)
        })
        .collect();
    apps.sort_by_cached_key(|(name, run, _)| (name.to_lowercase(), run.clone()));
    let items: Vec<&str> = apps.iter().filter(|a| a.2.is_none()).map(|a| a.1.as_str()).collect();
    let short = |v: Option<&str>| v.map(super::engine::launch::start_name);
    let windows = crate::win::top_windows();
    // A Store app's window belongs to ApplicationFrameHost, which no step can start or tell apart
    let mut open: Vec<(String, Value)> = pure::app_list(windows.iter().cloned())
        .into_iter()
        .filter(|(exe, _)| exe != "applicationframehost.exe")
        .filter_map(|(exe, title)| {
            let path = &windows.iter().find(|(p, _)| pure::exe_name(p).as_deref() == Some(exe.as_str()))?.0;
            let (run, window) = pure::open_app_values(path, &items);
            let name =
                apps.iter().find(|a| a.2.as_deref().is_some_and(|w| w.eq_ignore_ascii_case(path)) || run.as_deref() == Some(a.1.as_str())).map(|a| a.0.clone());
            let name = name.or_else(|| super::media::description(path)).unwrap_or_else(|| pure::player_name(&exe));
            let icon = super::media::exe_icon_url(path);
            Some((
                name.to_lowercase(),
                json!({"name": name, "title": title, "exe": exe, "run": short(run.as_deref()), "window": short(window.as_deref()), "icon": icon}),
            ))
        })
        .collect();
    open.sort_by(|a, b| a.0.cmp(&b.0));
    let installed: Vec<Value> =
        apps.iter().map(|(name, run, window)| json!({"name": name, "run": short(Some(run)), "window": short(window.as_deref())})).collect();
    json!({"op": "programs", "open": open.into_iter().map(|o| o.1).collect::<Vec<_>>(), "installed": installed, "pending": pending})
}

// --- Launch counts (paths::launcher_file: ids and counts only) ---

fn load_launches() -> HashMap<String, u32> {
    let v: Value = std::fs::read(paths::launcher_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    v["launches"].as_object().into_iter().flatten().filter_map(|(k, n)| Some((k.clone(), n.as_u64()? as u32))).collect()
}

// An entry was opened: it ranks a little higher among its equals from now on
pub fn launched(id: &str) {
    let all = with(|s| {
        let l = s.launches.get_or_insert_with(HashMap::new);
        *l.entry(id.to_string()).or_insert(0) += 1;
        l.clone()
    });
    spawn_job("launcher save", move || {
        let text = serde_json::json!({ "launches": all }).to_string();
        if let Err(e) = std::fs::write(paths::launcher_file(), text) {
            crate::log(&format!("launcher: couldn't save the launch counts: {e}"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // The whole catalog on this PC: built, found by English names whatever Windows' language, timed
    #[test]
    fn catalog_on_this_pc() {
        build_settings(&["en".into()]);
        let t = Instant::now();
        let (list, counts) = apps::enumerate().unwrap();
        println!("enumeration: {counts:?} in {:?}", t.elapsed());
        with(|s| {
            s.apps = list
                .into_iter()
                .map(|a| {
                    Arc::new(Entry::new(
                        format!("shell:AppsFolder\\{}", a.id),
                        a.name,
                        Kind::App,
                        String::new(),
                        format!("shell:AppsFolder\\{}", a.id),
                        String::new(),
                        &a.aliases,
                    ))
                })
                .collect();
            s.built = Some(Instant::now());
        });
        let t = Instant::now();
        let f = find("display");
        println!("find in {:?}", t.elapsed());
        assert!(f.above.iter().any(|e| e.kind == Kind::Setting && e.id.starts_with("ms-settings:display")), "a settings page");
        let f = find("cmd");
        assert!(f.above.iter().any(|e| e.kind == Kind::App), "Command Prompt by its exe name");
        assert!(f.above.len() <= rank::MAX_ABOVE);
        let found = find("control panel").above;
        let cp = found.iter().find(|e| e.kind == Kind::Setting).expect("Control Panel's page");
        assert_eq!((cp.file.as_str(), cp.params.as_str()), ("control.exe", ""));
        assert!(get(&cp.id).is_some());
        assert!(find("").above.is_empty() && find("qqqqzzzz").above.is_empty());
    }

    // Ctrl+Enter on an app (Find files): its target file when it's here, else its item in the Apps folder
    #[test]
    fn app_location() {
        let item = "shell:AppsFolder\\Some.App_x!App".to_string();
        let app = |target: &str| Entry {
            target: (target.into(), String::new()),
            ..Entry::new(item.clone(), "Some".into(), Kind::App, String::new(), item.clone(), String::new(), &[])
        };
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        assert_eq!(app(&exe).location(), exe);
        assert_eq!(app("").location(), item, "a Store app");
        assert_eq!(app("C:\\gone\\nothing.exe").location(), item, "no longer there");
        assert_eq!(app("nothing.exe").location(), item, "not a full path");
    }

    // As on a PC with Windows in English and Store apps named in the user's language: an app named by a one-word query
    // in any of its languages comes before the settings pages, a page found only by a keyword stays under the files, and
    // a page the query names still comes first
    #[test]
    fn apps_and_settings_pages_in_order() {
        fn entry(kind: Kind, name: &str, others: &[&str], keywords: &[&str]) -> Arc<Entry> {
            let mut e = Entry::new(name.into(), name.into(), kind, String::new(), String::new(), String::new(), &[]);
            e.names.extend(others.iter().map(|n| Key::new(n)));
            e.keywords = keywords.iter().map(|k| Key::new(k)).collect();
            Arc::new(e)
        }
        let all = vec![
            entry(Kind::App, "Камера", &["Camera"], &[]),
            entry(Kind::App, "Audiorekorder", &["Sound Recorder"], &[]),
            entry(Kind::Setting, "Camera", &["Камера"], &[]),
            entry(Kind::Setting, "Default camera", &[], &[]),
            entry(Kind::Setting, "Scanners and cameras", &[], &[]),
            entry(Kind::Setting, "Bluetooth & devices", &[], &["Devices", "Camera", "Mouse", "Phone Link"]),
            entry(Kind::Setting, "Bluetooth and other devices", &[], &["Devices"]),
            entry(Kind::Setting, "Display", &[], &["Size", "Night light"]),
            entry(Kind::Setting, "Duplicating my display", &[], &["Presentation"]),
            entry(Kind::Setting, "Advanced display settings", &[], &[]),
            entry(Kind::Setting, "Sound", &[], &[]),
        ];
        let find = |q: &str| {
            let f = ranked(&Key::new(q), all.clone(), &HashMap::new());
            let names = |v: &[Arc<Entry>]| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
            (names(&f.above), names(&f.below))
        };
        assert_eq!(
            find("camera"),
            (vec!["Камера".into(), "Camera".into(), "Default camera".into(), "Scanners and cameras".into()], vec!["Bluetooth & devices".to_string()])
        );
        assert_eq!(find("камера").0, ["Камера", "Camera"], "the page by its name in the user's other language");
        assert_eq!(find("presentation"), (vec![], vec!["Duplicating my display".to_string()]), "a keyword: under the files");
        assert!(find("size").0.is_empty());
        assert_eq!(find("night light").0, ["Display"], "a keyword of two words");
        assert_eq!(find("bluetooth").0, ["Bluetooth & devices", "Bluetooth and other devices"]);
        assert_eq!(find("display settings").0, ["Advanced display settings"]);
        assert_eq!(find("sound").0, ["Sound", "Audiorekorder"], "the page's whole name over the app's prefix");
    }

    // A clear typo of a whole name comes first, whichever of an app's names it is: Windows' Notepad shown in German
    // (its English name from INBOX) before Notepad++, whose shown name is shorter; the same in Cyrillic
    #[test]
    fn a_typo_of_a_whole_name_in_any_language_first() {
        let app = |name: &str, others: &[&str]| {
            let mut e = Entry::new(name.into(), name.into(), Kind::App, String::new(), String::new(), String::new(), &[name.to_string()]);
            e.names.extend(others.iter().map(|n| Key::new(n)));
            Arc::new(e)
        };
        let first = |q: &str, all: Vec<Arc<Entry>>| ranked(&Key::new(q), all, &HashMap::new()).above.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(first("notpead", vec![app("Notepad++", &[]), app("Editor", &["Notepad"])]), ["Editor", "Notepad++"]);
        assert_eq!(first("notpead", vec![app("Notepad++", &[]), app("Notepad", &[])]), ["Notepad", "Notepad++"]);
        assert_eq!(
            first("notpead", vec![app("Notepad Next", &[]), app("Notepad++", &[]), app("Editor", &["Notepad"])]),
            ["Editor", "Notepad++", "Notepad Next"]
        );
        assert_eq!(first("болкнот", vec![app("Блокнот++", &[]), app("Editor", &["Блокнот"])]), ["Editor", "Блокнот++"]);
    }

    // A failed enumeration (here a fake one: fails twice, then succeeds) is tried again once its wait is over, the wait
    // doubling and capped; one at a time; a hung one is left after WATCHDOG, until MAX_HUNG
    #[test]
    fn failed_enumeration_is_retried() {
        let t = Instant::now();
        let item = "shell:AppsFolder\\Some.App_x!App".to_string();
        let app = || Arc::new(Entry::new(item.clone(), "Some".into(), Kind::App, String::new(), item.clone(), String::new(), &[]));
        let mut fake = [Err("no Apps folder".to_string()), Err("no Apps folder".to_string()), Ok((vec![app()], apps::Counts::default()))].into_iter();
        let mut s = State::default();
        let g = begin(&mut s, t).expect("none yet");
        assert_eq!(begin(&mut s, t + RETRY), None, "one at a time");
        finished(&mut s, g, fake.next().unwrap(), 0, HashMap::new());
        assert!(s.apps.is_empty() && s.built.is_none() && s.building.is_none());
        assert_eq!(begin(&mut s, t + RETRY - Duration::from_millis(1)), None, "waits RETRY");
        let g = begin(&mut s, t + RETRY).expect("tried again");
        finished(&mut s, g, fake.next().unwrap(), 0, HashMap::new());
        assert_eq!(begin(&mut s, t + 2 * RETRY), None, "the wait doubles");
        let g = begin(&mut s, t + 3 * RETRY).expect("tried a third time");
        finished(&mut s, g, fake.next().unwrap(), 0, HashMap::new());
        assert_eq!(s.apps.len(), 1);
        assert!(s.built.is_some() && s.tries == 0 && s.retry.is_none());
        assert_eq!(begin(&mut s, Instant::now()), None, "a fresh snapshot isn't due");
        let mut s = State { tries: 30, ..Default::default() };
        begin(&mut s, t);
        assert_eq!(s.retry, Some(t + MAX_RETRY), "capped");
        // A hung one: the next starts after WATCHDOG and the late result is dropped; after MAX_HUNG none starts
        let mut s = State::default();
        let hung = begin(&mut s, t).unwrap();
        begin(&mut s, t + WATCHDOG).expect("the first hung");
        finished(&mut s, hung, Ok((vec![app()], apps::Counts::default())), 0, HashMap::new());
        assert!(s.apps.is_empty() && s.building.is_some(), "the hung one's result is dropped");
        begin(&mut s, t + 3 * WATCHDOG).expect("the second hung");
        assert_eq!(begin(&mut s, t + Duration::from_secs(3600)), None, "stopped after MAX_HUNG");
    }

    // N54: Ctrl+Enter on an app only shows it (not started, not counted); Enter starts it; a settings page always opens
    #[test]
    fn ctrl_enter_never_starts_an_app() {
        assert_eq!(act(Kind::App, true), Act::Show);
        assert_eq!(act(Kind::App, false), Act::Open);
        assert_eq!((act(Kind::Setting, true), act(Kind::Setting, false)), (Act::Open, Act::Open));
    }

    // Settings' app pickers on this PC: counts and time, never names (ignored: it enumerates on its own worker, which
    // would race catalog_on_this_pc's snapshot)
    #[test]
    #[ignore]
    fn programs_on_this_pc() {
        let t = Instant::now();
        let first = programs();
        println!("first answer in {:?}, pending {}", t.elapsed(), first["pending"]);
        let mut v = first;
        while v["pending"] == true && t.elapsed() < WATCHDOG {
            std::thread::sleep(Duration::from_millis(100));
            v = programs();
        }
        let (open, installed) = (v["open"].as_array().unwrap(), v["installed"].as_array().unwrap());
        let window = installed.iter().filter(|a| a["window"].is_string()).count();
        let icons = open.iter().filter(|a| a["icon"].is_string()).count();
        println!("{} open ({icons} with icons), {} installed ({window} for Window) in {:?}", open.len(), installed.len(), t.elapsed());
        assert!(installed.len() > 10 && window > 0);
        assert!(installed.iter().all(|a| a["name"].is_string() && a["run"].as_str().is_some_and(|r| !r.is_empty())));
        assert!(open.iter().all(|a| a["exe"].is_string()));
    }
}
