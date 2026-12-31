// The browsers' bookmarks for the Bookmarks pill, read live each time it opens: Chromium browsers' `Bookmarks` JSON
// (chromium.rs) and Firefox's places.sqlite (firefox.rs). Everything here reads files or the registry: a worker's, never
// the UI thread's (N1). A parsed tree is kept per source (load): used as it is for FRESH, then until its files' modified
// time or size change; one read at a time per source. Nothing is logged: titles, urls, folder names and profile paths
// are the user's.
//
// A folder's path (what a pill saves) works in any browser, since the pill's browser can be the one in front: a root key
// (`bar`, `other`, `mobile`, `menu`) then folder titles, joined by `/`, with `%` and `/` in a title escaped as `%25` and
// `%2F`. Of two sibling folders with one title, the first is the one a path names. Inside Rondell (a ring of bookmarks,
// Search) a folder is also named by its place in its parent (child: "%#<index>", which no escaped title can be), never
// saved.
mod chromium;
mod favicons;
mod firefox;
pub mod ring;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant, SystemTime},
};

use serde_json::{json, Value};
use windows::Win32::{
    System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    UI::Shell::FOLDERID_RoamingAppData,
};

use super::launcher::apps::reg_string;
use crate::paths;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Browser {
    Chrome,
    Edge,
    Brave,
    Vivaldi,
    Opera,
    OperaGx,
    Firefox,
}

impl Browser {
    pub fn name(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome",
            Browser::Edge => "Edge",
            Browser::Brave => "Brave",
            Browser::Vivaldi => "Vivaldi",
            Browser::Opera => "Opera",
            Browser::OperaGx => "Opera GX",
            Browser::Firefox => "Firefox",
        }
    }

    // A source id's first part
    pub fn key(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome",
            Browser::Edge => "edge",
            Browser::Brave => "brave",
            Browser::Vivaldi => "vivaldi",
            Browser::Opera => "opera",
            Browser::OperaGx => "operagx",
            Browser::Firefox => "firefox",
        }
    }

    fn exe_name(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome.exe",
            Browser::Edge => "msedge.exe",
            Browser::Brave => "brave.exe",
            Browser::Vivaldi => "vivaldi.exe",
            Browser::Opera | Browser::OperaGx => "opera.exe",
            Browser::Firefox => "firefox.exe",
        }
    }
}

// One browser profile's bookmarks
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub id: String, // stable: "chrome:Profile 1", "firefox:<profile folder>", "opera" (its folder is its one profile)
    pub browser: Browser,
    pub profile: String, // a Chromium profile's folder name, a Firefox profile's Name ("" for Opera)
    pub dir: PathBuf,    // the profile's folder
    pub name: String,    // as Settings shows it: "Chrome" when the browser has one profile, else "Chrome · Personal"
    pub last_used: bool, // Chromium's last used profile, Firefox's default
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Page { title: String, url: String },
    Folder { title: String, path: String }, // `path` opens it with folder()
}

// A folder's direct children in the browser's order
#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub title: String,
    pub items: Vec<Node>,
}

// One row of tree(): a folder and how deep it sits (a root is 0)
#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    pub path: String,
    pub title: String,
    pub depth: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    NotFound,     // no folder at that path in this source
    Read(String), // the files couldn't be read (the text names no path or title)
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound => write!(f, "That bookmark folder isn't there."),
            Error::Read(e) => write!(f, "The bookmarks couldn't be read ({e})."),
        }
    }
}

// What a reader found in a browser's folder, before ids and names
struct Profile {
    profile: String,
    dir: PathBuf,
    label: String, // the profile's own name ("" for Opera's one)
    last_used: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Root {
    Bar,
    Other,
    Mobile,
    Menu, // Firefox's only
}

impl Root {
    const ALL: [Root; 4] = [Root::Bar, Root::Other, Root::Mobile, Root::Menu];

    fn key(self) -> &'static str {
        match self {
            Root::Bar => "bar",
            Root::Other => "other",
            Root::Mobile => "mobile",
            Root::Menu => "menu",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Root::Bar => "Bookmarks bar",
            Root::Other => "Other bookmarks",
            Root::Mobile => "Mobile bookmarks",
            Root::Menu => "Bookmarks menu",
        }
    }
}

enum Item {
    Page { title: String, url: String },
    Folder { title: String, items: Vec<Item> },
}

// A source's whole bookmark tree, its roots in the browser's order
struct Tree {
    roots: Vec<(Root, Vec<Item>)>,
}

impl Tree {
    // The roots worth listing: an empty Mobile bookmarks is left out (most people never had one)
    fn shown(&self) -> impl Iterator<Item = &(Root, Vec<Item>)> {
        self.roots.iter().filter(|(r, items)| *r != Root::Mobile || !items.is_empty())
    }
}

// A bookmarklet runs script in the page; it can't be opened as one
fn bookmarklet(url: &str) -> bool {
    url.trim_start().get(..11).is_some_and(|s| s.eq_ignore_ascii_case("javascript:"))
}

// --- Sources ---

// Where each Chromium browser keeps its profiles: in %LOCALAPPDATA% (true) or %APPDATA%
const CHROMIUM: [(Browser, bool, &str); 6] = [
    (Browser::Chrome, true, "Google\\Chrome\\User Data"),
    (Browser::Edge, true, "Microsoft\\Edge\\User Data"),
    (Browser::Brave, true, "BraveSoftware\\Brave-Browser\\User Data"),
    (Browser::Vivaldi, true, "Vivaldi\\User Data"),
    (Browser::Opera, false, "Opera Software\\Opera Stable"),
    (Browser::OperaGx, false, "Opera Software\\Opera GX Stable"),
];

