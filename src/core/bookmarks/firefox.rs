// Firefox: the profiles in profiles.ini and a profile's bookmarks in places.sqlite, read from a copy because Firefox keeps
// the database locked while it runs.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use rusqlite::{Connection, OpenFlags};

use super::{bookmarklet, Error, Item, Profile, Root, Tree};
use crate::brand::SCRATCH_PREFIX;

// The database and its write-ahead log (bookmarks written since the last checkpoint live only there)
pub(super) const FILES: [&str; 2] = ["places.sqlite", "places.sqlite-wal"];

// Corrupt parent links can't recurse forever
const MAX_DEPTH: usize = 64;

// profiles.ini's [Profile…] sections that hold a places.sqlite, in the file's order. The default: the first [Install…]
// section's Default= (the profile this Firefox install starts), else the profile marked Default=1.
pub(super) fn profiles(dir: &Path) -> Vec<Profile> {
    let Ok(text) = std::fs::read_to_string(dir.join("profiles.ini")) else { return Vec::new() };
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((name.to_string(), Vec::new()));
        } else if let (Some((k, v)), Some(s)) = (line.split_once('='), sections.last_mut()) {
            s.1.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let get = |kv: &[(String, String)], key: &str| kv.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.clone());
    let same = |a: &str, b: &str| a.replace('\\', "/").eq_ignore_ascii_case(&b.replace('\\', "/"));
    let install = sections.iter().find(|(s, _)| s.starts_with("Install")).and_then(|(_, kv)| get(kv, "Default"));
    sections
        .iter()
        .filter(|(s, _)| s.starts_with("Profile"))
        .filter_map(|(_, kv)| {
            let path = get(kv, "Path").filter(|p| !p.is_empty())?;
            let relative = match get(kv, "IsRelative") {
                Some(r) => r == "1",
                None => !Path::new(&path).is_absolute(),
            };
            let at = if relative { path.split(['/', '\\']).filter(|s| !s.is_empty()).fold(dir.to_path_buf(), |d, s| d.join(s)) } else { PathBuf::from(&path) };
            if !at.join(FILES[0]).is_file() {
                return None;
            }
            let last_used = match &install {
                Some(d) => same(d, &path),
                None => get(kv, "Default").as_deref() == Some("1"),
            };
            Some(Profile { profile: get(kv, "Name").unwrap_or_default(), label: get(kv, "Name").unwrap_or_default(), dir: at, last_used })
        })
        .collect()
}

// A fresh folder in %TEMP% for a copy ("rondell-<kind>-…"), removed with everything in it when dropped (an error return too)
pub(super) struct Scratch(pub(super) PathBuf);

impl Scratch {
    pub(super) fn new(kind: &str) -> Result<Scratch, Error> {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("{SCRATCH_PREFIX}{kind}-{}-{n}-{nanos}", std::process::id()));
        std::fs::create_dir(&dir).map_err(err)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// The kinds of Scratch there are (places.sqlite's copy here, favicons.rs's)
const KINDS: [&str; 2] = ["places", "favicons"];

// Scratch folders in `temp` at least `age` old (an ended Rondell's: a crash skips Drop) go; only folders named as
// Scratch names them ("rondell-<kind>-<process id>-…"), never through a link
pub(super) fn sweep(temp: &Path, age: std::time::Duration) {
    let Ok(dir) = std::fs::read_dir(temp) else { return };
    for e in dir.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let ours = KINDS.iter().any(|k| {
            name.strip_prefix(SCRATCH_PREFIX)
                .and_then(|n| n.strip_prefix(k))
                .and_then(|n| n.strip_prefix('-'))
                .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        });
        let folder = e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink());
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d >= age);
        if ours && folder && old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

pub(super) fn err(e: impl std::fmt::Display) -> Error {
    Error::Read(e.to_string())
}

// File::open shares read, write and delete, so a file Firefox has open copies where CopyFile's narrower share can fail
pub(super) fn copy(from: &Path, to: &Path) -> Result<(), Error> {
    let mut src = std::fs::File::open(from).map_err(err)?;
    let mut dst = std::fs::File::create(to).map_err(err)?;
    std::io::copy(&mut src, &mut dst).map_err(err)?;
    Ok(())
}

struct Row {
    id: i64,
    kind: i64,
    title: Option<String>,
    url: Option<String>,
}

pub(super) fn read(dir: &Path) -> Result<Tree, Error> {
    let p = crate::perf::span("bookmarks.ff.copy");
    let scratch = Scratch::new("places")?;
    copy(&dir.join(FILES[0]), &scratch.0.join(FILES[0]))?;
    if dir.join(FILES[1]).is_file() {
        copy(&dir.join(FILES[1]), &scratch.0.join(FILES[1]))?;
    }
    drop(p);
    let p = crate::perf::span("bookmarks.ff.sqlite");
    let c = Connection::open_with_flags(scratch.0.join(FILES[0]), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(err)?;
    let mut roots: HashMap<String, i64> = HashMap::new();
    let mut children: HashMap<i64, Vec<Row>> = HashMap::new();
    {
        let mut q = c
            .prepare("SELECT b.id, b.type, b.parent, b.title, p.url, b.guid FROM moz_bookmarks b LEFT JOIN moz_places p ON p.id = b.fk ORDER BY b.parent, b.position, b.id")
            .map_err(err)?;
        let mut rows = q.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let id: i64 = r.get(0).map_err(err)?;
            if let Some(guid) = r.get::<_, Option<String>>(5).map_err(err)? {
                roots.insert(guid, id);
            }
            let row = Row { id, kind: r.get(1).map_err(err)?, title: r.get(3).map_err(err)?, url: r.get(4).map_err(err)? };
            children.entry(r.get(2).map_err(err)?).or_default().push(row);
        }
    }
    drop(p);
    let _p = crate::perf::span("bookmarks.ff.parse");
    let keys = [(Root::Bar, "toolbar_____"), (Root::Menu, "menu________"), (Root::Other, "unfiled_____"), (Root::Mobile, "mobile______")];
    Ok(Tree { roots: keys.into_iter().filter_map(|(r, g)| Some((r, items(&children, *roots.get(g)?, 0)))).collect() })
}

// A folder's bookmarks (type 1) and folders (type 2) by position; separators (3), smart folders (place:) and bookmarklets
// are left out. A bookmark without a title shows its url.
fn items(children: &HashMap<i64, Vec<Row>>, parent: i64, depth: usize) -> Vec<Item> {
    if depth > MAX_DEPTH {
        return Vec::new();
    }
    children
        .get(&parent)
        .into_iter()
        .flatten()
        .filter_map(|r| match r.kind {
            1 => {
                let url = r.url.as_deref()?;
                let place = url.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("place:"));
                (!place && !bookmarklet(url))
                    .then(|| Item::Page { title: r.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| url.to_string()), url: url.to_string() })
            }
            2 => Some(Item::Folder { title: r.title.clone().unwrap_or_default(), items: items(children, r.id, depth + 1) }),
            _ => None,
        })
        .collect()
}