// The installed browsers' profiles that hold bookmarks (reads files: a worker's). A test build (N6) with RONDELL_BOOKMARKS
// set reads <it>\Local and <it>\Roaming instead, so a live run never shows your own (tests/fixtures/bookmarks).
pub fn sources() -> Vec<Source> {
    if let Some(dir) = std::env::var_os("RONDELL_BOOKMARKS").filter(|_| !paths::is_install()).map(PathBuf::from) {
        return sources_in(&dir.join("Local"), &dir.join("Roaming"));
    }
    let roaming = paths::known_folder(&FOLDERID_RoamingAppData).or_else(|| std::env::var_os("APPDATA").map(PathBuf::from)).unwrap_or_default();
    sources_in(&paths::local_appdata(), &roaming)
}

// sources() under these %LOCALAPPDATA% and %APPDATA%: by browser (CHROMIUM's order, then Firefox), each browser's
// profiles in its own order
pub fn sources_in(local_appdata: &Path, appdata: &Path) -> Vec<Source> {
    let mut found: Vec<(Browser, Vec<Profile>)> = Vec::new();
    for (b, local, rel) in CHROMIUM {
        let base = if local { local_appdata } else { appdata };
        found.push((b, chromium::profiles(&base.join(rel), matches!(b, Browser::Opera | Browser::OperaGx))));
    }
    found.push((Browser::Firefox, firefox::profiles(&appdata.join("Mozilla\\Firefox"))));
    let mut out = Vec::new();
    for (browser, profiles) in found {
        let one = profiles.len() == 1;
        for p in profiles {
            let part =
                if browser == Browser::Firefox { p.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { p.profile.clone() };
            let id = if part.is_empty() { browser.key().to_string() } else { format!("{}:{part}", browser.key()) };
            let name = if one || p.label.is_empty() { browser.name().to_string() } else { format!("{} · {}", browser.name(), p.label) };
            out.push(Source { id, browser, profile: p.profile, dir: p.dir, name, last_used: p.last_used });
        }
    }
    out
}

// A browser's profile to read: its last used (Firefox: default) one, else its first
pub fn pick(sources: &[Source], browser: Browser) -> Option<&Source> {
    sources.iter().find(|s| s.browser == browser && s.last_used).or_else(|| sources.iter().find(|s| s.browser == browser))
}

// The source a pill's `browser` names: "" Windows' default browser, "front" the browser in front (not a browser, or one
// without bookmarks here: the default), else a source id (gone: None). A default browser without bookmarks here, or none
// known, is the first source found.
pub fn resolve<'a>(sources: &'a [Source], browser: &str, front: Option<Browser>, default: Option<Browser>) -> Option<&'a Source> {
    match browser {
        "" | "front" => {
            let front = front.filter(|_| browser == "front").and_then(|b| pick(sources, b));
            front.or_else(|| default.and_then(|b| pick(sources, b))).or(sources.first())
        }
        id => sources.iter().find(|s| s.id == id),
    }
}

// resolve() on this PC (reads files and the registry: a worker's); `front_exe` the app in front (Press.app)
pub fn which(browser: &str, front_exe: &str) -> Option<Source> {
    let all = sources();
    let front = if browser == "front" { browser_of_exe(front_exe) } else { None };
    resolve(&all, browser, front, default_browser()).cloned()
}

// --- Which browser ---

// The browser Windows opens https links in (reads the registry: a worker's)
pub fn default_browser() -> Option<Browser> {
    const KEY: &str = "Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\https\\";
    // Newer Windows 11 builds keep the choice under UserChoiceLatest, leaving UserChoice as it was
    let prog_id = reg_string(HKEY_CURRENT_USER, &format!("{KEY}UserChoiceLatest\\ProgId"), Some("ProgId"))
        .or_else(|| reg_string(HKEY_CURRENT_USER, &format!("{KEY}UserChoice"), Some("ProgId")))?;
    browser_of_progid(prog_id.trim())
}

pub fn browser_of_progid(prog_id: &str) -> Option<Browser> {
    let p = prog_id.to_ascii_lowercase();
    Some(match p.as_str() {
        "chromehtml" => Browser::Chrome,
        "msedgehtm" => Browser::Edge,
        "bravehtml" => Browser::Brave,
        "operastable" => Browser::Opera,
        "opera gxstable" => Browser::OperaGx,
        // Their ProgIds end in a per-install hash
        _ if p.starts_with("vivaldihtm.") => Browser::Vivaldi,
        _ if p.starts_with("firefoxurl-") => Browser::Firefox,
        _ => return None,
    })
}

// The browser an exe (a name or a path) is: the app in front. Opera GX runs as opera.exe too, from an "Opera GX" folder.
pub fn browser_of_exe(exe: &str) -> Option<Browser> {
    let lower = exe.to_lowercase();
    Some(match lower.rsplit(['\\', '/']).next().unwrap_or_default() {
        "chrome.exe" => Browser::Chrome,
        "msedge.exe" => Browser::Edge,
        "brave.exe" => Browser::Brave,
        "vivaldi.exe" => Browser::Vivaldi,
        "opera.exe" if lower.contains("opera gx") => Browser::OperaGx,
        "opera.exe" => Browser::Opera,
        "firefox.exe" => Browser::Firefox,
        _ => return None,
    })
}

// --- Opening a bookmark ---

// The arguments that open `url` in this source's browser and profile. Chromium: --profile-directory picks the profile (a
// running browser takes the url into that profile's window). Firefox (Mozilla's command line options): -P <name> starts
// or reaches that profile, -new-tab opens the url in a new tab of it.
pub fn open_args(src: &Source, url: &str) -> Vec<String> {
    match src.browser {
        Browser::Firefox if !src.profile.is_empty() => vec!["-P".into(), src.profile.clone(), "-new-tab".into(), url.into()],
        Browser::Firefox => vec!["-new-tab".into(), url.into()],
        _ if src.profile.is_empty() => vec![url.into()],
        _ => vec![format!("--profile-directory={}", src.profile), url.into()],
    }
}

// A browser's program: App Paths (HKCU, then HKLM), else where its installer puts it (reads the registry: a worker's)
pub fn exe(browser: Browser) -> Option<PathBuf> {
    let key = format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{}", browser.exe_name());
    let registered =
        [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().filter_map(|root| reg_string(root, &key, None)).map(|v| PathBuf::from(v.trim().trim_matches('"')));
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let local = Some(paths::local_appdata());
    let (pf, pf86) = (env("ProgramFiles"), env("ProgramFiles(x86)"));
    let installed: Vec<Option<PathBuf>> = match browser {
        Browser::Chrome => vec![
            pf.map(|d| d.join("Google\\Chrome\\Application\\chrome.exe")),
            pf86.map(|d| d.join("Google\\Chrome\\Application\\chrome.exe")),
            local.map(|d| d.join("Google\\Chrome\\Application\\chrome.exe")),
        ],
        Browser::Edge => vec![pf86.map(|d| d.join("Microsoft\\Edge\\Application\\msedge.exe")), pf.map(|d| d.join("Microsoft\\Edge\\Application\\msedge.exe"))],
        Browser::Brave => vec![
            pf.map(|d| d.join("BraveSoftware\\Brave-Browser\\Application\\brave.exe")),
            pf86.map(|d| d.join("BraveSoftware\\Brave-Browser\\Application\\brave.exe")),
            local.map(|d| d.join("BraveSoftware\\Brave-Browser\\Application\\brave.exe")),
        ],
        Browser::Vivaldi => vec![local.map(|d| d.join("Vivaldi\\Application\\vivaldi.exe")), pf.map(|d| d.join("Vivaldi\\Application\\vivaldi.exe"))],
        Browser::Opera => vec![local.map(|d| d.join("Programs\\Opera\\opera.exe")), pf.map(|d| d.join("Opera\\opera.exe"))],
        Browser::OperaGx => vec![local.map(|d| d.join("Programs\\Opera GX\\opera.exe"))],
        Browser::Firefox => vec![
            pf.map(|d| d.join("Mozilla Firefox\\firefox.exe")),
            pf86.map(|d| d.join("Mozilla Firefox\\firefox.exe")),
            local.map(|d| d.join("Mozilla Firefox\\firefox.exe")),
        ],
    };
    // Opera and Opera GX share opera.exe's App Paths name: the path tells them apart
    registered.chain(installed.into_iter().flatten()).find(|p| browser_of_exe(&p.to_string_lossy()) == Some(browser) && p.is_file())
}

// --- Folders ---

// The roots this source has, as (path, title)
#[cfg(test)]
pub fn roots(src: &Source) -> Result<Vec<(String, String)>, Error> {
    Ok(load(src)?.shown().map(|(r, _)| (r.key().to_string(), r.title().to_string())).collect())
}

// The folder at `path` ("" is the bookmarks bar): its title and direct children. A sub folder carries its own path; of
// two sibling folders with one title both carry the first's.
pub fn folder(src: &Source, path: &str) -> Result<Folder, Error> {
    let tree = load(src)?;
    let path = if path.is_empty() { Root::Bar.key() } else { path };
    let (title, items) = find(&tree, path).ok_or(Error::NotFound)?;
    let items = items
        .iter()
        .map(|i| match i {
            Item::Page { title, url } => Node::Page { title: title.clone(), url: url.clone() },
            Item::Folder { title, .. } => Node::Folder { title: title.clone(), path: format!("{path}/{}", escape(title)) },
        })
        .collect();
    Ok(Folder { title, items })
}

// Every folder for Settings' pick list, roots first at depth 0, each followed by its sub folders. A later sibling with
// the same title as an earlier one is left out with its sub folders: no path names it.
pub fn tree(src: &Source) -> Result<Vec<Branch>, Error> {
    let tree = load(src)?;
    let mut out = Vec::new();
    for (root, items) in tree.shown() {
        out.push(Branch { path: root.key().to_string(), title: root.title().to_string(), depth: 0 });
        branches(items, root.key(), 1, &mut out);
    }
    Ok(out)
}

fn branches(items: &[Item], path: &str, depth: usize, out: &mut Vec<Branch>) {
    let mut seen: Vec<&str> = Vec::new();
    for i in items {
        let Item::Folder { title, items } = i else { continue };
        if seen.contains(&title.as_str()) {
            continue;
        }
        seen.push(title);
        let path = format!("{path}/{}", escape(title));
        out.push(Branch { path: path.clone(), title: title.clone(), depth });
        branches(items, &path, depth + 1, out);
    }
}

// --- Settings' page ops (a worker answers: reply_later) ---

// bookmarks: every source with its folders (one whose files can't be read is left out), and the default browser's
pub fn page_sources(id: Value) -> Value {
    let all = sources();
    let default = default_browser().and_then(|b| pick(&all, b)).map_or(String::new(), |s| s.id.clone());
    let list: Vec<Value> = all
        .iter()
        .filter_map(|s| {
            let folders: Vec<Value> = tree(s).ok()?.into_iter().map(|b| json!({"path": b.path, "title": b.title, "depth": b.depth})).collect();
            Some(json!({"id": s.id, "name": s.name, "folders": folders}))
        })
        .collect();
    json!({"op": "bookmarks", "id": id, "default": default, "sources": list})
}

// bookmarkCopy {browser, folder}: the folder's title and bookmarks for an editable copy, folders nested 3 deep (a
// deeper one's items empty)
pub fn page_copy(req: &Value) -> Value {
    let id = req["id"].clone();
    let fail = |e: &str| json!({"op": "bookmarkCopy", "id": id, "error": e});
    let Some(src) = which(req["browser"].as_str().unwrap_or(""), "") else { return fail("Browser not found") };
    match copy_items(&src, req["folder"].as_str().unwrap_or(""), 1) {
        Ok((title, items)) => json!({"op": "bookmarkCopy", "id": id, "title": title, "items": items}),
        Err(Error::NotFound) => fail("Folder not found"),
        Err(e) => fail(&e.to_string()),
    }
}

fn copy_items(src: &Source, path: &str, depth: usize) -> Result<(String, Vec<Value>), Error> {
    let f = folder(src, path)?;
    let mut items = Vec::new();
    for n in f.items {
        items.push(match n {
            // The copy becomes an Open step, a template that ShellExecutes: web links only, no {variable} in them
            Node::Page { title, url } => match ring::target(&url, false) {
                Some(url) => json!({"title": title, "url": url.replace('{', "%7B").replace('}', "%7D")}),
                None => continue,
            },
            Node::Folder { title, path } => {
                let inner = if depth < 3 { copy_items(src, &path, depth + 1)?.1 } else { Vec::new() };
                json!({"title": title, "folder": path, "items": inner})
            }
        });
    }
    Ok((f.title, items))
}

fn find<'a>(tree: &'a Tree, path: &str) -> Option<(String, &'a [Item])> {
    let mut parts = path.split('/');
    let root = parts.next().and_then(|k| Root::ALL.into_iter().find(|r| r.key() == k))?;
    let mut items: &[Item] = &tree.roots.iter().find(|(r, _)| *r == root)?.1;
    let mut title = root.title().to_string();
    fn at(i: &Item) -> Option<(String, &[Item])> {
        match i {
            Item::Folder { title, items } => Some((title.clone(), items.as_slice())),
            Item::Page { .. } => None,
        }
    }
    for part in parts {
        (title, items) = match part.strip_prefix(PLACE).and_then(|n| n.parse::<usize>().ok()) {
            Some(n) => items.get(n).and_then(at)?,
            None => items.iter().filter(|i| matches!(i, Item::Folder { title, .. } if *title == unescape(part))).find_map(at)?,
        };
    }
    Some((title, items))
}

// A path part naming a folder by its place among its parent's items (child)
const PLACE: &str = "%#";

// The folder that is item `index` of the folder at `path` (its Folder.items index): a path for Rondell's own use, so of
// two sibling folders with one title each is the one it names
pub fn child(path: &str, index: usize) -> String {
    format!("{}/{PLACE}{index}", if path.is_empty() { Root::Bar.key() } else { path })
}

fn escape(title: &str) -> String {
    title.replace('%', "%25").replace('/', "%2F")
}

// escape() undone: %2F first, so an escaped "%2F" ("%252F") stays "%2F"
fn unescape(part: &str) -> String {
    part.replace("%2F", "/").replace("%2f", "/").replace("%25", "%")
}

// --- Cache ---

// Each file's modified time and size (None: not there)
type Stamp = Vec<Option<(SystemTime, u64)>>;

fn stamp(files: &[PathBuf]) -> Stamp {
    files.iter().map(|f| std::fs::metadata(f).ok().and_then(|m| Some((m.modified().ok()?, m.len())))).collect()
}

// A tree read this recently is used whatever its files say: a browser writes places.sqlite-wal (and its favicons) on
// every visit, so the stamp alone would read (copy) the files on every press, its warm-up and its hover each. A change
// shows within this.
const FRESH: Duration = Duration::from_secs(30);

// The last tree read per source folder (its files' stamp and when, taken before the read); one entry each, so it stays
// as small as the number of profiles
static CACHE: Mutex<Option<HashMap<PathBuf, (Stamp, Instant, Arc<Tree>)>>> = Mutex::new(None);

// A cached read still holds: younger than `fresh`, else its files unchanged (`stamp`, asked only then)
fn holds(at: Instant, fresh: Duration, now: Instant, same: impl FnOnce() -> bool) -> bool {
    now.saturating_duration_since(at) < fresh || same()
}

// The sources being read (Turn): one read at a time each, a second asker waits for it and uses what it read
static BUSY: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static DONE: Condvar = Condvar::new();

pub(super) struct Turn(PathBuf);

impl Turn {
    // This thread's turn to read `dir` (a key: a profile folder, or one with a suffix for another store), once no other
    // thread is reading it
    pub(super) fn take(dir: PathBuf) -> Turn {
        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        while busy.contains(&dir) {
            busy = DONE.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        busy.push(dir.clone());
        Turn(dir)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).retain(|d| *d != self.0);
        DONE.notify_all();
    }
}

fn load(src: &Source) -> Result<Arc<Tree>, Error> {
    let files: Vec<PathBuf> = match src.browser {
        Browser::Firefox => firefox::FILES.iter().map(|f| src.dir.join(f)).collect(),
        _ => vec![src.dir.join(chromium::FILE)],
    };
    let cached = || {
        let c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let (s, at, tree) = c.as_ref()?.get(&src.dir)?;
        holds(*at, FRESH, Instant::now(), || *s == stamp(&files)).then(|| tree.clone())
    };
    if let Some(tree) = cached() {
        return Ok(tree);
    }
    // (another thread's read of it, waited for, is used)
    let _turn = Turn::take(src.dir.clone());
    if let Some(tree) = cached() {
        return Ok(tree);
    }
    // Taken before the read: a change during it leaves an older stamp, so the next open reads again
    let (stamp, at) = (stamp(&files), Instant::now());
    let tree = Arc::new(match src.browser {
        Browser::Firefox => firefox::read(&src.dir)?,
        _ => chromium::read(&src.dir)?,
    });
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(src.dir.clone(), (stamp, at, tree.clone()));
    Ok(tree)
}

// At startup, on a worker: the copies of browser databases (firefox::Scratch) an ended Rondell left in %TEMP% (a crash
// skips their Drop), older than an hour; only our own prefixes. Then the site icons no read has kept for 30 days.
pub fn sweep() {
    firefox::sweep(&std::env::temp_dir(), Duration::from_secs(3600));
    favicons::sweep(&favicons::dir(), Duration::from_secs(30 * 86_400));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::time::Duration;

    // A fresh fixture folder per test (never the user's browser files)
    fn fixture(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rondell-bookmarks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    const LOCAL_STATE: &str = r#"{"profile": {
        "info_cache": {"Default": {"name": "Personal"}, "Profile 1": {"name": "Work"}, "Profile 2": {"name": "No bookmarks"}},
        "last_used": "Profile 1",
        "profiles_order": ["Profile 1", "Default", "Profile 2"]
    }}"#;

    const BOOKMARKS: &str = r#"{"roots": {
        "bookmark_bar": {"type": "folder", "name": "Bookmarks bar", "children": [
            {"type": "url", "name": "Alpha", "url": "https://alpha.example/"},
            {"type": "folder", "name": "Work", "children": [
                {"type": "folder", "name": "A/B 100%", "children": [{"type": "url", "name": "Deep", "url": "https://deep.example/"}]},
                {"type": "url", "name": "", "url": "https://untitled.example/"}
            ]},
            {"type": "url", "name": "Bookmarklet", "url": "javascript:alert(1)"},
            {"type": "folder", "name": "Work", "children": [{"type": "folder", "name": "Hidden", "children": []}]},
            {"type": "url", "name": "Zed", "url": "https://zed.example/"}
        ]},
        "other": {"type": "folder", "name": "Other bookmarks", "children": [{"type": "url", "name": "Notes", "url": "file:///C:/notes.txt"}]},
        "synced": {"type": "folder", "name": "Mobile bookmarks", "children": []}
    }}"#;

    const PROFILES_INI: &str = "[General]\nStartWithLastProfile=1\n\n[Profile1]\nName=other\nIsRelative=1\nPath=Profiles/b2.other\n\n[Profile0]\nName=default-release\nIsRelative=1\nPath=Profiles/a1.default-release\nDefault=1\n\n[Profile2]\nName=empty\nIsRelative=1\nPath=Profiles/c3.empty\n\n[Install308046B0AF4A39CB]\nDefault=Profiles/b2.other\nLocked=1\n";

    // %LOCALAPPDATA% and %APPDATA% with Chrome (two profiles with bookmarks, one without), Edge (one), Opera, and
    // Firefox (two profiles with places.sqlite, one without)
    fn browsers(name: &str) -> (PathBuf, PathBuf) {
        let root = fixture(name);
        let (local, roaming) = (root.join("Local"), root.join("Roaming"));
        let chrome = local.join("Google\\Chrome\\User Data");
        write(&chrome.join("Local State"), LOCAL_STATE);
        write(&chrome.join("Default\\Bookmarks"), BOOKMARKS);
        write(&chrome.join("Profile 1\\Bookmarks"), BOOKMARKS);
        std::fs::create_dir_all(chrome.join("Profile 2")).unwrap();
        write(&local.join("Microsoft\\Edge\\User Data\\Default\\Bookmarks"), BOOKMARKS);
        write(&roaming.join("Opera Software\\Opera Stable\\Bookmarks"), BOOKMARKS);
        let firefox = roaming.join("Mozilla\\Firefox");
        write(&firefox.join("profiles.ini"), PROFILES_INI);
        for p in ["a1.default-release", "b2.other"] {
            write(&firefox.join("Profiles").join(p).join("places.sqlite"), "");
        }
        std::fs::create_dir_all(firefox.join("Profiles\\c3.empty")).unwrap();
        (local, roaming)
    }

    #[test]
    fn finds_sources_and_names_them() {
        let (local, roaming) = browsers("sources");
        let found = sources_in(&local, &roaming);
        let ids: Vec<&str> = found.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["chrome:Profile 1", "chrome:Default", "edge:Default", "opera", "firefox:b2.other", "firefox:a1.default-release"]);
        let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Chrome · Work", "Chrome · Personal", "Edge", "Opera", "Firefox · other", "Firefox · default-release"]);
        assert_eq!(found[0].dir, local.join("Google\\Chrome\\User Data\\Profile 1"));
        assert_eq!(found[3].dir, roaming.join("Opera Software\\Opera Stable"));
        assert_eq!(found[3].profile, "");
        assert_eq!(found[5].profile, "default-release");
        assert_eq!(found[5].dir, roaming.join("Mozilla\\Firefox\\Profiles\\a1.default-release"));
        // Chrome's last_used; Firefox's install default wins over Default=1
        assert_eq!(pick(&found, Browser::Chrome).map(|s| s.id.as_str()), Some("chrome:Profile 1"));
        assert_eq!(pick(&found, Browser::Firefox).map(|s| s.id.as_str()), Some("firefox:b2.other"));
        assert_eq!(pick(&found, Browser::Edge).map(|s| s.id.as_str()), Some("edge:Default"));
        assert_eq!(pick(&found, Browser::Brave), None);
        assert!(sources_in(&local.join("none"), &roaming.join("none")).is_empty());
    }

    #[test]
    fn chromium_profiles_without_local_state() {
        let root = fixture("no-state");
        write(&root.join("Profile 10\\Bookmarks"), BOOKMARKS);
        write(&root.join("Profile 2\\Bookmarks"), BOOKMARKS);
        write(&root.join("Default\\Bookmarks"), BOOKMARKS);
        let found = chromium::profiles(&root, false);
        let dirs: Vec<&str> = found.iter().map(|p| p.profile.as_str()).collect();
        assert_eq!(dirs, ["Default", "Profile 2", "Profile 10"]);
        assert_eq!(found.iter().map(|p| p.last_used).collect::<Vec<_>>(), [true, false, false], "Default without last_used");
    }

    fn chrome_source(dir: &Path) -> Source {
        Source {
            id: "chrome:Default".into(),
            browser: Browser::Chrome,
            profile: "Default".into(),
            dir: dir.to_path_buf(),
            name: "Chrome".into(),
            last_used: true,
        }
    }

    fn page(title: &str, url: &str) -> Node {
        Node::Page { title: title.into(), url: url.into() }
    }

    fn sub(title: &str, path: &str) -> Node {
        Node::Folder { title: title.into(), path: path.into() }
    }

    #[test]
    fn chromium_folders() {
        let dir = fixture("chromium");
        write(&dir.join("Bookmarks"), BOOKMARKS);
        let src = chrome_source(&dir);
        assert_eq!(
            roots(&src).unwrap(),
            [("bar".to_string(), "Bookmarks bar".to_string()), ("other".to_string(), "Other bookmarks".to_string())],
            "an empty Mobile bookmarks isn't listed"
        );
        let bar = folder(&src, "").unwrap();
        assert_eq!(bar, folder(&src, "bar").unwrap());
        assert_eq!(bar.title, "Bookmarks bar");
        // The browser's order; the bookmarklet left out; both Work folders shown, both opening the first
        assert_eq!(bar.items, [page("Alpha", "https://alpha.example/"), sub("Work", "bar/Work"), sub("Work", "bar/Work"), page("Zed", "https://zed.example/")]);
        let work = folder(&src, "bar/Work").unwrap();
        assert_eq!(work.title, "Work");
        assert_eq!(work.items, [sub("A/B 100%", "bar/Work/A%2FB 100%25"), page("https://untitled.example/", "https://untitled.example/")]);
        let deep = folder(&src, "bar/Work/A%2FB 100%25").unwrap();
        assert_eq!((deep.title.as_str(), deep.items), ("A/B 100%", vec![page("Deep", "https://deep.example/")]));
        assert_eq!(folder(&src, "other").unwrap().items, [page("Notes", "file:///C:/notes.txt")]);
        assert_eq!(folder(&src, "mobile").unwrap(), Folder { title: "Mobile bookmarks".into(), items: vec![] });
        for missing in ["menu", "bar/Nope", "bar/Work/Hidden", "bar/A", "nope", "bar/Work/A/B 100%"] {
            assert_eq!(folder(&src, missing), Err(Error::NotFound), "{missing}");
        }
        let t = tree(&src).unwrap();
        let got: Vec<(&str, usize)> = t.iter().map(|b| (b.path.as_str(), b.depth)).collect();
        assert_eq!(got, [("bar", 0), ("bar/Work", 1), ("bar/Work/A%2FB 100%25", 2), ("other", 0)], "the second Work and its folders can't be named");
        assert_eq!(t[2].title, "A/B 100%");
    }

    #[test]
    fn escapes_round_trip() {
        for title in ["plain", "a/b", "100%", "%2F", "/25", "%25/%", ""] {
            assert_eq!(unescape(&escape(title)), title);
            assert!(!escape(title).contains('/'));
        }
    }

    // places.sqlite as Firefox shapes it (the columns read here), in WAL mode with the writer still open, like a running
    // Firefox: the last bookmark is only in places.sqlite-wal
    fn places(dir: &Path) -> Connection {
        let c = Connection::open(dir.join("places.sqlite")).unwrap();
        c.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url LONGVARCHAR, title LONGVARCHAR);
             CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER DEFAULT NULL, parent INTEGER, position INTEGER, title LONGVARCHAR, guid TEXT UNIQUE);
             INSERT INTO moz_places (id, url) VALUES (1, 'https://first.example/'), (2, 'https://second.example/'), (3, 'https://untitled.example/'),
                 (4, 'place:sort=8&maxResults=10'), (5, 'javascript:void(0)'), (6, 'https://inside.example/'), (7, 'https://menu.example/'),
                 (8, 'https://loose.example/'), (9, 'https://fresh.example/');
             INSERT INTO moz_bookmarks (id, type, fk, parent, position, title, guid) VALUES
                 (1, 2, NULL, 0, 0, '', 'root________'),
                 (2, 2, NULL, 1, 0, 'menu', 'menu________'),
                 (3, 2, NULL, 1, 1, 'toolbar', 'toolbar_____'),
                 (4, 2, NULL, 1, 2, 'tags', 'tags________'),
                 (5, 2, NULL, 1, 3, 'unfiled', 'unfiled_____'),
                 (6, 2, NULL, 1, 4, 'mobile', 'mobile______'),
                 (20, 1, 2, 3, 1, 'Second', 'g20'),
                 (21, 1, 1, 3, 0, 'First', 'g21'),
                 (22, 3, NULL, 3, 2, NULL, 'g22'),
                 (23, 2, NULL, 3, 3, 'Dev/Ops', 'g23'),
                 (24, 1, 3, 3, 4, NULL, 'g24'),
                 (25, 1, 4, 3, 5, 'Most visited', 'g25'),
                 (26, 1, 5, 3, 6, 'Bookmarklet', 'g26'),
                 (27, 1, 6, 23, 0, 'Inside', 'g27'),
                 (28, 1, 7, 2, 0, 'Menu item', 'g28'),
                 (29, 1, 8, 5, 0, 'Loose', 'g29');
             PRAGMA wal_checkpoint(TRUNCATE);
             PRAGMA wal_autocheckpoint = 0;
             INSERT INTO moz_bookmarks (id, type, fk, parent, position, title, guid) VALUES (30, 1, 9, 5, 1, 'Fresh', 'g30');",
        )
        .unwrap();
        c
    }

    #[test]
    fn firefox_folders() {
        let dir = fixture("firefox");
        let _writer = places(&dir);
        assert!(dir.join("places.sqlite-wal").metadata().is_ok_and(|m| m.len() > 0), "the fixture has a WAL to copy");
        let src = Source {
            id: "firefox:x".into(),
            browser: Browser::Firefox,
            profile: "default-release".into(),
            dir: dir.clone(),
            name: "Firefox".into(),
            last_used: true,
        };
        let keys: Vec<String> = roots(&src).unwrap().into_iter().map(|r| r.0).collect();
        assert_eq!(keys, ["bar", "menu", "other"]);
        let bar = folder(&src, "bar").unwrap();
        // By position; the separator, the place: query and the bookmarklet left out; no title shows the url
        assert_eq!(
            bar.items,
            [
                page("First", "https://first.example/"),
                page("Second", "https://second.example/"),
                sub("Dev/Ops", "bar/Dev%2FOps"),
                page("https://untitled.example/", "https://untitled.example/")
            ]
        );
        assert_eq!(folder(&src, "bar/Dev%2FOps").unwrap().items, [page("Inside", "https://inside.example/")]);
        assert_eq!(folder(&src, "menu").unwrap(), Folder { title: "Bookmarks menu".into(), items: vec![page("Menu item", "https://menu.example/")] });
        assert_eq!(
            folder(&src, "other").unwrap().items,
            [page("Loose", "https://loose.example/"), page("Fresh", "https://fresh.example/")],
            "the WAL's bookmark too"
        );
        assert_eq!(folder(&src, "mobile").unwrap().items, []);
        assert_eq!(folder(&src, "bar/Dev/Ops"), Err(Error::NotFound));
        let t: Vec<(String, usize)> = tree(&src).unwrap().into_iter().map(|b| (b.path, b.depth)).collect();
        assert_eq!(t, [("bar".to_string(), 0), ("bar/Dev%2FOps".to_string(), 1), ("menu".to_string(), 0), ("other".to_string(), 0)]);
        // The copies are gone
        let prefix = format!("rondell-places-{}-", std::process::id());
        assert!(!std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(&prefix)));
        let gone = Source { dir: dir.join("missing"), ..src };
        assert!(matches!(folder(&gone, "bar"), Err(Error::Read(_))));
    }

    // A repeat read with the same modified time and size is the cached tree; a newer modified time reads the file again
    #[test]
    fn caches_until_the_file_changes() {
        let dir = fixture("cache");
        let file = dir.join("Bookmarks");
        write(&file, BOOKMARKS);
        let src = chrome_source(&dir);
        let first = |src: &Source| match &folder(src, "bar").unwrap().items[0] {
            Node::Page { title, .. } => title.clone(),
            n => panic!("{n:?}"),
        };
        assert_eq!(first(&src), "Alpha");
        let modified = file.metadata().unwrap().modified().unwrap();
        write(&file, &BOOKMARKS.replacen("Alpha", "Omega", 1));
        let set = |t: SystemTime| std::fs::File::options().write(true).open(&file).unwrap().set_modified(t).unwrap();
        set(modified + Duration::from_secs(5));
        assert_eq!(first(&src), "Alpha", "read just now: kept whatever the file says (FRESH)");
        let age = |by: Duration| {
            let mut c = CACHE.lock().unwrap();
            let e = c.as_mut().unwrap().get_mut(&src.dir).unwrap();
            e.1 = e.1.checked_sub(by).unwrap();
        };
        age(FRESH);
        assert_eq!(first(&src), "Omega", "older: its files changed, read again");
        let changed = file.metadata().unwrap().modified().unwrap();
        write(&file, &BOOKMARKS.replacen("Alpha", "Gamma", 1));
        set(changed);
        age(FRESH);
        assert_eq!(first(&src), "Omega", "older, same time and size: not read again");
    }

    #[test]
    fn a_read_holds_for_a_while() {
        let t0 = Instant::now();
        assert!(holds(t0, FRESH, t0 + Duration::from_secs(29), || panic!("not asked")));
        assert!(!holds(t0, FRESH, t0 + FRESH, || false));
        assert!(holds(t0, FRESH, t0 + FRESH, || true));
    }

    // One read of a source at a time: a second asker waits for the first
    #[test]
    fn one_read_at_a_time() {
        let dir = PathBuf::from("rondell-turn-test");
        let first = Turn::take(dir.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn({
            let dir = dir.clone();
            move || {
                let _t = Turn::take(dir);
                tx.send(()).unwrap();
            }
        });
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "waits");
        drop(first);
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok(), "its turn after");
        waiter.join().unwrap();
    }

    // Sibling folders with one title: a title path names the first, a place path (child) each
    #[test]
    fn folders_by_place() {
        let dir = fixture("place");
        write(&dir.join("Bookmarks"), BOOKMARKS);
        let src = chrome_source(&dir);
        let titles = |path: &str| {
            folder(&src, path)
                .unwrap()
                .items
                .iter()
                .map(|n| match n {
                    Node::Page { title, .. } | Node::Folder { title, .. } => title.clone(),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(child("", 2), "bar/%#2");
        assert_eq!(titles("bar"), ["Alpha", "Work", "Work", "Zed"]);
        assert_eq!(titles(&child("", 2)), ["Hidden"], "the second Work");
        assert_eq!(titles(&child("", 1)), titles("bar/Work"), "the first");
        assert_eq!(titles(&child(&child("", 1), 0)), ["Deep"]);
        assert!(matches!(folder(&src, &child("", 0)), Err(Error::NotFound)), "a page");
        assert!(matches!(folder(&src, &child("", 9)), Err(Error::NotFound)));
        assert!(matches!(folder(&src, "bar/%#x"), Err(Error::NotFound)));
    }

    // Old copies of ours go; anything else in the folder stays, and so do ours younger than the age
    #[test]
    fn sweeps_old_copies() {
        let temp = fixture("sweep");
        let names = ["rondell-places-12-0-5", "rondell-favicons-7-3-9", "rondell-favicons-test-x", "rondell-other-1-2-3", "places-1"].map(crate::brand::named);
        for n in &names {
            write(&temp.join(n).join("places.sqlite"), "x");
        }
        write(&temp.join(crate::brand::named("rondell-places-9-9-9.txt")), "a file");
        firefox::sweep(&temp, Duration::from_secs(3600));
        assert!(names.iter().all(|n| temp.join(n).is_dir()), "none an hour old");
        firefox::sweep(&temp, Duration::ZERO);
        let left: Vec<String> = names.into_iter().filter(|n| temp.join(n).is_dir()).collect();
        assert_eq!(left, ["rondell-favicons-test-x", "rondell-other-1-2-3", "places-1"].map(crate::brand::named));
        assert!(temp.join(crate::brand::named("rondell-places-9-9-9.txt")).is_file(), "folders only");
    }

    #[test]
    fn browsers_by_progid_and_exe() {
        let cases = [
            ("ChromeHTML", Some(Browser::Chrome)),
            ("MSEdgeHTM", Some(Browser::Edge)),
            ("BraveHTML", Some(Browser::Brave)),
            ("VivaldiHTM.ABCDEFGHIJKLMNOPQRSTUVWXYZ", Some(Browser::Vivaldi)),
            ("OperaStable", Some(Browser::Opera)),
            ("Opera GXStable", Some(Browser::OperaGx)),
            ("FirefoxURL-308046B0AF4A39CB", Some(Browser::Firefox)),
            ("IE.HTTPS", None),
            ("ChromeHTMLx", None),
            ("", None),
        ];
        for (id, want) in cases {
            assert_eq!(browser_of_progid(id), want, "{id}");
        }
        let cases = [
            ("chrome.exe", Some(Browser::Chrome)),
            ("C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe", Some(Browser::Edge)),
            ("BRAVE.EXE", Some(Browser::Brave)),
            ("vivaldi.exe", Some(Browser::Vivaldi)),
            ("C:\\Users\\me\\AppData\\Local\\Programs\\Opera\\opera.exe", Some(Browser::Opera)),
            ("C:\\Users\\me\\AppData\\Local\\Programs\\Opera GX\\opera.exe", Some(Browser::OperaGx)),
            ("opera.exe", Some(Browser::Opera)),
            ("C:/Program Files/Mozilla Firefox/firefox.exe", Some(Browser::Firefox)),
            ("notepad.exe", None),
            ("C:\\chrome.exe\\other.exe", None),
        ];
        for (exe, want) in cases {
            assert_eq!(browser_of_exe(exe), want, "{exe}");
        }
    }

    #[test]
    fn open_lines() {
        let chrome = Source { profile: "Profile 1".into(), ..chrome_source(Path::new("x")) };
        assert_eq!(open_args(&chrome, "https://a.example/"), ["--profile-directory=Profile 1", "https://a.example/"]);
        let opera = Source { browser: Browser::Opera, profile: String::new(), ..chrome.clone() };
        assert_eq!(open_args(&opera, "https://a.example/"), ["https://a.example/"]);
        let firefox = Source { browser: Browser::Firefox, profile: "default release".into(), ..chrome };
        assert_eq!(open_args(&firefox, "https://a.example/"), ["-P", "default release", "-new-tab", "https://a.example/"]);
    }

    // "": the default browser's picked profile; "front": the browser in front, else the default; an id: that source.
    // No default with bookmarks here: the first source; an id that's gone: none.
    #[test]
    fn which_browser() {
        let (local, roaming) = browsers("resolve");
        let all = sources_in(&local, &roaming);
        let id = |s: Option<&Source>| s.map(|s| s.id.clone());
        assert_eq!(id(resolve(&all, "", None, Some(Browser::Firefox))).as_deref(), Some("firefox:b2.other"));
        assert_eq!(id(resolve(&all, "", Some(Browser::Edge), Some(Browser::Firefox))).as_deref(), Some("firefox:b2.other"), "the front only for front");
        assert_eq!(id(resolve(&all, "front", Some(Browser::Edge), Some(Browser::Firefox))).as_deref(), Some("edge:Default"));
        assert_eq!(id(resolve(&all, "front", None, Some(Browser::Firefox))).as_deref(), Some("firefox:b2.other"), "not a browser: the default");
        assert_eq!(id(resolve(&all, "front", Some(Browser::Brave), Some(Browser::Edge))).as_deref(), Some("edge:Default"), "no bookmarks here: the default");
        assert_eq!(id(resolve(&all, "", Some(Browser::Brave), Some(Browser::Brave))).as_deref(), Some("chrome:Profile 1"), "nor the default: the first");
        assert_eq!(id(resolve(&all, "", None, None)).as_deref(), Some("chrome:Profile 1"));
        assert_eq!(id(resolve(&all, "chrome:Default", Some(Browser::Edge), Some(Browser::Firefox))).as_deref(), Some("chrome:Default"));
        assert_eq!(id(resolve(&all, "vivaldi:Default", None, Some(Browser::Chrome))), None, "a source that's gone");
        assert_eq!(id(resolve(&[], "", None, Some(Browser::Chrome))), None);
    }

    // An editable copy: pages and folders in order, folders nested 3 deep, a deeper one with no items
    #[test]
    fn copies_a_folder() {
        let dir = fixture("copy");
        let deep = r#"{"roots": {"bookmark_bar": {"type": "folder", "children": [
            {"type": "url", "name": "Top", "url": "https://top.example/"},
            {"type": "folder", "name": "One", "children": [{"type": "folder", "name": "Two", "children": [
                {"type": "url", "name": "In two", "url": "https://two.example/"},
                {"type": "folder", "name": "Three", "children": [{"type": "url", "name": "Too deep", "url": "https://deep.example/"}]}]}]}
        ]}}}"#;
        write(&dir.join("Bookmarks"), deep);
        let (title, items) = copy_items(&chrome_source(&dir), "", 1).unwrap();
        assert_eq!(title, "Bookmarks bar");
        assert_eq!(
            Value::from(items),
            json!([{"title": "Top", "url": "https://top.example/"},
                {"title": "One", "folder": "bar/One", "items": [{"title": "Two", "folder": "bar/One/Two", "items": [
                    {"title": "In two", "url": "https://two.example/"},
                    {"title": "Three", "folder": "bar/One/Two/Three", "items": []}]}]}])
        );
        assert_eq!(copy_items(&chrome_source(&dir), "bar/Nope", 1), Err(Error::NotFound));
    }

    // A copy keeps web links only, braces encoded so a bookmark never names a template variable; a folder of refused
    // pages still comes back
    #[test]
    fn copies_only_web_links() {
        let dir = fixture("copy-web");
        let tree = r#"{"roots": {"bookmark_bar": {"type": "folder", "children": [
            {"type": "url", "name": "Search", "url": "search-ms:query=x&crumb=location:\\\\attacker\\share"},
            {"type": "url", "name": "Msdt", "url": "ms-msdt:/id PCWDiagnostic"},
            {"type": "url", "name": "File", "url": "file:///C:/Windows/System32/calc.exe"},
            {"type": "url", "name": "Web", "url": "https://web.example/"},
            {"type": "url", "name": "Clip", "url": "https://x.test/?c={clipboard}"},
            {"type": "folder", "name": "Refused", "children": [{"type": "url", "name": "Shell", "url": "shell:startup"}]}
        ]}}}"#;
        write(&dir.join("Bookmarks"), tree);
        let (_, items) = copy_items(&chrome_source(&dir), "", 1).unwrap();
        assert_eq!(
            Value::from(items),
            json!([{"title": "Web", "url": "https://web.example/"},
                {"title": "Clip", "url": "https://x.test/?c=%7Bclipboard%7D"},
                {"title": "Refused", "folder": "bar/Refused", "items": []}])
        );
    }
}
