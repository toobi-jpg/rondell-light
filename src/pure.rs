// Decisions without Windows calls, so that plain unit tests cover them
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::brand;

// --- The app's folder (paths.rs) ---

// Where Rondell.defaults.json may be, for an exe at `exe`: next to it, or the repository when it runs from
// <root>\target\release (or debug, or fast). Never any other ancestor: a folder planted above a copied exe isn't
// served.
pub fn root_candidates(exe: &Path) -> Vec<PathBuf> {
    let Some(dir) = exe.parent() else { return Vec::new() };
    let mut out = vec![dir.to_path_buf()];
    let name = |p: &Path, want: &[&str]| p.file_name().is_some_and(|n| want.iter().any(|w| n.to_string_lossy().eq_ignore_ascii_case(w)));
    if name(dir, &["release", "debug", "fast"]) {
        if let Some(root) = dir.parent().filter(|t| name(t, &["target"])).and_then(Path::parent) {
            out.push(root.to_path_buf());
        }
    }
    out
}

// --- Ticker (app.rs) ---

pub const FAST: Duration = Duration::from_millis(8);
// A settled ring rests this long at most: the mouse hook's wake brings FAST back, this only covers a wake missed
pub const REST: Duration = Duration::from_millis(250);
// Still ticks in a row before it rests (one still tick can fall between two moves)
pub const CALM_TICKS: u8 = 3;

// How long until the next tick: FAST while something follows the cursor, unless it rests (then as if not fast, but at
// most REST), else until the nearest deadline (never sooner than FAST), None = nothing left to do
pub fn next_tick(now: Instant, fast: bool, resting: bool, deadlines: impl IntoIterator<Item = Instant>) -> Option<Duration> {
    if fast && !resting {
        return Some(FAST);
    }
    let next = deadlines.into_iter().min().map(|t| t.saturating_duration_since(now).max(FAST));
    if fast {
        return Some(next.map_or(REST, |d| d.min(REST)));
    }
    next
}

// Counts still ticks: true once CALM_TICKS have come in a row; one that isn't starts it over
#[derive(Default)]
pub struct Calm(u8);

impl Calm {
    pub fn step(&mut self, still: bool) -> bool {
        self.0 = if still { self.0.saturating_add(1) } else { 0 };
        self.0 >= CALM_TICKS
    }
}

// The glass layers comp.rs leaves out (RONDELL_GLASS_OFF, to put the compositor's GPU cost on each): a comma list, only
// test builds honour it
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct GlassParts {
    off: u16,
}

const GLASS_OFF: [&str; 8] = ["backdrop", "tint", "sat", "sheen", "rim", "border", "shadow", "bend"];

impl GlassParts {
    pub fn parse(off: Option<&str>, install: bool) -> Self {
        if install {
            return Self::default();
        }
        let off = off.unwrap_or("").split(',').filter_map(|n| GLASS_OFF.iter().position(|k| *k == n.trim())).fold(0, |b, i| b | 1 << i);
        GlassParts { off }
    }

    pub fn off(self, part: &str) -> bool {
        GLASS_OFF.iter().position(|k| *k == part).is_some_and(|i| self.off & 1 << i != 0)
    }
}

// Which drop shadow a shape shows (comp.rs): a resting pill its baked image, which costs the compositor no blur; a pill
// bent out of its rounded rect or changing size, a panel, or a pill whose image isn't there the live one, which follows
// the outline exactly
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShadowWay {
    None,
    Live,
    Baked,
}

pub fn shadow_way(pill: bool, shadow: bool, bent: bool, sizing: bool, baked: bool) -> ShadowWay {
    match () {
        _ if !shadow => ShadowWay::None,
        _ if pill && baked && !bent && !sizing => ShadowWay::Baked,
        _ => ShadowWay::Live,
    }
}

// The prompt bar ticks fast only while it moves: the mic held (its release is polled), a drop on its way, or until
// `settle` (a moment after a message: typing, results, chips and focus changes resize or close it)
pub fn bar_moving(now: Instant, mic_held: bool, drop_wait: bool, settle: Option<Instant>) -> bool {
    mic_held || drop_wait || settle.is_some_and(|t| now < t)
}

// When a "N s" counter that started at `since` next shows a new number
pub fn next_second(since: Instant, now: Instant) -> Instant {
    let whole = now.saturating_duration_since(since).as_secs() + 1;
    since + Duration::from_secs(whole)
}

// --- Geometry (screen px) ---

// x, y for a w x h box kept inside the work area (left, top, right, bottom); a box larger than the area keeps
// its top-left corner inside
pub fn clamp_into(x: f32, y: f32, w: f32, h: f32, work: (i32, i32, i32, i32)) -> (f32, f32) {
    let (l, t, r, b) = (work.0 as f32, work.1 as f32, work.2 as f32, work.3 as f32);
    (x.min(r - w).max(l), y.min(b - h).max(t))
}

// A box centred on (cx, cy), w x h logical px at `scale`: (left, top, right, bottom)
pub fn centered_box(cx: i32, cy: i32, w: f32, h: f32, scale: f32) -> (i32, i32, i32, i32) {
    let (w, h) = ((w * scale).round() as i32, (h * scale).round() as i32);
    (cx - w / 2, cy - h / 2, cx - w / 2 + w, cy - h / 2 + h)
}

// The ring's pie-menu pick: the pill (by its centre) nearest the cursor's direction from the ring's centre `c`; none
// within `dead` of it. `c` is where the ring sits once kept inside the screen, not where it was opened (app.rs moves the
// cursor there).
pub fn pie_pick(c: (f32, f32), cursor: (f32, f32), dead: f32, pills: &[(f32, f32)]) -> Option<usize> {
    let (dx, dy) = (cursor.0 - c.0, cursor.1 - c.1);
    if dx.hypot(dy) < dead {
        return None;
    }
    let angle = dy.atan2(dx);
    let off = |&(x, y): &(f32, f32)| {
        let d = ((y - c.1).atan2(x - c.0) - angle).abs() % std::f32::consts::TAU;
        if d > std::f32::consts::PI {
            std::f32::consts::TAU - d
        } else {
            d
        }
    };
    (0..pills.len()).min_by(|&a, &b| off(&pills[a]).total_cmp(&off(&pills[b])))
}

// --- Find files' rows under the prompt bar (app.rs) ---

// The picked row after a key ("up", "down", "pgup", "pgdn", "home", "end"; `page` rows to a page), kept in the list
pub fn list_move(picked: usize, len: usize, key: &str, page: usize) -> usize {
    let last = len.saturating_sub(1);
    let page = page.max(1);
    match key {
        "up" => picked.saturating_sub(1),
        "down" => picked + 1,
        "pgup" => picked.saturating_sub(page),
        "pgdn" => picked + page,
        "home" => 0,
        "end" => last,
        _ => picked,
    }
    .min(last)
}

// How far the list scrolls (from the top) so a row at `top`, `h` tall, shows whole in a `view` tall window: as little
// as it takes
pub fn scroll_into(top: f32, h: f32, view: f32, scroll: f32) -> f32 {
    if top < scroll {
        top
    } else if top + h > scroll + view {
        top + h - view
    } else {
        scroll
    }
}

// A list with its first order.len() items in that order (the reranker's: a permutation of 0..order.len()), the rest
// after them as they were; None: order isn't such a permutation, or is longer than the list
pub fn reorder_head<T: Clone>(items: &[T], order: &[usize]) -> Option<Vec<T>> {
    let n = order.len();
    if n > items.len() {
        return None;
    }
    let mut seen = vec![false; n];
    for &i in order {
        if i >= n || std::mem::replace(&mut seen[i], true) {
            return None;
        }
    }
    Some(order.iter().map(|&i| items[i].clone()).chain(items[n..].iter().cloned()).collect())
}

// Who has the foreground: the overlay's windows, nobody (or an invisible window: the menu helper's owner, which a shell
// extension may keep up after the menu), or another visible window (another program's; Settings, a panel)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Front {
    Overlay,
    Nobody,
    Other,
}

impl Front {
    // The foreground window's: none, the overlay's, visible
    pub fn of(none: bool, overlay: bool, visible: bool) -> Front {
        match (none, overlay, visible) {
            (false, true, _) => Front::Overlay,
            (false, false, true) => Front::Other,
            _ => Front::Nobody,
        }
    }
}

// Whether the foreground goes back to the window before the bar (app.rs give_back_front): only with nothing of the
// overlay up (`up`: a bar, ring, status pill or one fading), from the overlay (Windows hands it over as a row act's menu
// or dialog closes after the bar did) or from nobody; never from a window the user went to
pub fn front_back(front: Front, up: bool) -> bool {
    !up && front != Front::Other
}

// --- Find files' icons (core/files/thumbs.rs) ---

// Physical px for `logical` px on a monitor at `scale`, rounded up (the 32 px tile at 150 % is 48); a float's last bit
// never adds a px
pub fn physical_px(logical: f32, scale: f32) -> u32 {
    (logical * scale - 0.01).ceil().max(1.0) as u32
}

// Types whose icon is each file's own and comes from inside the file (a program's, an icon file's); the rest share
// their type's. Never a type whose icon names another file or place (.lnk, .url, .scf, .library-ms, .appref-ms, .msc):
// that could be a share on another PC, which Windows would contact with the user's credentials.
pub fn icon_per_file(ext: &str) -> bool {
    matches!(ext, "exe" | "scr" | "cpl" | "ico" | "cur" | "ani")
}

// Types whose icon or thumbnail names another file or place (shortcuts, links, library and search descriptions, themes:
// their thumbnail reads the wallpaper and brand image paths they name): never asked for their own image
pub fn points_elsewhere(ext: &str) -> bool {
    matches!(
        ext,
        "lnk" | "url" | "website" | "scf" | "library-ms" | "search-ms" | "searchconnector-ms" | "appref-ms" | "msc" | "theme" | "themepack" | "deskthemepack"
    )
}

// A network path (\\server\share\…, \\?\UNC\…), or any other \\?\, \\.\ or \??\ path that isn't a drive letter's or a
// volume GUID's (\\?\GLOBALROOT\Device\Mup\… is a share too): taken as remote, never looked at unasked
pub fn unc_path(path: &str) -> bool {
    let p = path.replace('/', "\\");
    match p.strip_prefix(r"\\?\").or_else(|| p.strip_prefix(r"\\.\")).or_else(|| p.strip_prefix(r"\??\")) {
        Some(rest) => drive_root(rest).is_none() && !rest.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("Volume{")),
        None => p.starts_with(r"\\"),
    }
}

// "C:\…" (or "\\?\C:\…") → "C:\", for GetDriveType; None for anything else
pub fn drive_root(path: &str) -> Option<String> {
    let p = path.strip_prefix(r"\\?\").unwrap_or(path);
    let b = p.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| format!("{}:\\", &p[..1]))
}

// Only its type's icon, never a thumbnail or its own icon, for a file Windows may have to fetch to make one: on a
// network share, a cloud placeholder (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, RECALL_ON_OPEN), an offline file (OFFLINE),
// a link or other reparse point (REPARSE_POINT: the shell would follow it anywhere) unless it's a cloud provider's
// file that's here (`cloud`: its reparse tag), or one whose attributes couldn't be read (None; a mapped network drive
// is the caller's GetDriveType check)
pub fn icon_type_only(path: &str, attrs: Option<u32>, cloud: bool) -> bool {
    const FETCHED: u32 = 0x40_0000 | 0x4_0000 | 0x1000;
    const REPARSE: u32 = 0x400;
    unc_path(path) || attrs.is_none_or(|a| a & FETCHED != 0 || (a & REPARSE != 0 && !cloud))
}

// How many icon workers to start: enough that `want` aren't stuck (busy on one file past the limit: a hung shell
// extension), never more than `cap` alive in all
pub fn workers_to_start(alive: usize, stuck: usize, want: usize, cap: usize) -> usize {
    want.saturating_sub(alive.saturating_sub(stuck)).min(cap.saturating_sub(alive))
}

// What an icon is kept under: its type's (extension, px) for most files; a thumbnail's or an own icon's under the file
// (its path in any case, its write time and size, so a changed file is made again, and px)
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconKey {
    Type(String, u32),
    File(String, u64, u64, u32),
}

pub fn icon_key(path: &str, ext: &str, modified: u64, size: u64, px: u32, own: bool) -> IconKey {
    if own {
        IconKey::File(path.to_lowercase(), modified, size, px)
    } else {
        IconKey::Type(ext.to_lowercase(), px)
    }
}

// The shell's 32-bit BGRA as premultiplied RGBA, in place. GetImage's bitmaps are premultiplied; one with no alpha at
// all is opaque (some thumbnails come so), one with a colour above its alpha is straight and gets premultiplied.
pub fn shell_pixels(px: &mut [u8]) {
    let opaque = px.chunks_exact(4).all(|p| p[3] == 0);
    let straight = !opaque && px.chunks_exact(4).any(|p| p[0].max(p[1]).max(p[2]) > p[3]);
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
        if opaque {
            p[3] = 255;
        } else if straight {
            for c in 0..3 {
                p[c] = ((p[c] as u32 * p[3] as u32 + 127) / 255) as u8;
            }
        }
    }
}

// A premultiplied RGBA image (w x h) in a `side` px box: its middle square when `crop` (a thumbnail fills its tile),
// else all of it (an icon keeps its shape); made smaller by averaging, never larger. (pixels, w, h)
pub fn fit_box(rgba: &[u8], w: u32, h: u32, side: u32, crop: bool) -> (Vec<u8>, u32, u32) {
    let (sx, sy, sw, sh) = if crop {
        let s = w.min(h);
        ((w - s) / 2, (h - s) / 2, s, s)
    } else {
        (0, 0, w, h)
    };
    let k = (side as f32 / sw.max(sh) as f32).min(1.0);
    let (ow, oh) = (((sw as f32 * k).round() as u32).max(1), ((sh as f32 * k).round() as u32).max(1));
    // The source pixels under output pixel o of n, of a src-long side
    let span = |o: u32, n: u32, src: u32| {
        let a = o * src / n;
        (a, ((o + 1) * src).div_ceil(n).clamp(a + 1, src))
    };
    let mut out = vec![0u8; (ow * oh * 4) as usize];
    for oy in 0..oh {
        let (y0, y1) = span(oy, oh, sh);
        for ox in 0..ow {
            let (x0, x1) = span(ox, ow, sw);
            let mut sum = [0u32; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (((sy + y) * w + sx + x) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += rgba[i + c] as u32;
                    }
                }
            }
            let n = (y1 - y0) * (x1 - x0);
            let o = ((oy * ow + ox) * 4) as usize;
            for c in 0..4 {
                out[o + c] = ((sum[c] + n / 2) / n) as u8;
            }
        }
    }
    (out, ow, oh)
}

// A premultiplied RGBA image's corners cut round (radius px): the software renderer can't clip an image to a rounded
// rect (attach.rs's thumbnails do the same)
pub fn round_corners(rgba: &mut [u8], w: u32, h: u32, r: f32) {
    for (n, p) in rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((n as u32 % w) as f32 + 0.5, (n as u32 / w) as f32 + 0.5);
        let (dx, dy) = ((r - x).max(x - (w as f32 - r)), (r - y).max(y - (h as f32 - r)));
        if dx > 0.0 && dy > 0.0 {
            let cover = (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
            for c in p.iter_mut() {
                *c = (*c as f32 * cover).round() as u8;
            }
        }
    }
}

// --- Pasted bitmaps (attach.rs) ---

pub use brand::PASTE_PREFIX;

pub fn is_paste_name(name: &str) -> bool {
    name.strip_prefix(PASTE_PREFIX).and_then(|r| r.strip_suffix(".png")).is_some_and(|ms| !ms.is_empty() && ms.bytes().all(|b| b.is_ascii_digit()))
}

// --- Settings file (store.rs) ---

// A settings file serde_json refuses, made strict (it may be edited by hand): raw control characters
// in strings escaped, an unknown escape ("\x") kept as its character, // and /* */ comments and trailing commas
// dropped. None: nothing to fix (the file is broken in another way).
pub fn lenient_json(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_str = false;
    let mut fixed = false;
    while let Some(c) = chars.next() {
        if in_str {
            match c {
                '"' => {
                    in_str = false;
                    out.push(c);
                }
                '\\' => match chars.next() {
                    Some(e @ ('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u')) => {
                        out.push('\\');
                        out.push(e);
                    }
                    Some(e) => {
                        fixed = true;
                        if e < ' ' {
                            out.push_str(&format!("\\u{:04x}", e as u32));
                        } else {
                            out.push(e);
                        }
                    }
                    None => out.push('\\'),
                },
                c if c < ' ' => {
                    fixed = true;
                    out.push_str(&format!("\\u{:04x}", c as u32));
                }
                c => out.push(c),
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                fixed = true;
                while chars.peek().is_some_and(|&n| n != '\n') {
                    chars.next();
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                fixed = true;
                chars.next();
                let mut prev = ' ';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
            }
            c => out.push(c),
        }
    }
    // Trailing commas, now that no comment sits between a comma and its bracket
    let mut strict = String::with_capacity(out.len());
    let (mut in_str, mut escaped) = (false, false);
    for (i, c) in out.char_indices() {
        if in_str {
            in_str = escaped || c != '"';
            escaped = !escaped && c == '\\';
        } else if c == '"' {
            in_str = true;
        } else if c == ',' && out[i + 1..].trim_start().starts_with([']', '}']) {
            fixed = true;
            continue;
        }
        strict.push(c);
    }
    fixed.then_some(strict)
}

// --- HTTP (http.rs) ---

#[derive(Debug, PartialEq)]
pub struct Url<'a> {
    pub secure: bool,
    pub host: &'a str,
    pub port: u16,
    pub path: &'a str, // with the query; "/" when the URL has none
}

// http(s)://host[:port][/path]; no user info, no IPv6 literals (no provider needs them)
pub fn split_url(url: &str) -> Option<Url<'_>> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") { (true, r) } else { (false, url.strip_prefix("http://")?) };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let path = path.split('#').next().unwrap_or("");
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok().filter(|p| *p > 0)?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    let host_ok = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    if !host_ok || path.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    Some(Url { secure, host, port, path: if path.is_empty() { "/" } else { path } })
}

// A local model server's base URL as Rondell keeps it (settings/base.js normLocalBase does the same): this PC only, as
// 127.0.0.1 (localhost tries ::1 first, which costs seconds per request), no trailing slash, "/v1" when it names no
// path (Ollama, LM Studio and llama.cpp serve the OpenAI API there). None: not an address on this PC.
pub fn local_base(url: &str) -> Option<String> {
    let url = url.trim();
    // On the raw text: split_url drops a fragment, which settings/base.js would refuse (the two must agree)
    if url.contains(['?', '#']) {
        return None;
    }
    let scheme = ["http://", "https://"].into_iter().find(|s| url.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)));
    let url = match scheme {
        Some(s) => format!("{s}{}", &url[s.len()..]),
        None => format!("http://{url}"),
    };
    let u = split_url(&url)?;
    if !(u.host == "127.0.0.1" || u.host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let path = match u.path.trim_end_matches('/') {
        "" => "/v1",
        p => p,
    };
    let (scheme, default_port) = if u.secure { ("https", 443) } else { ("http", 80) };
    let port = if u.port == default_port { String::new() } else { format!(":{}", u.port) };
    Some(format!("{scheme}://127.0.0.1{port}{path}"))
}

// Statuses worth asking again (the provider is busy or hiccuped)
pub fn retryable_status(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504 | 529)
}

// Headerless little-endian PCM as a WAV file
pub fn wav_of(pcm: &[u8], rate: u32, channels: u16, bits: u16) -> Vec<u8> {
    let (block, len) = (channels * bits / 8, pcm.len() as u32);
    let mut w = Vec::with_capacity(44 + pcm.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&channels.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * block as u32).to_le_bytes());
    w.extend_from_slice(&block.to_le_bytes());
    w.extend_from_slice(&bits.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&len.to_le_bytes());
    w.extend_from_slice(pcm);
    w
}

// A long call's repeat of its busy text (generate::Ticker) shows on a free status pill or its own pill's text, never over a
// question (any text would end it) or another's notice. status: whether it asks, and whose text it shows
pub fn tick_shows(status: Option<(bool, &str)>, pill: &str) -> bool {
    status.is_none_or(|(asks, said)| !asks && said == pill)
}

// A retry-after header's whole seconds; an HTTP date or anything else: None (the usual wait applies)
pub fn retry_after(value: &str) -> Option<u64> {
    let digits: String = value.trim().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

// How long to wait before attempt `attempt + 1`: what the provider asked for (0 = at once) up to 30 s, else 2 s, then 8 s
pub fn retry_wait(attempt: u32, retry_after: Option<u64>) -> Duration {
    match retry_after {
        Some(s) => Duration::from_secs(s.min(30)),
        None => Duration::from_secs(if attempt == 0 { 2 } else { 8 }),
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct SseEvent {
    pub event: String, // the event: field ("" when the stream names none)
    pub data: String,  // data: lines joined with \n
}

// Server-sent events from body chunks cut anywhere (also inside a UTF-8 character):
// lines end at \n (one \r before it dropped), an empty line ends an event, ":" lines are comments, only event and data
// count, one space after the colon is dropped; events without data are skipped
#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    event: String,
    data: Vec<String>,
}

impl SseParser {
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(n) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=n).collect();
            let line = String::from_utf8_lossy(&line[..n]);
            self.line(line.strip_suffix('\r').unwrap_or(&line), &mut out);
        }
        out
    }

    // The body ended: a last line without \n and an event without its empty line still count
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if !self.buf.is_empty() {
            let rest = std::mem::take(&mut self.buf);
            let line = String::from_utf8_lossy(&rest);
            self.line(line.strip_suffix('\r').unwrap_or(&line), &mut out);
        }
        self.line("", &mut out);
        out
    }

    fn line(&mut self, line: &str, out: &mut Vec<SseEvent>) {
        if line.is_empty() {
            let event = std::mem::take(&mut self.event);
            let data = std::mem::take(&mut self.data).join("\n");
            if !data.is_empty() {
                out.push(SseEvent { event, data });
            }
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.event = value.to_string(),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
    }
}

// --- Chat panel: a click outside closes it (answer.rs) ---

// The browser a link opened in takes the foreground a moment later (seconds when it has to start): that is no click outside
pub const LINK_GRACE: Duration = Duration::from_millis(3000);

// Where the foreground went (EVENT_SYSTEM_FOREGROUND)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fg {
    // One of the panel's windows, or a window it owns (a dialog); click: a mouse button is down, so the user
    // activated it, not Windows picking the next window after another one closed
    Panel { click: bool },
    // Another Rondell window: the prompt bar (a hotkey opened it), Settings, their file pickers
    Own,
    // Anything else: the user clicked outside, or switched away
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outside {
    pub enabled: bool,                // not panel.pinned (the header's pin)
    pub open: bool,                   // the panel is up and not closing
    pub engaged: bool,                // the user has clicked in it (page, composer, header) since it opened
    pub moving: bool,                 // its header is held (drag) or an edge is being dragged (resize)
    pub since_link: Option<Duration>, // since the page last opened a link outside (cleared once used up)
}

#[derive(Debug, PartialEq)]
pub enum OutsideAct {
    Keep,
    Engage,
    // Back to how the panel opened: it stays until it's clicked again (a link's browser came up, the prompt bar opened)
    Disengage,
    Close,
}

// The panel opens without taking the focus and stays open while the user works elsewhere; once they have clicked
// in it, the foreground leaving for any other program closes it
pub fn on_foreground(s: &Outside, fg: Fg) -> OutsideAct {
    if !s.open {
        return OutsideAct::Keep;
    }
    match fg {
        Fg::Panel { click: true } if !s.engaged => OutsideAct::Engage,
        Fg::Panel { .. } => OutsideAct::Keep,
        Fg::Own if s.engaged => OutsideAct::Disengage,
        Fg::Own => OutsideAct::Keep,
        Fg::Other if !s.engaged || !s.enabled || s.moving => OutsideAct::Keep,
        Fg::Other if s.since_link.is_some_and(|d| d < LINK_GRACE) => OutsideAct::Disengage,
        Fg::Other => OutsideAct::Close,
    }
}

// panel.font as a font family's name could be (store.rs normalize, fonts.rs); which one exists is fonts::valid's
pub fn font_name_ok(s: &str) -> bool {
    // an unfilled template mark (`__QS_FONT__`) is no name, as base.js fontName
    !s.trim().is_empty() && s.chars().count() <= 100 && !s.chars().any(char::is_control) && !s.trim().starts_with("__QS_")
}

// A value for a template's attribute (answer page marks): letters, digits, space and `-` stay, the rest is `&#xHH;`,
// so no quote, tag or `__QS_DATA__` can come of it
pub fn attr_escape(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == ' ' || c == '-' { c.to_string() } else { format!("&#x{:X};", c as u32) }).collect()
}

// How long the panel's glass takes to its new size (answer.rs page_height, comp.rs grow): the first show grows it from the
// header over 560 ms, a later height glides over 420 ms (qs-page.js uncovers the page on that curve), a resize or a move
// jumps (the header and the page window can only jump). Reduced motion (store::reduced_motion, N12): always at once.
pub fn panel_grow_ms(first: bool, jumps: bool, reduced: bool) -> u32 {
    match (reduced, first, jumps) {
        (true, ..) => 0,
        (false, true, _) => 560,
        (false, false, true) => 0,
        (false, false, false) => 420,
    }
}

// --- Notes (notes.rs): the sticky note and its list ---

#[derive(Clone, Debug, PartialEq)]
pub enum NoteBlock {
    Text(String),
    Quote { text: String, src: String },
    File(String), // a NoteFile's id
}

// A file in a note: a shortcut to one on disk, or a saved copy of pasted pixels
#[derive(Clone, Debug, PartialEq)]
pub struct NoteFile {
    pub id: String, // 16 lowercase hex, like a note's
    pub name: String,
    pub src: FileSrc,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FileSrc {
    // vol: its volume's GUID path (\\?\Volume{…}\), rel: the path below it, fid: the 128-bit file id as hex; all empty for
    // a network path. They find it again once it moved (notes_files::refind).
    Ref { path: String, vol: String, rel: String, fid: String, dir: bool },
    Copy { blob: String, bytes: u64, w: u32, h: u32 }, // blob: its file name in notes-files (blob_ok)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: String,   // 16 lowercase hex (note_id_ok)
    pub created: u64, // ms since 1970
    pub updated: u64,
    pub blocks: Vec<NoteBlock>,
    pub files: Vec<NoteFile>, // only those its blocks name
}

const NOTE_TITLE_MAX: usize = 200; // chars: the page ellipses it anyway

impl Note {
    // No quote or file, and its text is only whitespace
    pub fn is_empty(&self) -> bool {
        self.blocks.iter().all(|b| matches!(b, NoteBlock::Text(t) if t.trim().is_empty()))
    }

    // Its first non-empty line, of a text or a quote, trimmed; without one, its first file's name
    pub fn title(&self) -> String {
        let line = self.blocks.iter().flat_map(|b| match b {
            NoteBlock::Text(t) | NoteBlock::Quote { text: t, .. } => t.lines(),
            NoteBlock::File(_) => "".lines(),
        });
        let file = || {
            let id = self.blocks.iter().find_map(|b| if let NoteBlock::File(id) = b { Some(id) } else { None })?;
            self.files.iter().find(|f| &f.id == id).map(|f| f.name.as_str())
        };
        let title = line.map(str::trim).find(|l| !l.is_empty()).or_else(file).unwrap_or_default();
        title.chars().take(NOTE_TITLE_MAX).collect()
    }

    // A note step's addition at its end (blocks, and the files they name): the empty lines it ends with go first, as the
    // page's go before a quote
    pub fn add(&mut self, blocks: Vec<NoteBlock>, files: Vec<NoteFile>) {
        if let Some(NoteBlock::Text(t)) = self.blocks.last_mut() {
            t.truncate(t.trim_end().len());
            if t.is_empty() {
                self.blocks.pop();
            }
        }
        self.blocks.extend(blocks);
        self.files.extend(files);
    }
}

pub fn note_id_ok(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// All notes, newest `updated` first, and the one the note window shows. Only the current note may be empty: one left
// empty is removed (leave).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notes {
    pub current: String,
    pub notes: Vec<Note>,
    // Files sent to the page (a drop, a paste) that no save has named yet, and rows a save removed: a save may name them,
    // in any note (a save already on its way when they were attached doesn't drop them; Undo brings a row back). Kept
    // for the session, since the page may hold any of them; never written.
    pub pending: Vec<NoteFile>,
}

impl Notes {
    // (id, title) of each note, in order
    pub fn list(&self) -> Vec<(String, String)> {
        self.notes.iter().map(|n| (n.id.clone(), n.title())).collect()
    }

    pub fn current(&self) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == self.current)
    }

    pub fn sort(&mut self) {
        self.notes.sort_by_key(|n| std::cmp::Reverse(n.updated)); // stable: equal times keep their order
    }

    // Opening the note window: the current note, or a new empty one (`id`) when there's none
    pub fn open(&mut self, id: String, now: u64) {
        if self.current().is_none() {
            self.notes.insert(0, Note { id: id.clone(), created: now, updated: now, blocks: Vec::new(), files: Vec::new() });
            self.current = id;
        }
    }

    // Leaving the current note (closing, another note, a new one): an empty one goes. true: it was removed.
    pub fn leave(&mut self) -> bool {
        let before = self.notes.len();
        let current = std::mem::take(&mut self.current);
        self.notes.retain(|n| n.id != current || !n.is_empty());
        if self.notes.len() < before {
            return true;
        }
        self.current = current;
        false
    }

    pub fn new_note(&mut self, id: String, now: u64) {
        self.leave();
        self.current.clear();
        self.open(id, now);
    }

    // false: no such note (the current one stays)
    pub fn select(&mut self, id: &str) -> bool {
        if id == self.current {
            return self.current().is_some();
        }
        if !self.notes.iter().any(|n| n.id == id) {
            return false;
        }
        self.leave();
        self.current = id.to_string();
        true
    }

    // The page saved a note: it becomes the newest. A note left empty and removed meanwhile (the page's last save comes
    // after the close) comes back when the save has content. None: nothing changed; Some(true): the list (titles,
    // order) changed too.
    pub fn save(&mut self, id: &str, blocks: Vec<NoteBlock>, now: u64) -> Option<bool> {
        if !note_id_ok(id) {
            return None;
        }
        let before = self.list();
        // A file block names one of the note's files, one just attached or removed (pending), or another note's (a row
        // cut or copied there: this note gets its own record of it, a copy's blob is shared); one naming any other id is
        // dropped. The note keeps only the files its blocks name (the rest wait in pending: Undo may bring a row back).
        let mut files: Vec<NoteFile> = Vec::new();
        let blocks: Vec<NoteBlock> = {
            let had = self.notes.iter().find(|n| n.id == id).map(|n| n.files.as_slice()).unwrap_or_default();
            let others = self.notes.iter().filter(|n| n.id != id).flat_map(|n| &n.files);
            let known: Vec<&NoteFile> = had.iter().chain(&self.pending).chain(others).collect();
            blocks
                .into_iter()
                .filter(|b| {
                    let NoteBlock::File(fid) = b else { return true };
                    let Some(&f) = known.iter().find(|f| &f.id == fid) else { return false };
                    if !files.iter().any(|g| g.id == f.id) {
                        files.push(f.clone());
                    }
                    true
                })
                .collect()
        };
        self.pending.retain(|p| !files.iter().any(|f| f.id == p.id));
        match self.notes.iter_mut().find(|n| n.id == id) {
            Some(n) if n.blocks == blocks => return None,
            Some(n) => {
                let removed: Vec<NoteFile> = n.files.drain(..).filter(|f| !files.iter().any(|g| g.id == f.id)).collect();
                n.blocks = blocks;
                n.files = files;
                n.updated = now;
                self.attach(removed);
            }
            None => {
                let note = Note { id: id.to_string(), created: now, updated: now, blocks, files };
                if note.is_empty() {
                    return None;
                }
                self.notes.push(note);
                if self.current().is_none() {
                    self.current = id.to_string();
                }
            }
        }
        self.sort();
        Some(self.list() != before)
    }

    // A save that arrives once the note window has closed (the page's flush on hide): the note is left again, so one the
    // save emptied goes too and `current` never names a removed note
    pub fn save_closed(&mut self, id: &str, blocks: Vec<NoteBlock>, now: u64) -> Option<bool> {
        let saved = self.save(id, blocks, now);
        if self.leave() {
            Some(true)
        } else {
            saved
        }
    }

    // A quote put into the current note here, not by the page (a second quote while the page still loads)
    pub fn add_quote(&mut self, text: &str, src: &str, now: u64) {
        let Some(n) = self.notes.iter_mut().find(|n| n.id == self.current) else { return };
        n.blocks.push(NoteBlock::Quote { text: text.to_string(), src: src.to_string() });
        n.updated = now;
        self.sort();
    }

    // A note step's addition put into note `id` here (the page isn't editing it): it becomes the newest. false: no such
    // note.
    pub fn add(&mut self, id: &str, blocks: Vec<NoteBlock>, files: Vec<NoteFile>, now: u64) -> bool {
        let Some(n) = self.notes.iter_mut().find(|n| n.id == id) else { return false };
        n.add(blocks, files);
        n.updated = now;
        self.sort();
        true
    }

    // Files a drop or paste made (or a save removed), held by the page; the next save that names them puts them in its
    // note. Never dropped this session: the page may still hold any of them.
    pub fn attach(&mut self, files: Vec<NoteFile>) {
        for f in files {
            if !self.pending.iter().any(|p| p.id == f.id) {
                self.pending.push(f);
            }
        }
    }

    // A file of any note, or one just attached
    pub fn file(&self, id: &str) -> Option<&NoteFile> {
        self.notes.iter().flat_map(|n| &n.files).chain(&self.pending).find(|f| f.id == id)
    }

    // A file found elsewhere (it moved): every record of it, in any note or pending. false: none.
    pub fn set_file(&mut self, id: &str, name: &str, src: &FileSrc) -> bool {
        let mut found = false;
        for f in self.notes.iter_mut().flat_map(|n| &mut n.files).chain(&mut self.pending).filter(|f| f.id == id) {
            (f.name, f.src) = (name.to_string(), src.clone());
            found = true;
        }
        found
    }

    // The saved copies' blobs some note (or a file just attached) names
    pub fn blobs(&self) -> Vec<String> {
        let files = self.notes.iter().flat_map(|n| &n.files).chain(&self.pending);
        files.filter_map(|f| if let FileSrc::Copy { blob, .. } = &f.src { Some(blob.clone()) } else { None }).collect()
    }

    // The file was read after notes were made here (it's read on a worker at startup): the ones made here stay
    pub fn merge(&mut self, read: Notes) {
        let had = !self.notes.is_empty();
        for n in read.notes {
            if !self.notes.iter().any(|m| m.id == n.id) {
                self.notes.push(n);
            }
        }
        if !had {
            self.current = read.current;
        }
        self.sort();
    }
}

// What the note window does as another window comes to the front: it took the foreground as it opened, and once it
// has held it, another program taking it closes the note (a click outside). Rondell's own windows (the prompt bar,
// Settings) leave it open, still held: a click into another program after them closes it too. A press there (down: a
// mouse button is held) may be a drag starting, a file from Explorer, the desktop or a browser: the note waits for its
// release (Wait, then note_released) so it's still there for the drop. pinned: the notes panel's pin is on, so nothing
// outside closes it.
#[derive(Debug, PartialEq)]
pub enum NoteFg {
    Keep,
    Hold,
    Wait,
    Close,
}

pub fn note_foreground(open: bool, held: bool, fg: Fg, down: bool, pinned: bool) -> NoteFg {
    match fg {
        _ if !open => NoteFg::Keep,
        Fg::Panel { .. } => NoteFg::Hold,
        Fg::Other if pinned => NoteFg::Keep,
        Fg::Other if held && down => NoteFg::Wait,
        Fg::Other if held => NoteFg::Close,
        _ => NoteFg::Keep,
    }
}

// The press the note waited on was let go, fg: the foreground now. A drag into the note (a drop came, or it was let go
// over the note) keeps it open; otherwise it was a click outside.
pub fn note_released(open: bool, fg: Fg, dropped: bool, over: bool, pinned: bool) -> NoteFg {
    match note_foreground(open, true, fg, false, pinned) {
        NoteFg::Close if dropped || over => NoteFg::Keep,
        act => act,
    }
}

// The files the note window's page may load from the Settings page's folder: its own, settings.css, the shared menu
// and its fonts
pub fn notes_served(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "notes.html" | "notes.js" | "notes.css" | "settings.css" | "menu.css" | "menu.js") || n.ends_with(".woff2")
}

// The files the clipboard panel's page (clip_panel.rs) may load from the Settings page's folder: its own, settings.css,
// the menu styles it pulls in and its fonts
pub fn clip_served(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "clip.html" | "clip.js" | "clip.css" | "settings.css" | "menu.css") || n.ends_with(".woff2")
}

// --- Files in notes (notes.rs, notes_files.rs) ---

// What a paste without text brings: a file list (CF_HDROP) is always shortcuts, also next to an image's pixels (a copy
// in Explorer or a browser can carry both); pixels alone become a saved copy
#[derive(Debug, PartialEq)]
pub enum ClipFiles {
    Shortcuts,
    Copy,
    Nothing,
}

pub fn clip_files(file_list: bool, pixels: bool) -> ClipFiles {
    match (file_list, pixels) {
        (true, _) => ClipFiles::Shortcuts,
        (false, true) => ClipFiles::Copy,
        _ => ClipFiles::Nothing,
    }
}

// A saved copy at most this big (larger: nothing is added, the HUD says so)
pub const COPY_MAX: u64 = 25 * 1024 * 1024;
pub const COPY_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];
// What a model made and a Note step keeps as a copy besides: a sound, a video, an SVG (notes_files::made_file)
pub const MADE_EXTS: [&str; 10] = ["mp4", "webm", "mov", "mp3", "wav", "ogg", "flac", "aac", "m4a", "svg"];

pub fn copy_fits(bytes: u64) -> bool {
    bytes <= COPY_MAX
}

// A copy's pixels, as 32-bit RGBA, at most this many bytes (about 26 megapixels: a 5K screenshot fits): a header can
// claim any size, and the DIB's conversion and every preview decode it whole
pub const PIXELS_MOST: u64 = 4 * COPY_MAX;

pub fn pixels_fit(w: u32, h: u32) -> bool {
    w as u64 * h as u64 * 4 <= PIXELS_MOST
}

// A copy's file in notes-files: <sha256 hex>.<an image or made file's extension>; nothing else there is ever read or swept
pub fn blob_ok(name: &str) -> bool {
    let Some((hash, ext)) = name.split_once('.') else { return false };
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) && (COPY_EXTS.contains(&ext) || MADE_EXTS.contains(&ext))
}

// The blobs to delete: ours, no note names them and older than an hour (a paste the page hasn't saved yet is young).
// Only once the notes file was read whole (done): after a failed or refused read every blob may be named.
pub fn sweep_pick(done: bool, blobs: &[(String, Duration)], kept: &[String]) -> Vec<String> {
    const YOUNG: Duration = Duration::from_secs(3600);
    if !done {
        return Vec::new();
    }
    blobs.iter().filter(|(name, age)| blob_ok(name) && *age >= YOUNG && !kept.contains(name)).map(|(name, _)| name.clone()).collect()
}

// path is inside one of dirs (a dropped file inside %TEMP% or WebView2's profile is a copy, never a shortcut: it goes)
pub fn inside(path: &str, dirs: &[String]) -> bool {
    let norm = |s: &str| s.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let p = norm(path);
    dirs.iter().map(|d| norm(d)).any(|d| !d.is_empty() && p.len() > d.len() && p.starts_with(&d) && p.as_bytes()[d.len()] == b'\\')
}

// A path in a recycle bin: the file was deleted, whatever its id still finds
pub fn recycled(path: &str) -> bool {
    path.split(['\\', '/']).any(|part| part.eq_ignore_ascii_case("$Recycle.Bin"))
}

// GetFinalPathNameByHandle's \\?\C:\… and \\?\UNC\server\… as they're shown
pub fn plain_path(p: &str) -> String {
    match p.strip_prefix(r"\\?\") {
        Some(rest) if rest.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("UNC\\")) => format!(r"\\{}", &rest[4..]),
        Some(rest) => rest.to_string(),
        None => p.to_string(),
    }
}

// The last two folder names of a folder's label as Find files writes it ("Documents › Taxes" of
// "Documents › Taxes › 2024" … the label of the folder a file is in)
pub fn last_two(label: &str) -> String {
    let parts: Vec<&str> = label.split(" › ").filter(|p| !p.is_empty()).collect();
    parts[parts.len().saturating_sub(2)..].join(" › ")
}

// The quiet line under a file's name: its parts that aren't empty, " · " between
pub fn file_meta(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

// "0:42", "12:05", "1:02:03"
pub fn duration_text(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

// A folder's items, counted up to ITEMS_MAX + 1 (more isn't read): "1 item", "214 items", "999+ items"
pub const ITEMS_MAX: usize = 999;

pub fn items_text(n: usize) -> String {
    match n {
        1 => "1 item".into(),
        n if n > ITEMS_MAX => format!("{ITEMS_MAX}+ items"),
        n => format!("{n} items"),
    }
}

pub fn dims_text(w: u32, h: u32) -> String {
    if w == 0 || h == 0 {
        String::new()
    } else {
        format!("{w} × {h}")
    }
}

// --- Pill icons (icons.rs, settings.rs) ---

// The JSON objects in settings/icons.js: the lines "window.ICONS = {…};" and "window.ICON_RENAMES = {…};" (an old
// Lucide name → its Iconoir icon); a comment line comes first
pub fn icons_json(js: &str) -> Option<&str> {
    js_var_json(js, "ICONS")
}

pub fn icon_renames_json(js: &str) -> Option<&str> {
    js_var_json(js, "ICON_RENAMES")
}

// A generated script's `window.<var> = {…};` line: its JSON
pub fn js_var_json<'a>(js: &'a str, var: &str) -> Option<&'a str> {
    let prefix = format!("window.{var} = ");
    let line = js.lines().find_map(|l| l.strip_prefix(prefix.as_str()))?;
    Some(line.trim_end().trim_end_matches(';'))
}

pub const ICON_MAX_BYTES: usize = 512 * 1024;
pub const ICON_NAME_MAX: usize = 40;

// An uploaded icon's file name without ".png": letters, digits, - and _ only (a plain name in the Icons folder)
pub fn icon_name(name: &str) -> String {
    let n: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(ICON_NAME_MAX).collect();
    if n.is_empty() {
        "icon".into()
    } else {
        n
    }
}

// The n-th try at a free name: name, name-2, name-3…
pub fn numbered(name: &str, n: u32) -> String {
    if n <= 1 {
        name.to_string()
    } else {
        format!("{name}-{n}")
    }
}

// "file:<name>.png" → the file name, only when it is a plain .png name in the Icons folder (no folders, no ..)
pub fn icon_file(icon: &str) -> Option<&str> {
    let name = icon.strip_prefix("file:")?;
    let png = name.len() > 4 && name.get(name.len() - 4..).is_some_and(|e| e.eq_ignore_ascii_case(".png"));
    let plain = !name.starts_with('.') && !name.contains(['/', '\\', ':']) && !name.chars().any(char::is_control);
    (png && plain).then_some(name)
}

pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

// --- Active app: the Settings page's app list (settings.rs) ---

pub const APPS_MAX: usize = 60;

// An image path → its exe file name, lowercase, as rules' `apps` name it ("C:\…\OUTLOOK.EXE" → "outlook.exe")
pub fn exe_name(path: &str) -> Option<String> {
    let name = path.rsplit(['\\', '/']).next()?.trim();
    (!name.is_empty()).then(|| name.to_lowercase())
}

// AutoHotkey runs every script under one exe: never an app to pick
pub fn is_autohotkey(exe: &str) -> bool {
    exe.starts_with("autohotkey") && exe.ends_with(".exe")
}

// Window's Move to: a place in a screen's work area (left, top, right, bottom, screen px) as the same edges. Halves, thirds
// and quarters share their edges, so windows placed side by side meet without a gap or an overlap; `custom` is left, top,
// width, height in % of the work area, kept inside it and at least 5 % each way. None: an unknown place.
pub fn place_rect(work: [i32; 4], place: &str, custom: [f64; 4]) -> Option<[i32; 4]> {
    let third = 1.0 / 3.0;
    let [fl, ft, fr, fb] = match place {
        "left-half" => [0.0, 0.0, 0.5, 1.0],
        "right-half" => [0.5, 0.0, 1.0, 1.0],
        "left-third" => [0.0, 0.0, third, 1.0],
        "centre-third" => [third, 0.0, 2.0 * third, 1.0],
        "right-third" => [2.0 * third, 0.0, 1.0, 1.0],
        "top-left" => [0.0, 0.0, 0.5, 0.5],
        "top-right" => [0.5, 0.0, 1.0, 0.5],
        "bottom-left" => [0.0, 0.5, 0.5, 1.0],
        "bottom-right" => [0.5, 0.5, 1.0, 1.0],
        "full" => [0.0, 0.0, 1.0, 1.0],
        "custom" => {
            let pct = |v: f64, lo: f64| if v.is_finite() { v.clamp(lo, 100.0) / 100.0 } else { lo / 100.0 };
            let (w, h) = (pct(custom[2], 5.0), pct(custom[3], 5.0));
            let (l, t) = (pct(custom[0], 0.0).min(1.0 - w), pct(custom[1], 0.0).min(1.0 - h));
            [l, t, l + w, t + h]
        }
        _ => return None,
    };
    let [l, t, r, b] = work;
    let x = |f: f64| l + ((r - l) as f64 * f).round() as i32;
    let y = |f: f64| t + ((b - t) as f64 * f).round() as i32;
    Some([x(fl), y(ft), x(fr), y(fb)])
}

// The rectangle to give SetWindowPos so a window's visible frame lands on `target`: Windows 10 and 11 frames have invisible
// resize borders outside the visible one (`window`: GetWindowRect, `frame`: DWM's extended frame bounds); a border is
// taken as 0-64 px, so a wrong reading can't throw the window far off
pub fn with_borders(target: [i32; 4], window: [i32; 4], frame: [i32; 4]) -> [i32; 4] {
    let b = |d: i32| d.clamp(0, 64);
    [target[0] - b(frame[0] - window[0]), target[1] - b(frame[1] - window[1]), target[2] + b(window[2] - frame[2]), target[3] + b(window[3] - frame[3])]
}

// The time `minutes` after `now` (a minute of the day) as "HH:MM": when Keep awake's while ends, for the tray
pub fn clock_after(now: u32, minutes: u32) -> String {
    let m = (now + minutes) % 1440;
    format!("{:02}:{:02}", m / 60, m % 60)
}

// A number field's value from data (docs/data-flow.md): the text's first number, so "20", "20 min" and "about 20"
// are 20. Any script's decimal digits count ("٢٠", "२०", full-width "２０"). One point or comma is the decimal point ("20.5",
// "20,5", Arabic "٢٠٫٥"); several of one kind group thousands ("1,234,567"); with both, the last kind is the decimal point
// ("1,234.5", "1.234,5"); only the last one is the point ("1,2.3.4" is 123.4). A minus right before it counts. None: no digit.
pub fn first_number(s: &str) -> Option<f64> {
    // the zero of each script's decimal digits (Unicode Nd blocks Rondell's users write in)
    const ZEROS: [u32; 22] = [
        0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66, 0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810,
        0xFF10,
    ];
    // each char as a digit, '.' / ',' (a decimal or group separator), '-' (a minus) or anything else ('x')
    let cs: Vec<char> = s
        .chars()
        .map(|c| match c {
            '.' | '\u{066B}' | '\u{FF0E}' => '.',
            ',' | '\u{066C}' | '\u{FF0C}' => ',',
            '-' | '\u{2212}' | '\u{FF0D}' => '-',
            c => ZEROS.iter().find(|&&z| (z..z + 10).contains(&(c as u32))).map_or('x', |&z| char::from_digit(c as u32 - z, 10).unwrap_or('x')),
        })
        .collect();
    let start = cs.iter().position(char::is_ascii_digit)?;
    let mut end = start;
    while end < cs.len() && (cs[end].is_ascii_digit() || (matches!(cs[end], '.' | ',') && cs.get(end + 1).is_some_and(char::is_ascii_digit))) {
        end += 1;
    }
    let run = &cs[start..end];
    let count = |k: char| run.iter().filter(|&&c| c == k).count();
    let decimal = match (count('.'), count(',')) {
        (0, 0) => None,
        (_, 0) | (0, _) => {
            let k = if count('.') > 0 { '.' } else { ',' };
            (count(k) == 1).then_some(k)
        }
        _ => run.iter().rev().find(|c| matches!(c, '.' | ',')).copied(),
    };
    let point = decimal.and_then(|k| run.iter().rposition(|&c| c == k));
    let mut text: String =
        run.iter().enumerate().filter(|&(i, c)| c.is_ascii_digit() || Some(i) == point).map(|(_, &c)| if c == ',' { '.' } else { c }).collect();
    if start > 0 && cs[start - 1] == '-' {
        text.insert(0, '-');
    }
    text.parse().ok()
}

// Whether the pointer is hidden (App::reschedule, after every message and tick): only while a ring is open, held with its
// hideCursor (`hide`, not a tap ring), or with a dial just turned under it (`dial`); no ring (closed, Esc): never
pub fn cursor_hidden(ring: Option<(bool, bool, bool)>) -> bool {
    ring.is_some_and(|(hide, tap, dial)| (hide && !tap) || dial)
}

// A dial turned with the pointer hidden (App::dial_notched: its index, where the pointer was): it stays hidden while that
// dial has the hover and the pointer hasn't moved (`at`, the overlay's px; under 3)
pub fn dial_hide_keeps(hide: (usize, (f32, f32)), hovered: Option<usize>, at: (f32, f32)) -> bool {
    hovered == Some(hide.0) && (at.0 - hide.1 .0).hypot(at.1 - hide.1 .1) < 3.0
}

// "2" → "2nd": a screen's place (Move to, Brightness) in Try it and messages
pub fn ordinal(n: &str) -> String {
    let end = match n {
        "2" => "nd",
        "3" => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

// A monitor's device interface name (EnumDisplayDevices: "\\?\DISPLAY#ABC1234#4&1a2b&0&UID8388688#{e6f07b5f-…}") as WMI
// names its instance ("DISPLAY\ABC1234\4&1a2b&0&UID8388688_0"), lowercase and without the "_0": how a laptop panel's
// WMI brightness is matched to its screen
pub fn monitor_instance(device_id: &str) -> String {
    let id = device_id.strip_prefix(r"\\?\").unwrap_or(device_id);
    let id = id.split("#{").next().unwrap_or(id);
    id.replace('#', "\\").to_lowercase()
}

pub fn wmi_instance(name: &str) -> String {
    let n = name.to_lowercase();
    match n.rsplit_once('_') {
        Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => head.to_string(),
        _ => n,
    }
}

// While a ring trigger is held (`session`), a key down that is the brightness key (`bright`: left and right) and not one
// of the trigger's own keys (`hold`) is swallowed (core/hook.rs)
pub fn bright_swallows(session: bool, vk: u16, bright: &[u16], hold: &[u16]) -> bool {
    session && bright.contains(&vk) && !hold.contains(&vk)
}

// Esc stops the running pills (core/hook.rs, swallowed) while the busy status pill shows its × (`stop`; a run waiting
// unseen, as a chat panel's answer, leaves Esc to the app) and no ring is on screen (Esc closes that first), on its
// first down only, and only as the keyboard hook saw it: raw input's went to our own window (the bar, the chat panel),
// whose own Escape it is. Only a bare Esc (`mods`: Ctrl, Alt, Shift or Win down; swallowed, Win or Alt alone would come
// up and open Start or the menu), and never one a hotkey is set to (`hotkey`), which keeps its meaning
pub fn esc_stops_runs(stop: bool, ring: bool, repeat: bool, raw: bool, mods: bool, hotkey: bool) -> bool {
    stop && !ring && !repeat && !raw && !mods && !hotkey
}

// The hook's Esc closes the clipboard panel while it opens: from its open till its page has the keyboard (`until`, the
// hook's ms; 0: not opening), at most till then
pub fn clip_opening(until: u64, now: u64) -> bool {
    until != 0 && now < until
}

// A press whose pill shows the clipboard panel, from its start till the panel shows (Core.clip_wait): `front` the window
// in front then, `cancelled` by an Esc or a click outside, `run` its pill's run once started
#[derive(Clone, Debug, PartialEq)]
pub struct ClipWait {
    pub press: u64,
    pub front: isize,
    pub cancelled: bool,
    pub run: Option<u64>,
}

// Its pill's run starts: another window in front since the press (the user went elsewhere while it copied) calls it off;
// from now on the pill's own steps may bring a window to the front
pub fn clip_run_started(w: &mut ClipWait, run: u64, front: isize) {
    w.run = Some(run);
    if w.front != front {
        w.cancelled = true;
    }
}

// Whether the panel the press asks for opens: not once called off (the focus stays where the user put it); a press that
// wasn't waited on opens it
pub fn clip_opens(wait: Option<&ClipWait>) -> bool {
    wait.is_none_or(|w| !w.cancelled)
}

// A screen's brightness as it holds it (`raw` within its own `min`-`max`: DDC/CI's range, WMI's 0-100) and as a percent
pub fn bright_pct(raw: u32, min: u32, max: u32) -> i32 {
    if max <= min {
        return 0;
    }
    ((raw.clamp(min, max) - min) as f64 * 100.0 / (max - min) as f64).round() as i32
}

pub fn bright_raw(pct: i32, min: u32, max: u32) -> u32 {
    if max <= min {
        return min;
    }
    min + (pct.clamp(0, 100) as f64 * (max - min) as f64 / 100.0).round() as u32
}

// How a monitor answers DDC/CI brightness: dxva2's own call (GetMonitorBrightness), else VCP code 0x10 (Brightness) itself
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DdcCall {
    Monitor,
    Vcp,
}

// A monitor's DDC/CI brightness from what it answered: `monitor` GetMonitorBrightness's (min, current, max), `vcp` VCP
// 0x10's (current, max; its min is 0); a range of none is no answer. Neither needs the capabilities string, which some
// monitors send in a form Windows can't parse while they still answer both (core/brightness.rs).
pub fn ddc_level(monitor: Option<(u32, u32, u32)>, vcp: Option<(u32, u32)>) -> Option<(DdcCall, u32, u32, u32)> {
    if let Some((min, cur, max)) = monitor.filter(|(min, _, max)| max > min) {
        return Some((DdcCall::Monitor, min, cur, max));
    }
    vcp.filter(|(_, max)| *max > 0).map(|(cur, max)| (DdcCall::Vcp, 0, cur, max))
}

// A brightness change: to a percent, or up / down by points (the System step, the wheel's notches)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bright {
    To(i32),
    By(i32),
}

// The new percent, 0-100
pub fn bright_next(pct: i32, change: Bright) -> i32 {
    match change {
        Bright::To(n) => n,
        Bright::By(d) => pct + d,
    }
    .clamp(0, 100)
}

// Move to's screens in order: the main one first, then the others left to right (top to bottom on a tie); `screens` is each
// one's (left, top, main)
pub fn screen_order(screens: &[(i32, i32, bool)]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..screens.len()).collect();
    order.sort_by_key(|&i| (!screens[i].2, screens[i].0, screens[i].1));
    order
}

// Windows front to back as (image path, title) → one (exe, title) per program with its frontmost window's title:
// the APPS_MAX most recently used, sorted by title (case-insensitive, then exe)
pub fn app_list(windows: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    let mut apps: Vec<(String, String)> = Vec::new();
    for (path, title) in windows {
        let Some(exe) = exe_name(&path) else { continue };
        if title.trim().is_empty() || is_autohotkey(&exe) || apps.iter().any(|(e, _)| *e == exe) {
            continue;
        }
        apps.push((exe, title.trim().to_string()));
        if apps.len() == APPS_MAX {
            break;
        }
    }
    apps.sort_by_cached_key(|(e, t)| (t.to_lowercase(), e.clone()));
    apps
}

// What picking an installed app saves in Window's App and Run's program (core/launcher programs; `item` its
// "shell:AppsFolder\…", `target` / `args` its shortcut's as written): (Run's command, Window's app). An .exe without
// arguments: its path for both. Anything else (a Store app, a shortcut with arguments or to a document) runs as the
// Start menu's item, quoted when it has a space (a run step splits an unquoted command there), and Window, which finds
// windows by their exe, can't take it.
pub fn installed_app_values(item: &str, target: &str, args: &str) -> (String, Option<String>) {
    if args.trim().is_empty() && target.contains('\\') && target.to_lowercase().ends_with(".exe") {
        return (target.to_string(), Some(target.to_string()));
    }
    (if item.contains(' ') { format!("\"{item}\"") } else { item.to_string() }, None)
}

// What picking an open app saves (`path` its window's exe; `items` the installed apps' "shell:AppsFolder\…" values):
// (Run's command, Window's app), None where nothing would start it. Its own path for both, except a packaged app's exe:
// its versioned WindowsApps folder moves with each update and Windows won't start it from there, so Run gets the
// installed item of its package family and Window, which would match the exe but couldn't start it, none.
pub fn open_app_values(path: &str, items: &[&str]) -> (Option<String>, Option<String>) {
    if path.is_empty() {
        return (None, None);
    }
    let Some(family) = package_family(path) else { return (Some(path.to_string()), Some(path.to_string())) };
    let item = items.iter().find(|i| {
        let id = i.trim_matches('"').get("shell:AppsFolder\\".len()..).unwrap_or("");
        i.trim_matches('"').to_lowercase().starts_with("shell:appsfolder\\") && id.split_once('!').is_some_and(|(f, _)| f.eq_ignore_ascii_case(&family))
    });
    (item.map(|i| i.to_string()), None)
}

// A packaged app's family from its exe's folder under WindowsApps ("Microsoft.WindowsTerminal_1.21.3231.0_x64__8wekyb3d8bbwe"
// → "Microsoft.WindowsTerminal_8wekyb3d8bbwe": name, version, architecture, resource id, publisher id)
pub fn package_family(path: &str) -> Option<String> {
    let at = path.to_lowercase().find("\\windowsapps\\")? + "\\windowsapps\\".len();
    let folder = path.get(at..)?.split(['\\', '/']).next()?;
    let parts: Vec<&str> = folder.split('_').collect();
    (parts.len() >= 5 && !parts[0].is_empty()).then(|| format!("{}_{}", parts[0], parts[parts.len() - 1]))
}

// What a run step brings to the front instead of starting its program: windows of an exe name, of that very file, or of
// a Start menu app's AppUserModelID
#[derive(Debug, PartialEq)]
pub enum RunTarget {
    Exe(String),
    File(String),
    AppId(String),
}

const APPS_FOLDER: &str = "shell:AppsFolder\\";

// Windows' stubs: each starts its Store app and exits, so no window is ever the stub's
const STUB_APPS: [(&str, &str); 2] = [("calc.exe", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), ("wt.exe", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")];

// A run step's target (`program` as written, `file` what it resolves to, `extra` the arguments in its command); None:
// it always starts, its arguments being its job, and a document or a batch file has no windows of its own. A bare name
// nothing resolved may still be one Windows knows. A full path means that file (Blender 5.0 while 4.2 is open starts);
// a bare name only its name, as System32's notepad.exe runs a Store app from another folder.
pub fn run_target(program: &str, file: Option<&str>, extra: &str, args: &str) -> Option<RunTarget> {
    if !extra.trim().is_empty() || !args.trim().is_empty() {
        return None;
    }
    if program.get(..APPS_FOLDER.len()).is_some_and(|p| p.eq_ignore_ascii_case(APPS_FOLDER)) {
        return apps_target(&program[APPS_FOLDER.len()..]);
    }
    let file = file.or((!program.contains(['\\', '/', ':'])).then_some(program))?;
    let name = program_exe(file)?;
    if std::path::Path::new(program).is_absolute() {
        return Some(RunTarget::File(file.to_string()));
    }
    Some(match STUB_APPS.iter().find(|(stub, _)| *stub == name) {
        Some((_, id)) => RunTarget::AppId(id.to_string()),
        None => RunTarget::Exe(name),
    })
}

// Whether a window's process image is this program file
pub fn same_file(image: &str, file: &str) -> bool {
    let plain = |p: &str| p.trim().replace('/', "\\").to_lowercase();
    plain(image) == plain(file)
}

// An AppsFolder id: {GUID}\folder\x.exe (a known folder, no AppUserModelID) by its exe's name, read without the disk, so
// a document or shortcut there has none; a web address neither; else it is the AppUserModelID
fn apps_target(id: &str) -> Option<RunTarget> {
    let id = id.trim();
    if id.contains('\\') {
        return program_exe(id).map(RunTarget::Exe);
    }
    (!id.is_empty() && !id.contains([':', '/'])).then(|| RunTarget::AppId(id.to_string()))
}

fn program_exe(path: &str) -> Option<String> {
    exe_name(path).filter(|n| n.ends_with(".exe") || n.ends_with(".com"))
}

// --- Music player (core/media.rs, store.rs; settings/state.js normPlayer does the same) ---

// media.player: "now-playing" (the app Windows shows as playing), "system" (the Windows volume) or a player's exe file
// name, lowercase ("C:\…\Spotify.exe" → "spotify.exe", "vlc" → "vlc.exe"). "spotify" is an older settings file's value;
// none = now playing
pub fn media_player(v: &str) -> String {
    let p = exe_name(v).unwrap_or_default();
    match p.as_str() {
        "" | "now-playing" => "now-playing".into(),
        "system" => p,
        "spotify" => "spotify.exe".into(),
        _ if p.ends_with(".exe") => p,
        _ => format!("{p}.exe"),
    }
}

// A player's name on the HUD: its exe's stem with a capital ("C:\…\musicbee.exe" → "Musicbee")
pub fn player_name(exe: &str) -> String {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe).trim();
    let stem = match name.len().checked_sub(4).and_then(|i| name.get(i..).map(|ext| (i, ext))) {
        Some((i, ext)) if i > 0 && ext.eq_ignore_ascii_case(".exe") => &name[..i],
        _ => name,
    };
    let mut c = stem.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

// Whether a media session's app id (Windows' SourceAppUserModelId) is this process's: a packaged app's own id, or an
// unpackaged app's exe by path, file name or stem ("Spotify.exe", "Chrome" ↔ chrome.exe). A hashed id (Firefox's) is
// nobody's.
pub fn aumid_is(aumid: &str, image: &str, package_id: Option<&str>) -> bool {
    let aumid = aumid.trim();
    if aumid.is_empty() {
        return false;
    }
    if package_id.is_some_and(|p| p.trim().eq_ignore_ascii_case(aumid)) {
        return true;
    }
    let (Some(id), Some(exe)) = (exe_name(aumid), exe_name(image)) else { return false };
    id == exe || exe.strip_suffix(".exe").is_some_and(|stem| id == stem)
}

// Of a player's audio sessions as (peak, active), the one whose level is shown: the loudest, an active one on a tie
pub fn loudest(sessions: &[(f32, bool)]) -> Option<usize> {
    (0..sessions.len()).max_by(|&a, &b| {
        let (pa, aa) = sessions[a];
        let (pb, ab) = sessions[b];
        pa.total_cmp(&pb).then(aa.cmp(&ab)).then(b.cmp(&a))
    })
}

// --- The song with the volume overlay (core/media.rs, app.rs App::volume) ---

// media.songLook: a pill beside the volume look, a card in its place, a tray beside it
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SongLook {
    Pill,
    Card,
    Tray,
}

impl SongLook {
    // media.showSong (off only when false) and media.songLook (else the pill); None: no song shows
    pub fn read(show: Option<bool>, look: Option<&str>) -> Option<SongLook> {
        (show != Some(false)).then(|| SongLook::of(look))
    }

    pub fn of(look: Option<&str>) -> SongLook {
        match look {
            Some("card") => SongLook::Card,
            Some("tray") => SongLook::Tray,
            _ => SongLook::Pill,
        }
    }

    // The art's side and corner radius, logical px (the pill's is a circle)
    pub fn art(self) -> (f32, f32) {
        match self {
            SongLook::Pill => (40.0, 20.0),
            SongLook::Card => (64.0, 16.0),
            SongLook::Tray => (160.0, 8.0),
        }
    }

    // The song's glass with or without art: width, height, corner radius (a tray without art is only its text)
    pub fn glass(self, art: bool) -> (f32, f32, f32) {
        match self {
            SongLook::Pill => (268.0, 56.0, 28.0),
            SongLook::Card => (304.0, 88.0, 28.0),
            SongLook::Tray if art => (184.0, 248.0, 20.0),
            SongLook::Tray => (184.0, 64.0, 20.0),
        }
    }
}

// media.volumeLook ("card", the stock one: the song card with its level line; "round"; "bar"), media.showSong and
// media.songLook as the overlay draws them: whether the volume look is the bar, and the song's look (None: no song). The
// card's look is the song card; with no song its volume look is the round.
pub fn media_look(volume: Option<&str>, show: Option<bool>, song: Option<&str>) -> (bool, Option<SongLook>) {
    match volume {
        Some("bar") => (true, SongLook::read(show, song)),
        Some("round") => (false, SongLook::read(show, song)),
        _ => (false, SongLook::read(show, Some("card"))),
    }
}

// Between the volume look and the song beside it
pub const SONG_GAP: f32 = 8.0;

// The volume overlay's parts, logical px from its top left
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct VolumeParts {
    pub size: (f32, f32),
    pub volume: Option<(f32, f32)>, // the volume look's top left; None: a card in its place
    pub song: Option<[f32; 4]>,     // x, y, w, h
}

// `volume`: the volume look's size (the round with its player's circle, or the bar); `song`: the song's look and whether
// it has art; `left`: the overlay is on the cursor's left, so the song goes on the volume's left. A pill is centred on
// the volume, a tray too beside the round and bottom-aligned with the bar; a card stands alone.
pub fn volume_parts(volume: (f32, f32), bar: bool, song: Option<(SongLook, bool)>, left: bool) -> VolumeParts {
    let Some((look, art)) = song else { return VolumeParts { size: volume, volume: Some((0.0, 0.0)), song: None } };
    if look == SongLook::Card {
        return song_parts(look, art);
    }
    let (sw, sh, _) = look.glass(art);
    let (vw, vh) = volume;
    let h = vh.max(sh);
    let (vy, sy) = if bar && look == SongLook::Tray { (h - vh, h - sh) } else { ((h - vh) / 2.0, (h - sh) / 2.0) };
    let (vx, sx) = if left { (sw + SONG_GAP, 0.0) } else { (0.0, vw + SONG_GAP) };
    VolumeParts { size: (vw + SONG_GAP + sw, h), volume: Some((vx, vy)), song: Some([sx, sy, sw, sh]) }
}

// After play / pause or a track change: whether a read title is the one to show. Next / previous (`before`: the title
// before the press) wait for another title; one still the same after `same_ms` is the track's own (a repeat, previous at
// the first track)
pub fn track_title_is_new(before: Option<&str>, title: &str, since_ms: u64, same_ms: u64) -> bool {
    before != Some(title) || since_ms >= same_ms
}

// After play / pause: the glyph the card shows (Some(true) play, Some(false) pause; None: not yet), the session's state
// `now` once the press took effect, and whether that is known (the card follows until it is). Known once it isn't
// `was`, the state before the press. A media key Rondell only saw has no `was`: known once it isn't the `first` one read;
// `settle_ms` after the press (`since_ms`) unchanged, it shows as it is (it may have changed before that read), and a
// change after that corrects it.
pub fn played_glyph(was: Option<bool>, first: bool, now: bool, since_ms: u64, settle_ms: u64) -> (Option<bool>, bool) {
    match was {
        Some(w) => ((now != w).then_some(now), now != w),
        None => ((now != first || since_ms >= settle_ms).then_some(now), now != first),
    }
}

// The song by itself, in the volume look's place: a card, and every look after play / pause or a track change
pub fn song_parts(look: SongLook, art: bool) -> VolumeParts {
    let (sw, sh, _) = look.glass(art);
    VolumeParts { size: (sw, sh), volume: None, song: Some([0.0, 0.0, sw, sh]) }
}

// The played share of a media session's timeline (Windows' 100 ns ticks): the position as last reported, plus the time
// since then while it plays; None without a length
pub fn song_progress(start: i64, end: i64, position: i64, updated: i64, now: i64, playing: bool) -> Option<f32> {
    let len = end - start;
    if len <= 0 {
        return None;
    }
    let pos = position + if playing && updated > 0 { (now - updated).max(0) } else { 0 };
    Some(((pos - start) as f64 / len as f64).clamp(0.0, 1.0) as f32)
}

// Album art (premultiplied RGBA) as the look draws it: its middle square, `side` px at most, its corners cut round by
// `radius` of `side` (the software renderer can't clip an image to a rounded rect)
pub fn song_art(rgba: &[u8], w: u32, h: u32, side: u32, radius: f32) -> (Vec<u8>, u32, u32) {
    let (mut px, w, h) = fit_box(rgba, w, h, side, true);
    round_corners(&mut px, w, h, radius * w as f32 / side as f32);
    (px, w, h)
}

// --- Ring layout (app.rs show_ring; settings/rings.js ringLayout does the same, tests/settings-ring.test.js checks) ---

// A pill's slot is its rank in the ring: the ring's pills go clockwise from the top in this order (core/rings.rs
// ring_items, settings/base.js CLOCKWISE), and where they sit comes from how many there are, not from the slot's name. A ring
// holds as many pills as there are slots (ring_max: a hexagon or a square more); the 9th's and 10th's
// names are just ranks, and past 10 a rank is its number (slot_name; tests/fixtures/ring-caps.json).
pub const SLOTS: [&str; 10] = ["top", "top-right", "right", "bottom-right", "bottom", "bottom-left", "left", "top-left", "ninth", "tenth"];
pub const SLOT_MAX: usize = 48;
pub const TAP_R: f32 = 34.0; // kept clear round the cursor by the circle (the pick's dead zone is in it)

// settings rings[].look: the formation at any pill count (the circle, a "row" or "column" through the cursor, a
// "hexagon" or "square" grid round it, or a "sphere"), the pill size, the gap between pills, an extra distance from the centre (px, outward; the circle's and
// the sphere's only: spread) and how big the circle's middle is (`middle`). The pills' glass is the theme's (Theme).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RingLook {
    pub formation: Formation,
    pub w: f32,
    pub h: f32,
    pub gap: f32,
    pub distance: f32,
    pub middle: Middle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Formation {
    Circle,
    Row,
    Column,
    Hexagon, // icons in a honeycomb round an empty middle cell (ring_grid)
    Square,  // the same on a square grid
    Sphere,  // a ball of discs turned by the pointer (SphereCtl); ring_layout lays it out as the circle (Settings' ring)
}

// look.middle (Settings' "Between pills"): how much of ring_circle's middle ramp the circle takes, so its pills sit
// apart (Roomy, all of it), closer (Medium, 2/3) or as close as the gap lets them (Snug, none: TAP_R + gap)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Middle {
    Roomy,
    Medium,
    Snug,
}

impl Middle {
    // anything but "medium" or "snug" is Roomy (settings/rings.js normRingLook, store.rs ring_middle)
    pub fn parse(s: &str) -> Self {
        match s {
            "medium" => Middle::Medium,
            "snug" => Middle::Snug,
            _ => Middle::Roomy,
        }
    }

    fn share(self) -> f64 {
        match self {
            Middle::Roomy => 1.0,
            Middle::Medium => 2.0 / 3.0,
            Middle::Snug => 0.0,
        }
    }
}

// A ring laid out on a line (ring_line): its pills' centres are all on it, so the pick goes along it
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    Row,
    Column,
}

// A ring laid out in cells round an empty middle cell (ring_grid): a honeycomb or a square grid
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grid {
    Hexagon,
    Square,
}

impl Default for RingLook {
    fn default() -> Self {
        RingLook { formation: Formation::Circle, w: 150.0, h: 40.0, gap: 12.0, distance: 0.0, middle: Middle::Roomy }
    }
}

impl RingLook {
    // From the ring command's "look"; anything missing or out of range: the default (same limits as settings/rings.js)
    pub fn parse(formation: &str, w: Option<f64>, h: Option<f64>, gap: Option<f64>, distance: Option<f64>) -> Self {
        let d = RingLook::default();
        let pick = |v: Option<f64>, lo: f32, hi: f32, def: f32| v.map(|v| v as f32).filter(|v| v.is_finite()).map(|v| v.clamp(lo, hi)).unwrap_or(def);
        RingLook {
            formation: match formation {
                "row" => Formation::Row,
                "column" => Formation::Column,
                "hexagon" => Formation::Hexagon,
                "square" => Formation::Square,
                "sphere" => Formation::Sphere,
                // anything else, the old "classic" (Close in), "rows" and "diamond" too
                _ => Formation::Circle,
            },
            w: pick(w, 100.0, 220.0, d.w),
            h: pick(h, 30.0, 56.0, d.h),
            gap: pick(gap, 4.0, 40.0, d.gap),
            distance: pick(distance, 0.0, 120.0, d.distance),
            middle: d.middle,
        }
    }

    // An icon-only pill: a circle a little taller than a pill
    pub fn icon_d(&self) -> f32 {
        (self.h * 1.15).round()
    }

    // How far every pill moves out from the centre: the distance on the circle and the sphere; a line or a grid is
    // spaced by its gap alone (Settings hides From the centre there, so a saved distance must not push it apart)
    pub fn spread(&self) -> f32 {
        match self.formation {
            Formation::Circle | Formation::Sphere => self.distance,
            _ => 0.0,
        }
    }
}

// settings rings[].sound: the sound a pill makes as the ring's hover reaches it, by name (sound.rs embeds assets/sounds/),
// in settings/rings.js RING_SOUNDS' order; any other name is off
pub const RING_SOUNDS: [&str; 6] = ["tock", "click", "klonk", "clink", "tick", "deep"];

// A WAV's PCM (16- or 24-bit, any channels and rate) as a 16-bit WAV at `volume` % (0–100): samples scaled by
// (volume / 100)², so equal slider steps sound about equally far apart. None: not PCM this can read.
pub fn wav_at(wav: &[u8], volume: u32) -> Option<Vec<u8>> {
    if wav.len() < 12 || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let (mut fmt, mut data) = (None, None);
    let mut i = 12;
    while i + 8 <= wav.len() {
        let size = u32::from_le_bytes(wav[i + 4..i + 8].try_into().ok()?) as usize;
        let body = wav.get(i + 8..(i + 8).checked_add(size)?)?;
        match &wav[i..i + 4] {
            b"fmt " if size >= 16 => fmt = Some((u16_at(body, 0), u16_at(body, 2), &body[4..8], u16_at(body, 14))),
            b"data" => data = Some(body),
            _ => {}
        }
        i += 8 + size + (size & 1);
    }
    // 1: PCM; 0xFFFE: extensible, which these files' 24-bit PCM may use
    let ((tag, channels, rate, bits), data) = (fmt?, data?);
    if !(tag == 1 || tag == 0xFFFE) || channels == 0 || !(bits == 16 || bits == 24) {
        return None;
    }
    let gain = (volume.min(100) as f32 / 100.0).powi(2);
    let step = bits as usize / 8;
    let samples: Vec<u8> = data
        .chunks_exact(step)
        .flat_map(|s| {
            let v = if step == 2 { i16::from_le_bytes([s[0], s[1]]) as f32 } else { i32::from_le_bytes([0, s[0], s[1], s[2]]) as f32 / 65536.0 };
            ((v * gain).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes()
        })
        .collect();
    Some(wav16(channels, u32::from_le_bytes(rate.try_into().ok()?), &samples))
}

// `ms` of silence, a 16-bit mono WAV at 8 kHz: what keeps the audio device running for a ring's hover sounds
// (sound::warm, SoundPlan)
pub fn silence_wav(ms: u32) -> Vec<u8> {
    wav16(1, 8000, &vec![0; ms as usize * 16])
}

// What the sound worker (sound.rs) is asked: a sound, or to keep the audio device running from a ring's open (Warm)
// until the ring is gone (Cool)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SoundAsk<S> {
    Play(S),
    Warm,
    Cool,
}

// And what it does with PlaySound: that sound, the silence on a loop, or stop the silence
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SoundDo<S> {
    Play(S),
    Silence,
    Stop,
}

// The sound worker's schedule. Windows stops the audio device about 0.4 s after the last sound ends, and a device
// woken again swallows the start of the next one (power saving, Bluetooth, HDMI, USB); a hover sound is a click a few ms
// long, so hovers that came slowly were never heard. So while a ring with a sound is up the silence loops whenever no
// sound plays; it never cuts off one still playing (`longest`: how long the longest plays).
#[derive(Default)]
pub struct SoundPlan {
    keep: bool,
    until: Option<Instant>, // the last sound plays until then
    silent: bool,           // the silence loops
}

impl SoundPlan {
    pub fn ask<S>(&mut self, ask: SoundAsk<S>, now: Instant, longest: Duration) -> Option<SoundDo<S>> {
        match ask {
            SoundAsk::Play(s) => {
                (self.until, self.silent) = (Some(now + longest), false);
                return Some(SoundDo::Play(s));
            }
            SoundAsk::Warm => self.keep = true,
            SoundAsk::Cool => {
                self.keep = false;
                if std::mem::take(&mut self.silent) {
                    return Some(SoundDo::Stop);
                }
            }
        }
        self.idle(now)
    }

    // Nothing asked by `now`: the silence once the last sound is over, while a ring keeps the device running
    pub fn idle<S>(&mut self, now: Instant) -> Option<SoundDo<S>> {
        let start = self.keep && !self.silent && self.until.is_none_or(|t| now >= t);
        self.silent |= start;
        start.then_some(SoundDo::Silence)
    }

    // When idle has the silence to start
    pub fn due(&self) -> Option<Instant> {
        self.until.filter(|_| self.keep && !self.silent)
    }
}

// A 16-bit PCM WAV of these samples
fn wav16(channels: u16, rate: u32, samples: &[u8]) -> Vec<u8> {
    let block = channels * 2;
    let mut out = Vec::with_capacity(44 + samples.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * block as u32).to_le_bytes());
    out.extend_from_slice(&block.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    out.extend_from_slice(samples);
    out
}

// --- Palette: the overlay's colours for Rust (app.rs); ui/tokens.slint's Ink holds the same values (design-core) ---

pub mod palette {
    pub type Rgb = (u8, u8, u8);
    pub const T1: Rgb = (0xED, 0xEB, 0xE7);
    pub const T2: Rgb = (0x9B, 0x99, 0x95);
    pub const ACCENT: Rgb = (0xEE, 0xEA, 0xE3); // the one fill, and a hovered pill's tint when it has no colour

    #[cfg(test)]
    #[test]
    fn palette_matches_tokens() {
        let tokens = include_str!("../ui/tokens.slint");
        let token = |name: &str| -> Rgb {
            let at = tokens.find(&format!("property <color> {name}: #")).unwrap_or_else(|| panic!("{name} in tokens.slint"));
            let hex = &tokens[at + name.len() + 20..][..6];
            let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
            (byte(0), byte(2), byte(4))
        };
        for (name, rgb) in [("t1", T1), ("t2", T2), ("accent", ACCENT)] {
            assert_eq!(token(name), rgb, "{name}");
        }
    }
}

// --- Theme: the glass the floating UI wears (comp.rs draws it) ---

// settings theme: Clear (the default: the blurred desktop under a black tint, nothing else),
// Acrylic (the same under a dark warm tint, saturated), Liquid glass (clearer, with a rim light, a sheen and a shadow) or
// Flat (an opaque surface, no desktop), each with values of its own: (key, min, max, default), as settings/rings.js
// THEMES; an unknown name is the first. Liquid's bend and bend width are kept but not drawn: DWM's host backdrop comes
// blurred and Composition has no displacement effect, so the app can't bend the desktop. The blur starts at the host
// backdrop's (HOST_BLUR): a lighter one can't be made from it, and the sharp desktop
// behind a surface makes it unreadable.
pub const THEMES: [(&str, &[(&str, f32, f32, f32)]); 4] = [
    ("clear", &[("tint", 0.0, 100.0, 20.0), ("pillTint", 0.0, 100.0, 55.0), ("blur", 30.0, 60.0, 30.0)]),
    (
        "acrylic",
        &[("tint", 0.0, 100.0, 70.0), ("pillTint", 0.0, 100.0, 35.0), ("blur", 30.0, 60.0, 30.0), ("sat", 100.0, 250.0, 110.0), ("border", 0.0, 40.0, 0.0)],
    ),
    (
        "liquid",
        &[
            ("tint", 0.0, 100.0, 35.0),
            ("pillTint", 0.0, 100.0, 30.0),
            ("blur", 30.0, 60.0, 30.0),
            ("sat", 100.0, 250.0, 171.0),
            ("bend", 0.0, 80.0, 30.0),
            ("edge", 4.0, 40.0, 16.0),
            ("rim", 0.0, 100.0, 45.0),
            ("highlight", 0.0, 60.0, 18.0),
            ("border", 0.0, 40.0, 5.0),
            ("shadow", 0.0, 60.0, 25.0),
        ],
    ),
    ("flat", &[("light", 4.0, 30.0, 10.0), ("pillLight", 4.0, 36.0, 15.0), ("border", 0.0, 40.0, 0.0), ("shadow", 0.0, 60.0, 30.0)]),
];

// About how much DWM's host backdrop (the system acrylic, comp.rs) blurs; it's fixed, so other amounts are made from it
pub const HOST_BLUR: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThemeName {
    Clear,
    Acrylic,
    Liquid,
    Flat,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub name: ThemeName,
    values: [f32; 10],       // in the order of its THEMES row
    pub pills_inherit: bool, // settings theme.<name>.pillsInherit: the pills wear the panel's values, not their own
    flat: ([f32; 10], bool), // its settings object's Flat values and pillsInherit (with_flat), for as_flat
    // settings theme.pillColor (one for every kind; the caller sets it, parse leaves it None): none, the theme's own
    pub pill_color: Option<[u8; 3]>,
    // RustyFiles' window colour (look.rs; the caller sets it, as pill_color): under every surface in place of the theme's
    // own base, Flat's too
    pub base: Option<Base>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Base {
    pub rgb: [u8; 3],
    pub light: bool, // black edges, and the note's floor is a light one
}

impl Default for Theme {
    fn default() -> Self {
        Theme::parse("", |_| None)
    }
}

// What a surface is: "pill" = ring pills, the status pill; "panel" = the prompt bar, Find files, the answer panel; the
// answer panel in its light theme is a light panel; the note window is a panel that stays dark over a bright desktop
// (NOTE_LEVEL).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    Pill,
    Panel,
    LightPanel,
    Note,
}

// The Settings window's mode: settings appearance ("system" follows Windows' app mode, AppsUseLightTheme)
pub fn settings_mode(appearance: &str, windows_light: bool) -> &'static str {
    match appearance {
        "light" => "light",
        "dark" => "dark",
        _ if windows_light => "light",
        _ => "dark",
    }
}

// The note window's glass over a white desktop, its sheen included, is never lighter than NOTE_LEVEL (0 black, 1 white),
// so its text keeps 4.5:1 and its quiet text (notes.css --t3) 3:1 over any desktop, wallpaper or video, with nothing
// sampled: its tint is raised to reach it. Liquid's sheen keeps at most NOTE_SHEEN of white: the stock 18 % over its top
// lines leaves no tint that holds them. On a dark desktop a darker tint barely shows. tests/notes.test.js NOTE_GLASS
// mirrors both. On a light Base the same over a black desktop: never darker than 1 - NOTE_LEVEL.
pub const NOTE_LEVEL: f32 = 0.25;
pub const NOTE_SHEEN: f32 = 0.06;

// Clear's light panel (the light chat panel) in %, whatever its tint: 20 % of white
// leaves the dark text unreadable over a dark desktop
pub const CLEAR_LIGHT: f32 = 80.0;

// One surface's glass as comp.rs draws it
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    pub tint: [u8; 4],     // A, R, G, B over the backdrop (opaque in Flat)
    pub frost: (f32, f32), // how much of the host backdrop shows (0: none, clear glass or Flat), an extra blur on it in device px
    pub sat: f32,          // the backdrop's saturation (1 = as it is)
    pub border: [u8; 4],   // A, R, G, B of a 1 px line just inside the edge
    pub rim: f32,          // the rim light's alpha at the top left (a third of it at the bottom right)
    pub highlight: f32,    // the sheen's alpha at the top
    pub shadow: f32,       // the drop shadow's alpha
}

impl Theme {
    // settings theme's name and a value of that theme's; anything missing or out of range: the default. pillsInherit is
    // on only at 1 (a true read as 1).
    pub fn parse(name: &str, value: impl Fn(&str) -> Option<f64>) -> Self {
        let n = THEMES.iter().position(|t| t.0 == name).unwrap_or(0);
        let mut values = [0.0; 10];
        for (v, (key, lo, hi, def)) in values.iter_mut().zip(THEMES[n].1) {
            *v = value(key).map(|v| v as f32).filter(|v| v.is_finite()).map_or(*def, |v| v.clamp(*lo, *hi));
        }
        let pills_inherit = value("pillsInherit") == Some(1.0);
        let name = [ThemeName::Clear, ThemeName::Acrylic, ThemeName::Liquid, ThemeName::Flat][n];
        let flat = if name == ThemeName::Flat { (values, pills_inherit) } else { Theme::parse("flat", (|_| None) as fn(&str) -> Option<f64>).flat };
        Theme { name, values, pills_inherit, flat, pill_color: None, base: None }
    }

    // The same settings object's Flat values (theme.flat), for as_flat
    pub fn with_flat(self, value: impl Fn(&str) -> Option<f64>) -> Self {
        Theme { flat: Theme::parse("flat", value).flat, ..self }
    }

    // Flat in its own Flat values: what the theme wears where the desktop can't be blurred (comp.rs); the theme picked
    // stays this one
    pub fn as_flat(&self) -> Theme {
        Theme { name: ThemeName::Flat, values: self.flat.0, pills_inherit: self.flat.1, ..*self }
    }

    // A value of the theme's; one it doesn't have is 0
    pub fn get(&self, key: &str) -> f32 {
        THEMES[self.name as usize].1.iter().position(|r| r.0 == key).map_or(0.0, |i| self.values[i])
    }

    // What comp.rs draws. `scale`: device px per logical px. The blur: the system's (HOST_BLUR),
    // beyond it an extra blur adds to it (as a root sum of squares).
    pub fn glass(&self, surface: Surface, scale: f32) -> Glass {
        if surface == Surface::Note {
            // Over white: (1 - sheen) * (1 - a * (1 - tint)) + sheen <= NOTE_LEVEL. Flat is opaque already.
            let mut g = self.glass(Surface::Panel, scale);
            g.highlight = g.highlight.min(NOTE_SHEEN);
            let [_, r, green, b] = g.tint.map(|v| v as f32 / 255.0);
            let least = if self.base.is_some_and(|b| b.light) {
                (1.0 - NOTE_LEVEL) / r.min(green).min(b)
            } else {
                (1.0 - NOTE_LEVEL) / ((1.0 - g.highlight) * (1.0 - r.max(green).max(b)))
            };
            g.tint[0] = g.tint[0].max((least.min(1.0) * 255.0).ceil() as u8);
            return g;
        }
        let light = surface == Surface::LightPanel;
        // the pills' own values (pillTint, pillLight) unless they inherit the panel's
        let pill = surface == Surface::Pill && !self.pills_inherit;
        // the pills' colour, inheriting or not (Flat keeps its hue and saturation at the pills' light)
        let color = self.pill_color.filter(|_| surface == Surface::Pill);
        let pct = |v: f32| (v / 100.0 * 255.0).round() as u8;
        let edge = if light || self.base.is_some_and(|b| b.light) { 0 } else { 255 };
        let border = [pct(self.get("border")), edge, edge, edge];
        let shadow = self.get("shadow") / 100.0;
        if self.name == ThemeName::Flat {
            let l = self.get("light");
            let (h, s) = color.map_or((30.0, 3.0), hue_sat);
            let own = || if light { hsl(45.0, 23.0, 97.0 - (l - 11.0) / 2.0) } else { hsl(h, s, if pill { self.get("pillLight") } else { l }) };
            let [r, g, b] = self.base.filter(|_| color.is_none()).map_or_else(own, |b| b.rgb);
            return Glass { tint: [255, r, g, b], frost: (0.0, 0.0), sat: 1.0, border, rim: 0.0, highlight: 0.0, shadow };
        }
        // A dark base colour, a light panel's its own; Clear's is black, its light panel at CLEAR_LIGHT
        let clear = self.name == ThemeName::Clear;
        let [r, g, b] = if let Some(c) = color {
            c
        } else if let Some(base) = self.base {
            base.rgb
        } else if light {
            [0xF5, 0xF3, 0xEE]
        } else if clear {
            [0, 0, 0]
        } else {
            [0x1E, 0x1D, 0x1C]
        };
        let bright = light || !pill && self.base.is_some_and(|b| b.light);
        let tint = if bright && clear { CLEAR_LIGHT } else { self.get(if pill { "pillTint" } else { "tint" }) };
        let blur = self.get("blur").max(HOST_BLUR);
        let frost = (1.0, (blur * blur - HOST_BLUR * HOST_BLUR).sqrt() * scale);
        Glass {
            tint: [pct(tint), r, g, b],
            frost,
            sat: if clear { 1.0 } else { self.get("sat") / 100.0 },
            border,
            rim: self.get("rim") / 100.0,
            highlight: self.get("highlight") / 100.0,
            shadow,
        }
    }
}

// The named look (settings looks[].id) a pill wears: its own lookId ("global": the theme), else its ring's, else none
// (the theme). An id with no look (deleted, or a shared pill's from another PC) counts as unset. ring: the ring's lookId;
// for the ring itself pass pill None. settings/rings.js lookOf the same (tests/fixtures/look-resolve.json).
pub fn look_id<'a>(pill: Option<&'a str>, ring: Option<&'a str>, known: impl Fn(&str) -> bool) -> Option<&'a str> {
    match pill {
        Some("global") => None,
        Some(id) if known(id) => Some(id),
        _ => ring.filter(|id| *id != "global" && known(id)),
    }
}

// CSS hsl(): hue in degrees, saturation and lightness in %
fn hsl(h: f32, s: f32, l: f32) -> [u8; 3] {
    let (s, l) = (s / 100.0, l / 100.0);
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        ((l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0).round() as u8
    };
    [f(0.0), f(8.0), f(4.0)]
}

// An rgb's hue in degrees and saturation in %, as hsl() takes them (grey: 0, 0)
fn hue_sat(c: [u8; 3]) -> (f32, f32) {
    let [r, g, b] = c.map(|v| v as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0);
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, d / (1.0 - (max + min - 1.0).abs()) * 100.0)
}

// A slot's place in the ring's order ("11"…"48" past SLOTS, written plainly); an unknown one comes after them all
pub fn slot_rank(slot: &str) -> usize {
    let number = || slot.parse::<usize>().ok().filter(|n| !slot.starts_with(['0', '+']) && (SLOTS.len() + 1..=SLOT_MAX).contains(n));
    SLOTS.iter().position(|s| *s == slot).or_else(|| number().map(|n| n - 1)).unwrap_or(SLOT_MAX)
}

// Rank i's slot name (slot_rank's inverse up to SLOT_MAX)
pub fn slot_name(i: usize) -> String {
    SLOTS.get(i).map_or_else(|| (i + 1).to_string(), |s| s.to_string())
}

// How many pills a ring of this formation holds: a hexagon its three rings of cells (6 + 12 + 18), a square its three
// (8 + 16 + 24), the rest SLOTS
pub fn ring_max(f: Formation) -> usize {
    match f {
        Formation::Hexagon => 36,
        Formation::Square => 48,
        _ => SLOTS.len(),
    }
}

// The line a ring of these pills is laid out on, if any: a column always; a row only when every pill is an icon-only
// circle (narrower than a pill), else it is the circle (the setting stays: icons only again, it is a row again)
pub fn ring_line(pills: &[f32], look: &RingLook) -> Option<Line> {
    match look.formation {
        Formation::Column => Some(Line::Column),
        Formation::Row if pills.iter().all(|w| *w < look.w) => Some(Line::Row),
        _ => None,
    }
}

// The grid a ring of these pills is laid out on, if any: as a row, only when every pill is an icon-only circle, else it
// is the circle; past SLOTS (more than a circle holds) a grid whatever the pills, so a label among them keeps it one
pub fn ring_grid(pills: &[f32], look: &RingLook) -> Option<Grid> {
    let round = pills.len() > SLOTS.len() || pills.iter().all(|w| *w < look.w);
    match look.formation {
        Formation::Hexagon if round => Some(Grid::Hexagon),
        Formation::Square if round => Some(Grid::Square),
        _ => None,
    }
}

// How many cells a grid's first `rings` rings hold: ring k a honeycomb's 6k, a square's 8k
fn grid_cells(grid: Grid, rings: usize) -> usize {
    let per = if grid == Grid::Hexagon { 6 } else { 8 };
    per * rings * (rings + 1) / 2
}

// Cell i of a grid round its empty middle, in steps (neighbours' centres 1 apart), clockwise from the top, ring by ring.
// A honeycomb's ring k: its corners k out, 60° apart from the top, k cells along each side from one corner to the next.
// A square's ring k: from (0, −k) right to its corner, then down, left, up and right round its sides, one cell a step.
fn grid_cell(grid: Grid, i: usize) -> (f64, f64) {
    let per = if grid == Grid::Hexagon { 6 } else { 8 };
    let (mut k, mut j) = (1, i);
    while j >= per * k {
        j -= per * k;
        k += 1;
    }
    match grid {
        Grid::Hexagon => {
            let corner = |m: usize| {
                let a = (m as f64 * 60.0 - 90.0).to_radians();
                (k as f64 * a.cos(), k as f64 * a.sin())
            };
            let (a, b, t) = (corner(j / k), corner(j / k + 1), (j % k) as f64 / k as f64);
            (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1))
        }
        Grid::Square => {
            let (k, j) = (k as i64, j as i64);
            let (x, y) = match j {
                j if j <= k => (j, -k),
                j if j <= 3 * k => (k, j - 2 * k),
                j if j <= 5 * k => (4 * k - j, k),
                j if j <= 7 * k => (-k, 6 * k - j),
                j => (j - 8 * k, -k),
            };
            (x as f64, y as f64)
        }
    }
}

// The first n cells' centres for these pills: a step is the widest pill's diameter and the gap, so neighbours touch with
// the gap between them and the middle cell, one icon across, is empty. f64, as settings/rings.js gridCell.
fn grid_layout(grid: Grid, pills: &[f32], look: &RingLook, n: usize) -> Vec<(f32, f32)> {
    let step = pills.iter().fold(0.0f32, |m, w| m.max(*w)) as f64 + look.gap as f64;
    let snap = |v: f64| if v.abs() < 1e-6 { 0.0 } else { (v * step) as f32 }; // (cos -90° is 6e-17, not 0)
    (0..n).map(|i| grid_cell(grid, i)).map(|(x, y)| (snap(x), snap(y))).collect()
}

// The circle's centres, clockwise from the top: every pill's inner edge on one round middle, neighbours an even gap apart
// all round, so the middle reads round however wide the pills are (centres on an oval leave a tall slot between wide
// pills). 2, 6 and 10 put a pair either side of the top, other counts one pill on it. The
// middle is TAP_R + gap at least and, from 5 pills, half a pill's width plus half its height (fewer ramp up to it; the
// look's Middle takes that share of it), so a few wide pills don't bunch into a band; past that it grows only when the
// gap needs it. A pill is a stadium: a flat run ±a through its centre grown by r (an icon-only circle has no run). f64
// throughout, as settings/rings.js ringCircle.
// `start`: pill 0's angle instead (a sub ring turned toward its parent, back_slot; the editor has no such ring).
fn ring_circle(pills: &[f32], look: &RingLook, start: Option<f64>) -> Vec<(f32, f32)> {
    use std::f64::consts::PI;
    let n = pills.len();
    let (g, lw, lh) = (look.gap as f64, look.w as f64, look.h as f64);
    let widths: Vec<f64> = pills.iter().map(|w| *w as f64).collect();
    let run: Vec<f64> = widths.iter().map(|w| if *w < lw { 0.0 } else { (w - lh) / 2.0 }).collect();
    let rad: Vec<f64> = widths.iter().map(|w| if *w < lw { w / 2.0 } else { lh / 2.0 }).collect();
    let max = |v: &[f64]| v.iter().fold(f64::NEG_INFINITY, |m, x| m.max(*x));
    // pill i's centre at angle t when its edge touches a middle of radius r: on the stadium of run a and radius r + its own
    let at = |i: usize, t: f64, r: f64| {
        let (a, q, c, s) = (run[i], r + rad[i], t.cos(), t.sin());
        let d = if q * c.abs() <= a * s.abs() { q / s.abs() } else { a * c.abs() + (q * q - a * a * s * s).sqrt() };
        (d * c, d * s)
    };
    let gap = |i: usize, p: (f64, f64), j: usize, q: (f64, f64)| {
        let (dx, dy) = (((p.0 - q.0).abs() - run[i] - run[j]).max(0.0), p.1 - q.1);
        (dx * dx + dy * dy).sqrt() - rad[i] - rad[j]
    };
    // the angles round a middle of radius r, each pill at the first angle gg clear of the one before, pill 0's again last;
    // stop: cut short once an angle is a full turn past pill 0's (they only grow, so the walk closes)
    let walk = |r: f64, gg: f64, stop: bool| {
        let mut t0 = start.unwrap_or(-PI / 2.0);
        if n % 4 == 2 && start.is_none() {
            // pill 0 right of the top, gg from its mirror image
            let (dx, q) = ((rad[0] + gg / 2.0).max(0.0), r + rad[0]);
            t0 = if dx >= q { 0.0 } else { (-(q * q - dx * dx).sqrt()).atan2(run[0] + dx) };
        }
        let mut ts = vec![t0];
        for k in 1..=n {
            let (i, j) = (k - 1, k % n);
            let p = at(i, ts[i], r);
            let (mut lo, mut hi) = (ts[i], ts[i] + PI);
            if gap(i, p, j, at(j, hi, r)) >= gg {
                for _ in 0..48 {
                    let m = (lo + hi) / 2.0;
                    if gap(i, p, j, at(j, m, r)) >= gg {
                        hi = m
                    } else {
                        lo = m
                    }
                }
            }
            ts.push(hi);
            if stop && hi >= t0 + 2.0 * PI {
                break;
            }
        }
        ts
    };
    // the even gap round a middle of radius r: the one whose walk closes on pill 0. With least it stops once its bounds
    // tell whether it is at least that (lo only grows, hi only falls): the same answer, sooner. settings rings.js the same.
    let even_gap = |r: f64, least: Option<f64>| {
        let (mut lo, mut hi) = (-2.0 * max(&rad), 2.0 * r + 2.0 * max(&widths));
        for _ in 0..48 {
            if matches!(least, Some(l) if lo >= l || hi < l) {
                break;
            }
            let m = (lo + hi) / 2.0;
            let ts = walk(r, m, true);
            if ts[ts.len() - 1] >= ts[0] + 2.0 * PI {
                hi = m
            } else {
                lo = m
            }
        }
        lo
    };
    let reach: Vec<f64> = widths.iter().zip(&rad).map(|(w, r)| w / 2.0 + r).collect();
    let mut r = (TAP_R as f64 + g).max((n - 1).min(4) as f64 / 4.0 * look.middle.share() * max(&reach));
    let pos: Vec<(f64, f64)> = if n == 1 {
        vec![at(0, start.unwrap_or(-PI / 2.0), r)]
    } else {
        let mut gg = even_gap(r, None);
        if gg < g {
            // too many for this middle: the smallest middle whose even gap is the gap
            let (mut lo, mut hi) = (r, r + n as f64 * max(&widths));
            for _ in 0..40 {
                let m = (lo + hi) / 2.0;
                if even_gap(m, Some(g)) >= g {
                    hi = m
                } else {
                    lo = m
                }
            }
            r = hi;
            gg = g.max(even_gap(r, None));
        }
        walk(r, gg, false)[..n].iter().enumerate().map(|(i, t)| at(i, *t, r)).collect()
    };
    let snap = |v: f64| if v.abs() < 1e-6 { 0.0 } else { v as f32 }; // (cos -90° is 6e-17, not 0)
    pos.iter().map(|p| (snap(p.0), snap(p.1))).collect()
}

// Each pill's centre from the widths of the ring's pills in ring order: evenly around the ring, whatever the count.
// The circle: round a round middle (ring_circle). A row or a column (ring_line): one line through the centre,
// centred on it, the gap apart, in ring order left to right or top to bottom. A hexagon or a square (ring_grid): cells
// round an empty middle (grid_layout). Then every pill moves out by the look's spread (the circle's distance).
pub fn ring_layout(pills: &[f32], look: &RingLook) -> Vec<(f32, f32)> {
    let n = pills.len();
    if n == 0 {
        return Vec::new();
    }
    let g = look.gap;
    let mut pos: Vec<(f32, f32)>;
    if let Some(line) = ring_line(pills, look) {
        // Each pill's length along the line: a row's are its widths, a column's its heights (an icon-only circle's icon_d)
        let size: Vec<f32> = match line {
            Line::Row => pills.to_vec(),
            Line::Column => pills.iter().map(|w| if *w < look.w { look.icon_d() } else { look.h }).collect(),
        };
        pos = line_layout(&size, g, line);
    } else if let Some(grid) = ring_grid(pills, look) {
        pos = grid_layout(grid, pills, look, n);
    } else {
        pos = ring_circle(pills, look, None);
    }
    push_out(&mut pos, look.spread());
    pos
}

// Pills `size` long along a line through the centre, centred on it, `gap` apart, in order left to right or top to
// bottom: their centres (ring_layout's row and column; a sub ring beside a row or a column, beside)
pub fn line_layout(size: &[f32], gap: f32, line: Line) -> Vec<(f32, f32)> {
    let mut at = -(size.iter().sum::<f32>() + gap * size.len().saturating_sub(1) as f32) / 2.0;
    size.iter()
        .map(|s| {
            let c = at + s / 2.0;
            at += s + gap;
            if line == Line::Row {
                (c, 0.0)
            } else {
                (0.0, c)
            }
        })
        .collect()
}

// Every centre `distance` further from the ring's centre (one on it stays)
fn push_out(pos: &mut [(f32, f32)], distance: f32) {
    if distance > 0.0 {
        for p in pos {
            let r = p.0.hypot(p.1);
            if r > 0.0 {
                *p = (p.0 + distance * p.0 / r, p.1 + distance * p.1 / r);
            }
        }
    }
}

// --- Picking in a held ring: sub rings and dragging past (app.rs hover_tick; Kando's marking mode, see
// Rondell.notices.txt) ---

// settings rings[].pick (ringPick is the template; store.rs normalize and settings/rings.js normRingPick read it the same way).
// `hover`/`hover_ms` are the sub ring's own: a folder pill in a held ring opens this ring once the hover rests on it
// `hover_ms` (sub "hover"), or only on release ("release"). `past` (logical px, 0 = off) is for the ring's own pills:
// dragging that far past a pill's outer edge picks it. Held as a sub ring, its ways back to the ring it came from:
// `back_swipe` moving the pointer back that way (swipe_way, RingPicker::with_swipe), `back_arrow` a back pill
// toward it (back_slot), `back_centre` resting in the centre for hover_ms (hover only; a sphere always,
// App::show_ring)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RingPick {
    pub hover: bool,
    pub hover_ms: u32,
    pub past: f32,
    pub back_swipe: bool,
    pub back_arrow: bool,
    pub back_centre: bool,
}

impl Default for RingPick {
    fn default() -> Self {
        RingPick { hover: true, hover_ms: 300, past: 0.0, back_swipe: true, back_arrow: false, back_centre: false }
    }
}

impl RingPick {
    // From the ring command's "pick"; hoverMs 100–1500 in steps of 50, past 0 or 10–150, `back` backSwipe, backArrow,
    // backCentre; missing: the default
    pub fn parse(sub: &str, hover_ms: Option<f64>, past: Option<f64>, back: [Option<bool>; 3]) -> Self {
        let d = RingPick::default();
        let ok = |v: Option<f64>| v.filter(|v| v.is_finite());
        RingPick {
            hover: sub != "release",
            hover_ms: ok(hover_ms).map_or(d.hover_ms, |v| ((v / 50.0).round() * 50.0).clamp(100.0, 1500.0) as u32),
            past: ok(past).map(f64::round).map_or(d.past, |v| if v <= 0.0 { 0.0 } else { v.clamp(10.0, 150.0) as f32 }),
            back_swipe: back[0].unwrap_or(d.back_swipe),
            back_arrow: back[1].unwrap_or(d.back_arrow),
            back_centre: back[2].unwrap_or(d.back_centre),
        }
    }
}

// A held sub ring's back arrow (settings pick.backArrow), or the empty place swipe back leaves: one more slot, the size
// its pills are (a circle when all are), toward the ring it came from (`toward`, logical px from its centre). The circle
// lays the n + 1 out from the count (ring_circle, N23) turned so the slot's centre is that way, the pills in the others
// in ring order. A row
// or a column, which have no directions, keeps its pills where they are (the cursor where the editor shows it) and puts
// it past the end on that side as far as the two pills there are apart (a lone pill: a gap). A grid keeps its pills in
// their cells and puts it in the free cell nearest that way (a tie: the earlier cell). Its index among the n + 1 centres and its
// width. Only App::show_ring draws it: the editor's preview (rings.js ringLayout, N17) has no parent.
pub fn back_slot(widths: &[f32], look: &RingLook, toward: (f32, f32)) -> (usize, f32, Vec<(f32, f32)>) {
    let w = if widths.iter().all(|w| *w < look.w) { look.icon_d() } else { look.w };
    if let Some(grid) = ring_grid(widths, look) {
        let n = widths.len();
        // the first two rings' cells (up to SLOTS pills: the arrow stays near them), past that the pills' rings and one
        // more, so any way has a free cell (the arrow counts in the step: with no pills a step of the gap alone would put
        // it on the cursor)
        let rings = if n <= SLOTS.len() { 2 } else { (1..).find(|&k| grid_cells(grid, k) >= n).unwrap_or(1) + 1 };
        let mut pos = grid_layout(grid, &[widths, &[w]].concat(), look, grid_cells(grid, rings));
        let off = |c: (f32, f32)| wrap_angle(c.1.atan2(c.0) - toward.1.atan2(toward.0)).abs();
        // (a second ring's corner is in line with a first ring's cell: a tie within SWIPE_TIE)
        let k = (n..pos.len())
            .min_by(|&a, &b| if (off(pos[a]) - off(pos[b])).abs() <= SWIPE_TIE { a.cmp(&b) } else { off(pos[a]).total_cmp(&off(pos[b])) })
            .unwrap_or(n);
        pos.swap(n, k);
        pos.truncate(n + 1);
        return (n, w, pos);
    }
    if let (Some(line), Some(&first)) = (ring_line(widths, look), widths.first()) {
        let n = widths.len();
        let mut pos = ring_layout(widths, look);
        let at = |p: (f32, f32)| if line == Line::Row { p.0 } else { p.1 };
        // a slot's length along the line
        let len = |v: f32| match line {
            Line::Row => v,
            Line::Column if v < look.w => look.icon_d(),
            Line::Column => look.h,
        };
        let (k, end, next, s) = if at(toward) < 0.0 { (0, 0, 1, -1.0) } else { (n, n - 1, n.saturating_sub(2), 1.0) };
        // (the gap there is the centres' step less the two half lengths)
        let step = match n {
            1 => len(first) / 2.0 + look.gap + len(w) / 2.0,
            _ => (at(pos[end]) - at(pos[next])).abs() + (len(w) - len(widths[next])) / 2.0,
        };
        let c = at(pos[end]) + s * step;
        pos.insert(k, if line == Line::Row { (c, 0.0) } else { (0.0, c) });
        return (k, w, pos);
    }
    // its place in ring order: the one of n + 1 even places nearest that way (a tie: the clockwise one, so a hair never
    // moves the pills a place); then the walk starts from it centred on that way (ring_circle's start)
    let n = widths.len();
    let phi = toward.1.atan2(toward.0);
    let even = ring_layout(&vec![w; n + 1], look);
    let off = |k: usize| wrap_angle(even[k].1.atan2(even[k].0) - phi);
    let near = (0..=n).map(|k| off(k).abs()).fold(f32::INFINITY, f32::min);
    let k = (0..=n)
        .filter(|&k| off(k).abs() <= near + SWIPE_TIE)
        .min_by(|&a, &b| (off(a) < 0.0).cmp(&(off(b) < 0.0)).then(off(a).abs().total_cmp(&off(b).abs())))
        .unwrap_or(0);
    let mut all = widths.to_vec();
    all.insert(k, w);
    all.rotate_left(k);
    let mut pos = ring_circle(&all, look, Some(phi as f64));
    push_out(&mut pos, look.spread());
    pos.rotate_right(k);
    (k, w, pos)
}

// --- A held sub ring beside its parent (App::show_ring's nav "in"; the parent stays, dimmed) ---

// How a ring lies for the sub rings that open beside it: round its centre (a circle, a hexagon, a square, a half circle
// beside its own parent), along a row or down a column
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placed {
    Circle,
    Row,
    Column,
}

// A ring laid out by its look (ring_layout): its line, else round its centre; a sphere none (App::beside_of takes it as
// round its centre, clear of its whole box)
pub fn placed_of(widths: &[f32], look: &RingLook) -> Option<Placed> {
    match (look.formation, ring_line(widths, look)) {
        (Formation::Sphere, _) => None,
        (_, Some(Line::Row)) => Some(Placed::Row),
        (_, Some(Line::Column)) => Some(Placed::Column),
        _ => Some(Placed::Circle),
    }
}

// Whether a held sub ring opens beside its parent (where there's room) or in its place: its own pick.beside, else on;
// never beside a sphere (not yet: Settings shows the switch off and disabled there)
pub fn opens_beside(own: Option<bool>, parent: Formation) -> bool {
    parent != Formation::Sphere && own.unwrap_or(true)
}

// A sub ring beside a ring round its centre: its n pills on the half of the circle 2n of them make (ring_circle, the
// gap rule as there) that is centred on `phi` (radians: away from the parent), pushed out by the look's spread. Wide
// pills lie level, so their walk isn't even in angle: it is turned once more by how far its two ends miss `phi`.
pub fn half_circle(widths: &[f32], look: &RingLook, phi: f32) -> Vec<(f32, f32)> {
    use std::f64::consts::PI;
    let n = widths.len();
    if n == 0 {
        return Vec::new();
    }
    let all = [widths, widths].concat();
    let lay = |start: f64| {
        let mut pos = ring_circle(&all, look, Some(start));
        pos.truncate(n);
        pos
    };
    let start = phi as f64 - PI / 2.0 + PI / (2 * n) as f64;
    let mut pos = lay(start);
    let unit = |p: (f32, f32)| (p.0 / p.0.hypot(p.1), p.1 / p.0.hypot(p.1));
    let (a, b) = (unit(pos[0]), unit(pos[n - 1]));
    let miss = wrap_angle(phi - (a.1 + b.1).atan2(a.0 + b.0));
    if n > 1 && miss.abs() > 1e-4 {
        pos = lay(start + miss as f64);
    }
    push_out(&mut pos, look.spread());
    pos
}

// Where a sub ring goes beside its parent (beside): its centre (the overlay's logical px), each pill's centre from there,
// the way it lies from the parent (a unit vector) and how it lies itself
#[derive(Clone, Debug, PartialEq)]
pub struct Beside {
    pub origin: (f32, f32),
    pub centres: Vec<(f32, f32)>,
    pub away: (f32, f32),
    pub kind: Placed,
}

// The ways tried beside a ring round its centre, turned from straight out (degrees), and how far out (px, in steps)
const BESIDE_TURNS: [f32; 7] = [0.0, 30.0, -30.0, 60.0, -60.0, 90.0, -90.0];
const BESIDE_REACH: f32 = 600.0;
const BESIDE_STEP: f32 = 2.0;

// A sub ring of pills `sizes` (w × h) opened from the folder pill `folder` (x, y, w, h) of a ring that lies as `parent`
// says round its centre, beside it, clear by the look's gap of every pill on screen (`obstacles`: the parent's and the
// rings it is beside) and inside `area` (left, top, right, bottom); logical px. The parent's shape decides, not the
// sub ring's formation (its look's sizes, gap and distance still apply): round a centre, a half circle facing away
// from the parent's centre through the folder, moved out from the folder until it clears (so a grid's comes out past
// its outer cells), else turned 30°, 60°, 90° either way; beside a row, a row a gap above or below it, beside a column,
// a column a gap left or right of it, on the side of the line the pointer opened it from (`at`; on the line or None:
// below, right), else the other, centred on the folder and slid along into the area. That side keeps the way from
// there to every sub pill off the parent and pointing back (RingPicker::with_beside) the way to the parent. None: no
// room (the sub ring replaces its parent).
pub fn beside(
    obstacles: &[(f32, f32, f32, f32)],
    parent: (Placed, (f32, f32)),
    folder: (f32, f32, f32, f32),
    at: Option<(f32, f32)>,
    sizes: &[(f32, f32)],
    look: &RingLook,
    area: (f32, f32, f32, f32),
) -> Option<Beside> {
    let (fx, fy) = (folder.0 + folder.2 / 2.0, folder.1 + folder.3 / 2.0);
    let (l, t, r, b) = area;
    // pill i centred at c: inside the area, and the gap or more from every obstacle
    let clear = |c: (f32, f32), (w, h): (f32, f32)| {
        let (x0, y0, x1, y1) = (c.0 - w / 2.0, c.1 - h / 2.0, c.0 + w / 2.0, c.1 + h / 2.0);
        x0 >= l
            && y0 >= t
            && x1 <= r
            && y1 <= b
            && obstacles.iter().all(|&(ox, oy, ow, oh)| ((ox - x1).max(x0 - ox - ow).max(0.0)).hypot((oy - y1).max(y0 - oy - oh).max(0.0)) >= look.gap)
    };
    let fits = |o: (f32, f32), pos: &[(f32, f32)]| pos.iter().zip(sizes).all(|(p, &s)| clear((o.0 + p.0, o.1 + p.1), s));
    let (kind, (px, py)) = parent;
    match kind {
        Placed::Circle => {
            let (dx, dy) = (fx - px, fy - py);
            let out = if dx.hypot(dy) < 1e-3 { -std::f32::consts::FRAC_PI_2 } else { dy.atan2(dx) };
            let widths: Vec<f32> = sizes.iter().map(|s| s.0).collect();
            BESIDE_TURNS.iter().find_map(|turn| {
                let phi = out + turn.to_radians();
                let u = (phi.cos(), phi.sin());
                let centres = half_circle(&widths, look, phi);
                (0..=(BESIDE_REACH / BESIDE_STEP) as u32)
                    .map(|k| k as f32 * BESIDE_STEP)
                    .map(|s| (fx + s * u.0, fy + s * u.1))
                    .find(|&o| fits(o, &centres))
                    .map(|origin| Beside { origin, centres: centres.clone(), away: u, kind: Placed::Circle })
            })
        }
        kind => {
            let (line, row) = if kind == Placed::Row { (Line::Row, true) } else { (Line::Column, false) };
            let (along, across): (Vec<f32>, Vec<f32>) = sizes.iter().map(|&(w, h)| if row { (w, h) } else { (h, w) }).unzip();
            let centres = line_layout(&along, look.gap, line);
            let half = (along.iter().sum::<f32>() + look.gap * along.len().saturating_sub(1) as f32) / 2.0;
            let off = (if row { folder.3 } else { folder.2 } + across.iter().fold(0.0f32, |m, v| m.max(*v))) / 2.0 + look.gap;
            let lean = at.map_or(0.0, |(x, y)| if row { y - fy } else { x - fx });
            let sides = if lean < 0.0 { [-1.0f32, 1.0] } else { [1.0, -1.0] };
            sides.into_iter().find_map(|side| {
                let origin = if row { (fx.min(r - half).max(l + half), fy + side * off) } else { (fx + side * off, fy.min(b - half).max(t + half)) };
                let away = if row { (0.0, side) } else { (side, 0.0) };
                fits(origin, &centres).then(|| Beside { origin, centres: centres.clone(), away, kind })
            })
        }
    }
}

// The angle a pill's centre is at round the ring's centre, and how far the pill (a w × h stadium about it: the hull of
// its two end circles) reaches either side of that as seen from the ring's centre (radians; None: it covers the centre)
fn angle_span(c: (f32, f32), w: f32, h: f32) -> Option<(f32, f32, f32)> {
    let a = c.1.atan2(c.0);
    let (r, run) = (w.min(h) / 2.0, (w - h).abs() / 2.0);
    let ends = if w >= h { [(c.0 - run, c.1), (c.0 + run, c.1)] } else { [(c.0, c.1 - run), (c.0, c.1 + run)] };
    let (mut lo, mut hi) = (0.0f32, 0.0f32);
    for (x, y) in ends {
        let d = x.hypot(y);
        if d <= r {
            return None;
        }
        let (off, half) = (wrap_angle(y.atan2(x) - a), (r / d).asin());
        (lo, hi) = (lo.min(off - half), hi.max(off + half));
    }
    Some((a, lo, hi))
}

// An angle in -π..π
fn wrap_angle(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (a + PI).rem_euclid(TAU) - PI
}

// Two of back_slot's even places this near alike that way (radians) are a tie: the clockwise one is taken
const SWIPE_TIE: f32 = 0.05;

// Swipe back's way on a circle sub ring (settings pick.backSwipe, RingPicker::with_swipe). The sub ring is the editor's
// (ring_layout, as rings.js ringLayout shows it: N17; it never turns or leaves a place empty), so the way goes toward
// the ring it came from (`toward`, an angle; App::show_ring takes it from the folder pill) while that keeps clear of
// its pills (centre, w, h) by 90° / (n + 1), else through the middle of the gap between two of them, as seen from the
// centre, nearest that way (one pill: opposite it; a tie: the clockwise one). Its angle and the room it keeps clear.
pub fn swipe_way(pills: &[((f32, f32), f32, f32)], toward: f32) -> (f32, f32) {
    use std::f32::consts::{PI, TAU};
    let room = |dir: f32| way_clear(pills.iter().copied(), dir);
    if room(toward) >= PI / (pills.len() + 1) as f32 / 2.0 {
        return (toward, room(toward));
    }
    // each pill's edges (anticlockwise, clockwise), in clockwise order
    let mut spans: Vec<(f32, f32)> = pills.iter().filter_map(|&(c, w, h)| angle_span(c, w, h)).map(|(at, lo, hi)| (at + lo, at + hi)).collect();
    spans.sort_by(|a, b| a.0.rem_euclid(TAU).total_cmp(&b.0.rem_euclid(TAU)));
    let n = spans.len();
    let off = |m: f32| wrap_angle(m - toward);
    let way = (0..n)
        .filter_map(|i| {
            let (end, start) = (spans[i].1, spans[(i + 1) % n].0);
            let gap = if n == 1 { TAU - (end - start) } else { wrap_angle(start - end) };
            (gap > 0.0).then(|| wrap_angle(end + gap / 2.0))
        })
        .min_by(
            |&a, &b| if (off(a).abs() - off(b).abs()).abs() <= SWIPE_TIE { (off(a) < 0.0).cmp(&(off(b) < 0.0)) } else { off(a).abs().total_cmp(&off(b).abs()) },
        )
        .unwrap_or(toward);
    (way, room(way))
}

// How far the way `dir` keeps clear of these pills (centre, w, h) as seen from the ring's centre (radians; 0: it runs
// into one; one over the centre doesn't count: angle_span)
fn way_clear(pills: impl Iterator<Item = ((f32, f32), f32, f32)>, dir: f32) -> f32 {
    pills
        .filter_map(|(c, w, h)| angle_span(c, w, h))
        .map(|(at, lo, hi)| {
            let off = wrap_angle(dir - at);
            if off < lo {
                lo - off
            } else if off > hi {
                off - hi
            } else {
                0.0
            }
        })
        .fold(f32::INFINITY, f32::min)
}

// A ring pill as the picker sees it: its rect (x, y, w, h in the overlay's px), whether it opens a sub ring and, for a
// folder, how: on hover after `hover_ms`, or only on release (its sub ring's pick)
#[derive(Clone, Copy, Debug)]
pub struct PickPill {
    pub rect: (f32, f32, f32, f32),
    pub folder: bool,
    pub hover: bool,
    pub hover_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickAct {
    Pick(usize),                // dragged past a pill: it runs, as on release
    OpenSub(usize, (f32, f32)), // a folder pill's sub ring opens, centred there
    Back,                       // a sub ring's way back taken (swipe, arrow, centre): the ring it came from opens again
}

// A held sub ring beside its parent (beside, RingPicker::with_beside): the parent's pills (x, y, w, h in the overlay's
// px), which of them is the folder it came from, and the way to the parent (a unit vector)
#[derive(Clone, Debug, PartialEq)]
pub struct BesideBack {
    pub parent: Vec<(f32, f32, f32, f32)>,
    pub folder: Option<usize>,
    pub toward: (f32, f32),
}

// Whether p is inside the pill (x, y, w, h): a stadium, its short ends round
fn in_pill((x, y, w, h): (f32, f32, f32, f32), p: (f32, f32)) -> bool {
    let r = w.min(h) / 2.0;
    let (qx, qy) = (p.0.clamp(x + r, (x + w - r).max(x + r)), p.1.clamp(y + r, (y + h - r).max(y + r)));
    (p.0 - qx).hypot(p.1 - qy) <= r
}

// Where a held sub ring `b` beside its parent (centre `centre`) picks from (App::show_ring): where it opened (`at`),
// drawn back to its folder's centre `folder` along the way out if it opened past that. Opened by a drag far past, the
// pointer is out beyond its pills, which from there all lie in a narrow cone back toward the folder; opened by a hover
// short of the folder, from the folder the pointer would already point at the parent. The way out: a circle's before any
// turn (beside's: from the centre through the folder), as the drag went; a line's side.
pub fn beside_pick_at(at: (f32, f32), folder: (f32, f32), centre: (f32, f32), b: &Beside) -> (f32, f32) {
    let (dx, dy) = if b.kind == Placed::Circle { (folder.0 - centre.0, folder.1 - centre.1) } else { b.away };
    let l = dx.hypot(dy);
    if l < 1e-3 {
        return at;
    }
    let past = ((at.0 - folder.0) * dx + (at.1 - folder.1) * dy).max(0.0) / l;
    (at.0 - dx / l * past, at.1 - dy / l * past)
}

// One tick: the hovered pill, how far a dwell has run (0–1; on a folder pill, or the centre of a sub ring) and what it
// does; `back`: the hover is on the back arrow (no pill is)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickStep {
    pub hovered: Option<usize>,
    pub dwell: Option<f32>,
    pub act: Option<PickAct>,
    pub back: bool,
}

// A held ring's picking, fed the pointer and the time each tick. The hover is the usual rule: the pill under the pointer,
// else the one in its direction from the centre outside the dead zone (pie_pick). On top of it:
// - hover (each folder pill's own, from its sub ring's pick): the hover resting on it for its hover_ms opens its sub ring
//   at the pointer; in a sub ring whose own pick is hover with backCentre (`back`), resting in the centre's dead zone
//   (once the pointer has left it) for its hover_ms goes back;
// - past (the ring's pick): once the pointer is further from the centre than the hovered pill's outer edge + past, it's picked; a folder
//   opens its sub ring on that circle where the pointer crossed it (Kando: P = S + dir · (L + R)).
// A pill that acted (and the one a Back returns to) doesn't act again until the hover leaves it.
// Left open for clicking (`free`: a tap, or a sub ring opened on release) only `past` acts, moving the pointer with
// nothing held; a folder dragged past is picked as a click would, so its sub ring opens for clicking too.
// A row or a column (`line`) has no directions to pick by: outside the dead zone the hover is the pill nearest the
// pointer along the line (moving across it keeps the pill there; the cursor may start on the middle pill of an odd
// count, which the dead zone keeps from being hovered at once), and dragging past is `past` out of the hovered pill's
// box, across the line or beyond the line's end.
// A grid (`grid`) has neither: outside the dead zone the hover is the pill whose centre is nearest the pointer, and
// dragging past is the circle's, except over a pill another lies beyond that way (dragging on reaches that one).
// A sub ring's back arrow (`way_back`, back_slot) is hovered as a pill is; entered, it goes back as the ring picks: once
// the hover rests on it hover_ms (hover), dragged past (past) or, with backSwipe, out past its outer edge; never left
// open for clicking (no press to go back with).
// Swipe back without the arrow (`swipe`, with_swipe): toward the parent, past the dead zone and over no pill, nothing is
// hovered, and a margin further it goes back. A ring a Back opened waits until the pointer pauses or leaves the dead
// zone some other way (not its folder's), and its folder the pointer is on stays unlit and inert until the hover leaves it.
// A sub ring beside its parent (`beside`, with_beside; its centre is where it was opened, on its folder) goes back
// instead by pointing at the parent: out of the dead zone over a parent pill but the folder, or `margin` past the dead
// zone the parent's way, nothing hovered from the dead zone on that way; re-armed as swipe back is.
pub struct RingPicker {
    pick: RingPick, // past in the overlay's px; hover and hover_ms: the centre's way back
    origin: (f32, f32),
    dead: f32,
    pills: Vec<PickPill>,
    back: bool, // a sub ring with backCentre: its centre goes back
    line: Option<Line>,
    grid: bool,
    hovered: Option<usize>,
    since: Instant,                         // the hover reached `hovered` (None: the centre)
    away: bool,                             // the pointer has left the centre since the ring opened or a Back
    held_off: Option<usize>,                // no dwell or pick past on this pill until the hover leaves it
    free: bool,                             // left open for clicking: only dragging past acts
    way_back: Option<(f32, f32, f32, f32)>, // the back arrow's slot (x, y, w, h); hovered as index pills.len()
    swipe: Option<(f32, f32, f32)>,         // swipe back: the way's angle from the centre, its half width (radians), how far out
    beside: Option<(BesideBack, f32)>,      // beside its parent: the parent, and how far its way it goes back
    // Swipe back is off until the pointer has been out of the dead zone outside its way and the slice of `from`, or paused
    // short of where it goes back (PAUSE_MS within PAUSE_PX at `rest`, from the samples since): it just went back, or a
    // Back opened this ring (came_back; one motion goes back one ring)
    swiped: bool,
    rest: Option<((f32, f32), Instant)>,
    from: Option<usize>,  // the folder a Back came back from (its slice is on the way the motion came)
    quiet: Option<usize>, // the folder a Back returned to: not even hovered until the hover leaves it
    inside: bool,         // the pointer is in the dead zone (crossing it starts the centre's rest again)
    pointed: bool,        // a fixed ring (pointed): only the pill under the pointer is hovered
}

// How far the pointer may drift and how long it stays to pause (re-arming swipe back: px, ms)
const PAUSE_PX: f32 = 6.0;
const PAUSE_MS: u128 = 150;
// How far a line's swipe back way keeps off the pills beside it, at its radius (px)
const SLICE_PX: f32 = 4.0;
// The part of the room round the circle's way that swipe back takes (the rest: a margin by each pill)
const SWIPE_CORE: f32 = 0.72;

impl RingPicker {
    // `held_off`: the folder pill a Back returned to (it stays quiet until the hover leaves it)
    pub fn new(pick: RingPick, origin: (f32, f32), dead: f32, pills: Vec<PickPill>, back: bool, held_off: Option<usize>, now: Instant) -> Self {
        let quiet = held_off;
        RingPicker {
            pick,
            origin,
            dead,
            pills,
            back,
            line: None,
            grid: false,
            hovered: None,
            since: now,
            away: false,
            held_off,
            free: false,
            way_back: None,
            swipe: None,
            beside: None,
            swiped: false,
            rest: None,
            from: None,
            quiet,
            inside: true,
            pointed: false,
        }
    }

    // A fixed ring (fixed_spot): the cursor isn't on its centre, so there are no directions or nearest pills to pick by,
    // nor a pill's outer edge to drag past; only the pill under the pointer is hovered (a folder still dwells). The pill
    // the ring happens to open under the pointer `at` doesn't act until the hover leaves it: a folder there would open
    // by itself
    pub fn pointed(self, at: (f32, f32)) -> Self {
        let p = RingPicker { pointed: true, pick: RingPick { past: 0.0, ..self.pick }, ..self };
        let held_off = p.hover(at);
        RingPicker { held_off, ..p }
    }

    // A Back from folder `from`'s ring opened this ring (App::show_ring's nav "back"): its swipe back waits, judged from
    // the samples from here on, wherever the pointer already is
    pub fn came_back(self, from: Option<usize>) -> Self {
        RingPicker { swiped: true, rest: None, from, ..self }
    }

    // Another page of this ring took its place (App::show_ring's nav "page", a Next or Previous pill): the pill now
    // under the pointer `p` doesn't act until the hover leaves it, so the dwell or drag that turned the page doesn't run
    // or open what lies there
    pub fn paged(self, p: (f32, f32)) -> Self {
        let held_off = self.hover(p);
        RingPicker { held_off, ..self }
    }

    // The ring is a row or a column (ring_line)
    pub fn on_line(self, line: Option<Line>) -> Self {
        RingPicker { line, ..self }
    }

    // The ring is a hexagon or a square (ring_grid)
    pub fn on_grid(self, grid: bool) -> Self {
        RingPicker { grid, ..self }
    }

    // The sub ring has a back arrow in this slot (back_slot)
    pub fn with_way_back(self, way_back: Option<(f32, f32, f32, f32)>) -> Self {
        RingPicker { way_back, ..self }
    }

    // The sub ring goes back by swiping toward its parent, at this angle from the centre (after on_line), once the pointer
    // is `margin` past the dead zone that way: the parent reopens where it was and the cursor stays, so going further
    // would land it inside the parent's pills. The way: on the circle toward the parent or the nearest gap (swipe_way),
    // the core (SWIPE_CORE) of the room it keeps clear of the pills either side, as the pie picks a pill, at most
    // 180° / (n + 1), so it never reaches into a pill beside it; on a line within 45° of along it (its empty side; the line centred on the
    // cursor has pills there, so then across it on the parent's side, a tie up for a row and right for a column) or
    // across it, short of the pills beside it by SLICE_PX.
    pub fn with_swipe(self, toward: Option<f32>, margin: f32) -> Self {
        use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
        let centre = |p: &PickPill| (p.rect.0 + p.rect.2 / 2.0 - self.origin.0, p.rect.1 + p.rect.3 / 2.0 - self.origin.1);
        let reach = self.dead + margin;
        let room = |dir: f32| way_clear(self.pills.iter().map(|p| (centre(p), p.rect.2, p.rect.3)), dir);
        // a line's way toward `dir`: short of every pill as seen from the centre, SLICE_PX at the way's radius, so a path
        // toward any part of one never enters it (a pill on the centre, the middle one, is left to `over`)
        let clear = |dir: f32| (wrap_angle(dir), FRAC_PI_4.min(room(dir) - SLICE_PX / reach), reach);
        let swipe = toward.filter(|_| !self.pills.is_empty()).map(|a| match self.line {
            Some(line) => {
                let axis = if line == Line::Row { 0.0 } else { FRAC_PI_2 };
                let off = wrap_angle(a - axis);
                let across = clear(axis + FRAC_PI_2 * if off.sin() > 1e-3 { 1.0 } else { -1.0 });
                if off.abs() <= FRAC_PI_4 || off.abs() >= 3.0 * FRAC_PI_4 {
                    Some(clear(if off.abs() <= FRAC_PI_4 { axis } else { axis + PI })).filter(|w| w.1 > 0.0).unwrap_or(across)
                } else {
                    across
                }
            }
            // the edge next to each pill beside it a margin where nothing goes back
            None => {
                let (way, room) = swipe_way(&self.pills.iter().map(|p| (centre(p), p.rect.2, p.rect.3)).collect::<Vec<_>>(), a);
                (wrap_angle(way), SWIPE_CORE * room.min(PI / (self.pills.len() + 1) as f32), reach)
            }
        });
        RingPicker { swipe, ..self }
    }

    // The sub ring is beside its parent (beside): its way back is pointing at it, once `margin` past the dead zone
    pub fn with_beside(self, beside: Option<BesideBack>, margin: f32) -> Self {
        let reach = self.dead + margin;
        RingPicker { beside: beside.map(|b| (b, reach)), ..self }
    }

    // A sub ring beside this ring went back to it (App::restore): its folder stays unlit and inert until the hover leaves
    // it (the pill under the pointer lights at once), and its own way back waits as after a Back (came_back)
    pub fn back_again(&mut self, folder: Option<usize>, now: Instant) {
        (self.hovered, self.since, self.held_off, self.quiet) = (None, now, folder, folder);
        (self.swiped, self.rest, self.from) = (true, None, folder);
    }

    // The pointer is out of the dead zone some other way than the swipe back's (over a pill on that way isn't) and than
    // the folder's it came back from (the sub ring was opened from there, so the motion back comes through it)
    fn elsewhere(&self, (x, y): (f32, f32)) -> bool {
        let (dx, dy) = (x - self.origin.0, y - self.origin.1);
        dx.hypot(dy) >= self.dead
            && self.swipe.is_none_or(|(dir, half, _)| wrap_angle(dy.atan2(dx) - dir).abs() > half)
            && (self.beside.is_none() || self.swiping((x, y)).is_none())
            && self.from.is_none_or(|f| self.hover((x, y)) != Some(f))
    }

    // How far the pointer has gone the swipe back's way (from the centre; a line: along that way), if it is in it and
    // over no pill (one under the pointer is its hover). Beside its parent: how far the parent's way, from the dead zone
    // on, and over a parent pill (not the folder) all the way.
    fn swiping(&self, (x, y): (f32, f32)) -> Option<f32> {
        if let Some((b, _)) = self.beside.as_ref().filter(|_| !self.free) {
            let (dx, dy) = (x - self.origin.0, y - self.origin.1);
            if dx.hypot(dy) < self.dead {
                return None;
            }
            if b.parent.iter().enumerate().any(|(i, &r)| Some(i) != b.folder && in_pill(r, (x, y))) {
                return Some(f32::INFINITY);
            }
            let lead = dx * b.toward.0 + dy * b.toward.1;
            return (lead >= self.dead).then_some(lead);
        }
        let (dir, half, _) = self.swipe.filter(|_| !self.free)?;
        let (dx, dy) = (x - self.origin.0, y - self.origin.1);
        let (d, off) = (dx.hypot(dy), wrap_angle(dy.atan2(dx) - dir));
        let over = self.pills.iter().any(|q| x >= q.rect.0 && x < q.rect.0 + q.rect.2 && y >= q.rect.1 && y < q.rect.1 + q.rect.3);
        (d >= self.dead && off.abs() <= half && !over).then(|| if self.line.is_some() { d * off.cos() } else { d })
    }

    // Pill n's rect, or the way back's at n = pills.len()
    fn rect(&self, n: usize) -> (f32, f32, f32, f32) {
        self.pills.get(n).map_or_else(|| self.way_back.unwrap_or_default(), |p| p.rect)
    }

    // Every slot's rect: the pills', then the way back's
    fn rects(&self) -> Vec<(f32, f32, f32, f32)> {
        self.pills.iter().map(|p| p.rect).chain(self.way_back).collect()
    }

    // A point as (along the line, across it) from `from`
    fn axes(line: Line, (x, y): (f32, f32), from: (f32, f32)) -> (f32, f32) {
        match line {
            Line::Row => (x - from.0, y - from.1),
            Line::Column => (y - from.1, x - from.0),
        }
    }

    // The hold is over and the ring stays open for clicking
    pub fn set_free(&mut self) {
        self.free = true;
    }

    // Its next step can differ with the pointer where it is, from time alone: swipe back re-arms after a pause (a dwell
    // shows in PickStep.dwell)
    pub fn waiting(&self, now: Instant) -> bool {
        self.swiped && self.rest.is_none_or(|(_, since)| now.saturating_duration_since(since).as_millis() < PAUSE_MS)
    }

    // How long the hover rests before it acts: on a folder pill that pill's time, in the centre the ring's
    pub fn dwell_ms(&self, hovered: Option<usize>) -> u32 {
        hovered.and_then(|n| self.pills.get(n)).map_or(self.pick.hover_ms, |p| p.hover_ms)
    }

    fn hover(&self, (x, y): (f32, f32)) -> Option<usize> {
        let rects = self.rects();
        if self.pointed {
            return rects.iter().position(|&(px, py, w, h)| x >= px && x < px + w && y >= py && y < py + h);
        }
        if let Some(line) = self.line {
            if (x - self.origin.0).hypot(y - self.origin.1) < self.dead {
                return None;
            }
            let along = |r: &(f32, f32, f32, f32)| Self::axes(line, (x, y), (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0)).0.abs();
            return (0..rects.len()).min_by(|&a, &b| along(&rects[a]).total_cmp(&along(&rects[b])));
        }
        if self.grid {
            if (x - self.origin.0).hypot(y - self.origin.1) < self.dead {
                return None;
            }
            let off = |r: &(f32, f32, f32, f32)| (x - r.0 - r.2 / 2.0).hypot(y - r.1 - r.3 / 2.0);
            return (0..rects.len()).min_by(|&a, &b| off(&rects[a]).total_cmp(&off(&rects[b])));
        }
        let inside = rects.iter().position(|&(px, py, w, h)| x >= px && x < px + w && y >= py && y < py + h);
        inside.or_else(|| {
            let centres: Vec<(f32, f32)> = rects.iter().map(|r| (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0)).collect();
            pie_pick(self.origin, (x, y), self.dead, &centres)
        })
    }

    // How far a pill's outer edge is from the centre on the line through its centre: its distance, then a stadium's half
    // extent along that line (half its straight part along it, plus half its short side)
    fn edge(&self, n: usize) -> f32 {
        let (x, y, w, h) = self.rect(n);
        let (dx, dy) = (x + w / 2.0 - self.origin.0, y + h / 2.0 - self.origin.1);
        let l = dx.hypot(dy);
        let along = if l < 1e-3 {
            1.0
        } else if w >= h {
            (dx / l).abs()
        } else {
            (dy / l).abs()
        };
        l + (w - h).abs() / 2.0 * along + w.min(h) / 2.0
    }

    // Where the pointer has gone `past` beyond pill n (None: not that far): on the circle round the centre through the
    // pill's outer edge + past (Kando); on a line, out of its box by past across the line or beyond its outer end (the
    // end away from the centre; either end for a pill on the centre), there on the box grown by past
    fn past(&self, n: usize, p: (f32, f32)) -> Option<(f32, f32)> {
        let past = self.pick.past;
        if past <= 0.0 {
            return None;
        }
        let (x, y, w, h) = self.rect(n);
        if let Some(line) = self.line {
            let c = (x + w / 2.0, y + h / 2.0);
            let (along, across) = Self::axes(line, p, c);
            // (beside its parent the pointer comes from the parent's side: across, only the far side counts)
            let across = match &self.beside {
                Some((b, _)) => -across * if line == Line::Row { b.toward.1 } else { b.toward.0 },
                None => across.abs(),
            };
            let (len, thick) = if line == Line::Row { (w, h) } else { (h, w) };
            let out = Self::axes(line, c, self.origin).0;
            let away = if out.abs() < 0.5 { along.abs() } else { along * out.signum() };
            return ((away - len / 2.0).max(across - thick / 2.0) >= past).then(|| (p.0.clamp(x - past, x + w + past), p.1.clamp(y - past, y + h + past)));
        }
        let (dx, dy) = (p.0 - self.origin.0, p.1 - self.origin.1);
        let d = dx.hypot(dy);
        let reach = self.edge(n) + past;
        (d >= reach && !(self.grid && self.ahead(n, (dx / d, dy / d)))).then(|| (self.origin.0 + dx / d * reach, self.origin.1 + dy / d * reach))
    }

    // Whether another slot lies further out than slot n the way `dir` (a unit vector from the centre) goes: a grid's pill
    // there is reached by dragging on, so n isn't dragged past
    fn ahead(&self, n: usize, dir: (f32, f32)) -> bool {
        let at = |r: (f32, f32, f32, f32)| {
            let (cx, cy) = (r.0 + r.2 / 2.0 - self.origin.0, r.1 + r.3 / 2.0 - self.origin.1);
            (cx * dir.0 + cy * dir.1, (cx * dir.1 - cy * dir.0).abs())
        };
        let mine = at(self.rect(n)).0;
        self.rects().into_iter().enumerate().any(|(m, r)| m != n && at(r).0 > mine && at(r).1 < r.2.max(r.3) / 2.0)
    }

    // Whether the pointer is out past back arrow n's outer edge (a line: beyond its outer end)
    fn beyond(&self, n: usize, p: (f32, f32)) -> bool {
        let (x, y, w, h) = self.rect(n);
        if let Some(line) = self.line {
            let c = (x + w / 2.0, y + h / 2.0);
            let (out, len) = (Self::axes(line, c, self.origin).0, if line == Line::Row { w } else { h });
            return Self::axes(line, p, c).0 * out.signum() >= len / 2.0;
        }
        (p.0 - self.origin.0).hypot(p.1 - self.origin.1) >= self.edge(n)
    }

    pub fn step(&mut self, p: (f32, f32), now: Instant) -> PickStep {
        let hovered = if self.swiping(p).is_some() { None } else { self.hover(p) };
        self.step_on(p, hovered, now)
    }

    // The same with the hover decided elsewhere (a sphere: its front pill, sphere_pick)
    pub fn step_on(&mut self, p: (f32, f32), hovered: Option<usize>, now: Instant) -> PickStep {
        let d = (p.0 - self.origin.0).hypot(p.1 - self.origin.1);
        if hovered != self.hovered {
            (self.hovered, self.since) = (hovered, now);
        }
        // off it (the centre, another pill, anywhere else) it may act again; quiet only while the pointer stays on it
        // from the start
        if self.held_off != hovered {
            self.held_off = None;
        }
        if self.quiet != hovered {
            self.quiet = None;
        }
        // in or out of the dead zone with nothing hovered either side (the swipe back's way): the centre's rest anew
        if (d < self.dead) != self.inside {
            self.inside = d < self.dead;
            if hovered.is_none() {
                self.since = now;
            }
        }
        self.away |= d >= self.dead;
        let t = now.saturating_duration_since(self.since).as_secs_f32() * 1000.0 / self.dwell_ms(hovered).max(1) as f32;
        let mut out = PickStep { hovered: hovered.filter(|_| self.quiet.is_none()), dwell: None, act: None, back: false };
        // Swiped that far toward the parent: back, then not again until the pointer has paused short of that or been out
        // of the dead zone some other way (through the centre doesn't count: one motion on from a Back crosses it)
        let lead = self.swiping(p);
        let reach = self.beside.as_ref().map(|b| b.1).or(self.swipe.map(|s| s.2));
        let there = lead.is_some_and(|l| reach.is_some_and(|r| l >= r));
        if self.swiped {
            if self.rest.is_none_or(|(at, _)| (p.0 - at.0).hypot(p.1 - at.1) > PAUSE_PX) {
                self.rest = Some((p, now));
            }
            let rested = !there && self.rest.is_some_and(|(_, since)| now.saturating_duration_since(since).as_millis() >= PAUSE_MS);
            if rested || self.elsewhere(p) {
                self.swiped = false;
            }
        } else if there {
            (self.swiped, self.rest) = (true, Some((p, now)));
            out.act = Some(PickAct::Back);
            return out;
        }
        match hovered {
            Some(n) if n == self.pills.len() => {
                (out.hovered, out.back) = (None, true);
                if self.held_off != Some(n) && !self.free {
                    if self.past(n, p).is_some() || (self.pick.back_swipe && self.beyond(n, p)) {
                        self.held_off = Some(n);
                        out.act = Some(PickAct::Back);
                    } else if self.pick.hover {
                        out.dwell = Some(t.min(1.0));
                        if t >= 1.0 {
                            self.held_off = Some(n);
                            out.act = Some(PickAct::Back);
                        }
                    }
                }
            }
            Some(n) if self.held_off != Some(n) => {
                let PickPill { folder, hover, .. } = self.pills[n];
                if let Some(at) = self.past(n, p) {
                    self.held_off = Some(n);
                    out.act = Some(if folder && !self.free { PickAct::OpenSub(n, at) } else { PickAct::Pick(n) });
                } else if hover && folder && !self.free {
                    out.dwell = Some(t.min(1.0));
                    if t >= 1.0 {
                        self.held_off = Some(n);
                        out.act = Some(PickAct::OpenSub(n, p));
                    }
                }
            }
            // (not out on the swipe back's way, where nothing is hovered either)
            None if self.pick.hover && self.back && self.away && !self.free && self.swiping(p).is_none() => {
                out.dwell = Some(t.min(1.0));
                if t >= 1.0 {
                    self.away = false;
                    out.act = Some(PickAct::Back);
                }
            }
            _ => {}
        }
        out
    }
}

// A ring moved into the screen by `d` (screen px) and the cursor (app.rs show_ring)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Jump {
    Now,                        // it moves by d at once
    Later((f32, f32), Instant), // by this much at that time, if the ring is still held then (a tap never moves it)
}

// `pending`: the move the ring it replaces in place (the late text's pills) was still to make; `hold`: how long the press
// may still turn out a tap; `tapped`: it did (the ring is open for clicking)
pub fn ring_jump(d: (f32, f32), pending: Option<((f32, f32), Instant)>, hold: Duration, tapped: bool, now: Instant) -> Jump {
    match pending {
        Some((p, at)) => Jump::Later((p.0 + d.0, p.1 + d.1), at),
        None if hold.is_zero() && !tapped => Jump::Now,
        None => Jump::Later(d, now + hold),
    }
}

// Where a ring opens on the screen (look.position "fixed", look.spot; settings/look.js FIXED_LAYOUTS, N17): only a
// row, a column or a square does, at its spot (fractions of the work area; none or not a number: the middle), every
// other ring at the cursor (None)
pub fn fixed_spot(formation: Formation, position: Option<&str>, spot: Option<(f64, f64)>) -> Option<(f32, f32)> {
    (matches!(formation, Formation::Row | Formation::Column | Formation::Square) && position == Some("fixed")).then(|| spot_or_middle(spot))
}

// A spot as given, each 0–1; none or not a number: the middle
pub fn spot_or_middle(spot: Option<(f64, f64)>) -> (f32, f32) {
    let at = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) as f32 } else { 0.5 };
    spot.map_or((0.5, 0.5), |(x, y)| (at(x), at(y)))
}

// A fixed ring's box `bbox` (x, y, w, h) centred on its spot in an `area` (w, h) and kept `margin` inside it, as App::clamp
// keeps a ring: its top left
pub fn spot_box((_, _, w, h): (f32, f32, f32, f32), spot: (f32, f32), area: (f32, f32), margin: f32) -> (f32, f32) {
    let (x, y) = (spot.0 * area.0 - w / 2.0, spot.1 * area.1 - h / 2.0);
    (x.max(margin).min(area.0 - margin - w), y.max(margin).min(area.1 - margin - h))
}

// The spot of a box centred at `centre` in an `area` (w, h): each 0–1, to 4 decimals (store.rs ring_spot)
pub fn spot_of(centre: (f32, f32), area: (f32, f32)) -> (f64, f64) {
    let at = |c: f32, len: f32| ((c as f64 / (len as f64).max(1.0)).clamp(0.0, 1.0) * 1e4).round() / 1e4;
    (at(centre.0, area.0), at(centre.1, area.1))
}

// The trigger came up with no pill chosen: whether the ring stays open for clicking. A tap keeps it unless a tap pill
// runs; a hold keeps only a fixed ring (the cursor never started on it, so a release on nothing is no "never mind")
pub fn release_keeps(tapped: bool, has_tap_pill: bool, fixed: bool) -> bool {
    if tapped {
        !has_tap_pill
    } else {
        fixed
    }
}

// --- Motion (app.rs, comp.rs) ---

// A damped spring's step response `t` ms in: 0 -> 1, overshooting when the damping ratio `z` is under 1; `response`: its
// undamped period in ms
pub fn spring(t: f32, response: f32, z: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    let w = std::f32::consts::TAU / response;
    if z >= 1.0 {
        return 1.0 - (1.0 + w * t) * (-w * t).exp();
    }
    let wd = w * (1.0 - z * z).sqrt();
    1.0 - (-z * w * t).exp() * ((wd * t).cos() + z * w / wd * (wd * t).sin())
}

// The spring as key frames every 16 ms until it has settled (its swing under 0.2 %): its length in ms and each frame's
// (progress, value), the last one exactly 1
pub fn spring_keys(response: f32, z: f32) -> (u32, Vec<(f32, f32)>) {
    const STEP: f32 = 16.0;
    let w = std::f32::consts::TAU / response;
    let n = (500f32.ln() / (z.min(1.0) * w) / STEP).ceil().max(1.0) as usize;
    let len = n as f32 * STEP;
    let keys = (1..=n).map(|i| (i as f32 / n as f32, if i == n { 1.0 } else { spring(i as f32 * STEP, response, z) })).collect();
    (len as u32, keys)
}

// A 2D spring that follows a target as it moves (the elastic pill's lean and pull)
#[derive(Clone, Copy, Debug, Default)]
pub struct Spring2 {
    pub x: f32,
    pub y: f32,
    vx: f32,
    vy: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Spring2 {
    // `dt` s on toward the target (response in ms, damping ratio `z`); false once it has settled there
    pub fn step(&mut self, dt: f32, response: f32, z: f32) -> bool {
        let w = std::f32::consts::TAU / (response / 1000.0);
        let h = dt.min(0.05) / 4.0; // substeps keep a stiff spring stable at a slow tick
        for _ in 0..4 {
            self.vx += (-w * w * (self.x - self.tx) - 2.0 * z * w * self.vx) * h;
            self.vy += (-w * w * (self.y - self.ty) - 2.0 * z * w * self.vy) * h;
            self.x += self.vx * h;
            self.y += self.vy * h;
        }
        let moving = (self.x - self.tx).abs() > 0.03 || (self.y - self.ty).abs() > 0.03 || self.vx.abs() > 0.3 || self.vy.abs() > 0.3;
        if !moving {
            (self.x, self.y, self.vx, self.vy) = (self.tx, self.ty, 0.0, 0.0);
        }
        moving
    }
}

// The hovered ring pill (logical px, ms): it leans toward the cursor, at most `lean`, its label `label` times further;
// the part of its edge nearest the cursor stretches after it, at most `stretch`, over `width` along the outline. Let go
// it springs back with `bounce` (1 - the damping ratio) in `speed`.
pub struct Elastic {
    pub lean: f32,
    pub label: f32,
    pub stretch: f32,
    pub width: f32,
    pub bounce: f32,
    pub speed: f32,
}

pub const ELASTIC: Elastic = Elastic { lean: 20.0, label: 0.6, stretch: 10.0, width: 60.0, bounce: 0.35, speed: 350.0 };

// The hovered ring pill's border (look.hoverEdge, Settings' Hover border), logical px: 1–4 in halves, else 1, the
// hairline (store.rs ring_hover and settings/rings.js normRingLook read it alike)
pub fn hover_edge(v: Option<f64>) -> f32 {
    v.filter(|v| v.is_finite()).map_or(1.0, |v| ((v * 2.0).round() / 2.0).clamp(1.0, 4.0)) as f32
}

// Where a hovered icon-only pill's name tag goes (look.hoverName, app.rs App::name_tag; settings/pills.js nameTagAt the
// same): `gap` beside the pill (x, y, w, h), clear of the ring's other pills (`others`, at rest). Its outer side first: a
// circle or a grid: away from the ring's centre, left or right, or above or below when the pill is more up or down from
// it than across (a diagonal: across); a row: above; a column: right. Then the other side on that axis, then the two
// across it (the one on the pill's side of the centre first). Along its side the tag is centred on the pill, kept inside
// the area (left, top, right, bottom). The first side the area holds whose tag clears every pill, this one too, by `gap`
// wins; else the first where sliding it along to just clear a pill does, still beside this one (by half the shorter of
// the two along it; the slide nearest the centred place); else of the sides the area holds the one covering least
// (within half a px², the earlier), else of all. The tag's top left.
pub fn name_tag(
    pill: (f32, f32, f32, f32),
    centre: (f32, f32),
    line: Option<Line>,
    tag: (f32, f32),
    gap: f32,
    area: (f32, f32, f32, f32),
    others: &[(f32, f32, f32, f32)],
) -> (f32, f32) {
    let (x, y, w, h) = pill;
    let ((tw, th), (l, t, r, b)) = (tag, area);
    let (dx, dy) = (x + w / 2.0 - centre.0, y + h / 2.0 - centre.1);
    // across: left or right of the pill (else above or below); ahead: right or below; turn: the side across it first
    let (across, ahead) = match line {
        Some(Line::Row) => (false, false),
        Some(Line::Column) => (true, true),
        None if dx.abs() >= dy.abs() => (true, dx >= 0.0),
        None => (false, dy > 0.0),
    };
    let turn = if across { dy > 0.0 } else { dx >= 0.0 };
    let keep = |v: f32, size: f32, lo: f32, hi: f32| v.min(hi - size).max(lo);
    // How much of the pills the tag at (ax, ay) covers, each grown by `pad` (under a hundredth of a px across: none)
    let cover = |(ax, ay): (f32, f32), pad: f32| -> f32 {
        std::iter::once(&pill)
            .chain(others)
            .map(|&(ox, oy, ow, oh)| {
                let cw = (ax + tw).min(ox + ow + pad) - ax.max(ox - pad);
                let ch = (ay + th).min(oy + oh + pad) - ay.max(oy - pad);
                if cw > 0.01 && ch > 0.01 {
                    cw * ch
                } else {
                    0.0
                }
            })
            .sum()
    };
    let sides = [(across, ahead), (across, !ahead), (!across, turn), (!across, !turn)];
    // A side's tag (beside: left or right; after: right or below) starting at `along` on the other axis (None: centred),
    // and whether the area holds that side
    let place = |(beside, after): (bool, bool), along: Option<f32>| -> ((f32, f32), bool) {
        let (start, len, size, lo, hi) = if beside { (x, w, tw, l, r) } else { (y, h, th, t, b) };
        let (s, fits) = if after { (start + len + gap, start + len + gap + size <= hi) } else { (start - gap - size, start - gap - size >= lo) };
        let at = if beside {
            (keep(s, tw, l, r), keep(along.unwrap_or(y + h / 2.0 - th / 2.0), th, t, b))
        } else {
            (keep(along.unwrap_or(x + w / 2.0 - tw / 2.0), tw, l, r), keep(s, th, t, b))
        };
        (at, fits)
    };
    for side in sides {
        let (at, fits) = place(side, None);
        if fits && cover(at, gap) == 0.0 {
            return at;
        }
    }
    for side in sides.into_iter().filter(|&s| place(s, None).1) {
        // along the side: the pill's start and length, the tag's length, where it starts centred
        let (start, len, size) = if side.0 { (y, h, th) } else { (x, w, tw) };
        let pick = |a: (f32, f32)| if side.0 { a.1 } else { a.0 };
        let from = pick(place(side, None).0);
        let mut best: Option<(f32, (f32, f32))> = None;
        for &(ox, oy, ow, oh) in others {
            let (oa, ol) = if side.0 { (oy, oh) } else { (ox, ow) };
            for v in [oa - gap - size, oa + ol + gap] {
                let at = place(side, Some(v)).0;
                let (got, off) = (pick(at), (pick(at) - from).abs());
                let near = (got + size).min(start + len) - got.max(start) >= size.min(len) / 2.0;
                if near && cover(at, gap) == 0.0 && best.is_none_or(|(d, _)| off < d - 0.01) {
                    best = Some((off, at));
                }
            }
        }
        if let Some((_, at)) = best {
            return at;
        }
    }
    let mut best: Option<((f32, f32), bool, f32)> = None;
    for side in sides {
        let (at, fits) = place(side, None);
        let over = cover(at, 0.0);
        if best.is_none_or(|(_, bf, bo)| (fits && !bf) || (fits == bf && over < bo - 0.5)) {
            best = Some((at, fits, over));
        }
    }
    best.map_or((x, y), |(at, _, _)| at)
}

// The box the overlay repaints when its click region changes (app.rs update_region; x, y, w, h): every rect not in the
// old region, 1 px out. Slint presents only what changed and the region clips that present, so a box new to the region
// still shows what was drawn there before it left it (a closed ring's fading labels). Moving Slint's `repaint` box
// repaints its old and new place; the same box as `last` would repaint nothing, so it goes 2 px out.
pub fn repaint_box(old: &[(f32, f32, f32, f32)], new: &[(f32, f32, f32, f32)], last: (f32, f32, f32, f32)) -> Option<(f32, f32, f32, f32)> {
    let (x0, y0, x1, y1) = new.iter().filter(|r| !old.contains(r) && r.2 > 0.0 && r.3 > 0.0).fold(None, |b: Option<(f32, f32, f32, f32)>, r| {
        let (x, y, w, h) = *r;
        Some(b.map_or((x, y, x + w, y + h), |b| (b.0.min(x), b.1.min(y), b.2.max(x + w), b.3.max(y + h))))
    })?;
    let out = |m: f32| (x0 - m, y0 - m, x1 - x0 + 2.0 * m, y1 - y0 + 2.0 * m);
    Some(if out(1.0) == last { out(2.0) } else { out(1.0) })
}

// The status pill's width for its text and how it is laid out (app.rs show_status_text, logical px): one line `text_w`
// wide plus `rest` (padding, dots, verdict, buttons) while that fits `avail` (lines 0); else `avail` wide with the text
// word-wrapped (`wrapped`: its height at that width) to at most STATUS_LINES lines of `line_h`, the rest elided
pub const STATUS_LINES: u32 = 4;

pub fn status_box(text_w: f32, rest: f32, avail: f32, line_h: f32, wrapped: f32) -> (f32, u32) {
    if text_w + rest <= avail {
        return (text_w + rest, 0);
    }
    (avail, ((wrapped / line_h).round() as u32).clamp(1, STATUS_LINES))
}

// Where the status pill stands while a ring is open (app.rs clear_of_ring; pill and ring: x, y, w, h): where it is if
// that's `gap` clear of the ring's box, else over the box, under it, right or left of it, kept inside the area (left, top,
// right, bottom): the first that is clear. Without room on any side: over it. Its top left.
pub fn clear_of(pill: (f32, f32, f32, f32), ring: (f32, f32, f32, f32), gap: f32, area: (f32, f32, f32, f32)) -> (f32, f32) {
    let ((x, y, w, h), (rx, ry, rw, rh), (l, t, r, b)) = (pill, ring, area);
    let keep = |x: f32, y: f32| (x.min(r - w).max(l), y.min(b - h).max(t));
    // (half a px short of the gap is rounding)
    let clear = |&(x, y): &(f32, f32)| (rx - x - w).max(x - rx - rw).max(ry - y - h).max(y - ry - rh) > gap - 0.5;
    let (cx, cy) = (rx + (rw - w) / 2.0, ry + (rh - h) / 2.0);
    let over = keep(cx, ry - gap - h);
    let places = [keep(x, y), over, keep(cx, ry + rh + gap), keep(rx + rw + gap, cy), keep(rx - gap - w, cy)];
    places.into_iter().find(clear).unwrap_or(over)
}

// A stadium's outline (w x h, radius h / 2, centred on 0) as `n` points, each with its distance along it, from the top
// left clockwise; and the outline's length
pub fn stadium(w: f32, h: f32, n: usize) -> (Vec<(f32, f32, f32)>, f32) {
    let r = h / 2.0;
    let half = (w / 2.0 - r).max(0.0);
    let pi = std::f32::consts::PI;
    let len = 4.0 * half + 2.0 * pi * r;
    let pts = (0..n)
        .map(|i| {
            let at = i as f32 / n as f32 * len;
            let mut s = at;
            let (x, y) = if s < 2.0 * half {
                (-half + s, -r)
            } else if {
                s -= 2.0 * half;
                s < pi * r
            } {
                let a = -pi / 2.0 + s / r;
                (half + r * a.cos(), r * a.sin())
            } else if {
                s -= pi * r;
                s < 2.0 * half
            } {
                (half - s, r)
            } else {
                let a = pi / 2.0 + (s - 2.0 * half) / r;
                (-half + r * a.cos(), r * a.sin())
            };
            (x, y, at)
        })
        .collect();
    (pts, len)
}

// Where the hovered pill (w x h) goes with the cursor at (rx, ry) from its centre: its lean; and the pull on its edge with
// the outline point that leads it (None: the cursor is on the pill, nothing pulls)
pub fn elastic_aim(e: &Elastic, outline: &[(f32, f32, f32)], w: f32, h: f32, (rx, ry): (f32, f32)) -> ((f32, f32), (f32, f32), Option<f32>) {
    let r = h / 2.0;
    let half = (w / 2.0 - r).max(0.0);
    let d = rx.hypot(ry).max(1e-3);
    let ln = if e.lean > 0.0 { e.lean * (0.15 * d / e.lean).tanh() } else { 0.0 };
    let lean = (rx / d * ln, ry / d * ln);
    // From the leaned pill: how far the cursor is outside its edge; the pull resists more the further it goes
    let (cx, cy) = (rx - lean.0, ry - lean.1);
    let qx = cx.clamp(-half, half);
    let out = (cx - qx).hypot(cy) - r;
    if out <= 0.0 {
        return (lean, (0.0, 0.0), None);
    }
    let near = |p: &&(f32, f32, f32)| (p.0 - cx).powi(2) + (p.1 - cy).powi(2);
    let anchor = outline.iter().min_by(|a, b| near(a).total_cmp(&near(b))).map(|p| p.2);
    let (ux, uy) = (cx - qx, cy);
    let ul = ux.hypot(uy).max(1e-3);
    let amt = e.stretch * (out / e.stretch).tanh();
    (lean, (ux / ul * amt, uy / ul * amt), anchor)
}

// The outline pulled by `pull` at `anchor` (a distance along it), its neighbours less: a gaussian over `width`
pub fn stretched(outline: &[(f32, f32, f32)], len: f32, pull: (f32, f32), anchor: f32, width: f32) -> Vec<(f32, f32)> {
    outline
        .iter()
        .map(|&(x, y, s)| {
            let d = (s - anchor).abs();
            let d = d.min(len - d);
            let k = (-(d / width) * (d / width)).exp();
            (x + pull.0 * k, y + pull.1 * k)
        })
        .collect()
}

// The outline point nearest (x, y) (from the shape's centre), by its distance along the outline
pub fn nearest_at(outline: &[(f32, f32, f32)], (x, y): (f32, f32)) -> f32 {
    let d = |p: &&(f32, f32, f32)| (p.0 - x).powi(2) + (p.1 - y).powi(2);
    outline.iter().min_by(|a, b| d(a).total_cmp(&d(b))).map_or(0.0, |p| p.2)
}

// --- Ring open and close (app.rs show_ring / close_ring, comp.rs Comp::frames) ---

// settings rings[].look.motion, as settings/rings.js MOTIONS; anything else is Spring
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Today,  // grows out of the cursor, then fades
    Spring, // springs out clockwise; drawn back into the cursor
    Liquid, // one blob splits into pills that stretch as they fly; pulled back in
    Frost,  // appears in place as the glass frosts over
    Orbit,  // swings in along the ring; swings on and fades
    Still,  // reduced motion (never a setting's): fades in and out in place, nothing moves or scales
}

// The motion a ring opens and closes in: under reduced motion (store::reduced_motion) only Still, whatever the look; a
// sphere opens on its own and closes as Spring does
pub fn ring_motion(name: &str, sphere: bool, reduced: bool) -> Motion {
    match (reduced, sphere) {
        (true, _) => Motion::Still,
        (false, true) => Motion::Spring,
        (false, false) => Motion::parse(name),
    }
}

// The hovered ring pill leans and stretches (App::elastic_tick) only with its kind's switch on, Magnetic pills
// (look.magnet) or for an icon-only pill Magnetic icons (look.magnetIcons), and the ring moving: Still (reduced motion,
// ring_motion) shows the hover by its tint and edge alone
pub fn leans(magnet: bool, magnet_icons: bool, icon_only: bool, motion: Motion) -> bool {
    (if icon_only { magnet_icons } else { magnet }) && motion != Motion::Still
}

impl Motion {
    pub fn parse(name: &str) -> Self {
        match name {
            "today" => Motion::Today,
            "liquid" => Motion::Liquid,
            "frost" => Motion::Frost,
            "orbit" => Motion::Orbit,
            _ => Motion::Spring,
        }
    }
}

// settings rings[].look.ms: how long the ring's open takes, whatever its motion and pill count (100–1500, else RING_MS;
// as settings/rings.js LOOK_LIMITS), as the factor its motion's clock runs at: `natural` (ring_open_ms) / ms. The motion runs
// on its own clock (ring_open's `t`); only the real ms are scaled, the close's by the same factor.
pub fn ring_speed(ms: Option<f64>, natural: u32) -> f32 {
    natural as f32 / ms.map(|v| v as f32).filter(|v| v.is_finite()).map_or(RING_MS as f32, |v| v.clamp(100.0, 1500.0))
}

// Spring's open for 6 pills (ring_open_ms), so a stock ring keeps its timing
pub const RING_MS: u32 = 740;

// An older look.speed (% of the motion's own timings, 50–200, else 100) as look.ms: its open for 6 pills at that pace,
// in 10s (store.rs normalize; settings/rings.js normRingLook does the same)
pub fn speed_ms(m: Motion, speed: Option<f64>) -> u32 {
    let pct = speed.filter(|v| v.is_finite()).map_or(100.0, |v| v.clamp(50.0, 200.0).round());
    ((ring_open_ms(m, 6) as f64 * 100.0 / pct / 10.0).round() * 10.0) as u32
}

// `ms` of the motion's clock in real ms at `speed`
pub fn at_speed(ms: u32, speed: f32) -> u32 {
    (ms as f32 / speed).round() as u32
}

// comp.rs's curves as CSS cubic-bezier(x1, y1, x2, y2): ease (fast start, long soft landing) and fall (drawn in)
pub const EASE: [f32; 4] = [0.16, 1.0, 0.3, 1.0];
pub const FALL: [f32; 4] = [0.5, 0.0, 0.75, 0.0];

// A cubic bezier easing curve at `x` (0..1)
pub fn bezier([x1, y1, x2, y2]: [f32; 4], x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let f = |t: f32, a: f32, b: f32| 3.0 * a * t * (1.0 - t) * (1.0 - t) + 3.0 * b * t * t * (1.0 - t) + t * t * t;
    let (mut lo, mut hi, mut t) = (0.0f32, 1.0f32, x);
    for _ in 0..24 {
        t = (lo + hi) / 2.0;
        if f(t, x1, x2) < x {
            lo = t;
        } else {
            hi = t;
        }
    }
    f(t, y1, y2)
}

// The circle a pill grows out of and is drawn back into (app.rs PILL_H)
pub const SEED: f32 = 40.0;
// Liquid's pull on a flying pill's edge, at most: the glass reaches no further past its shape (comp.rs STRETCH_ROOM;
// only a ring pushed far out reaches it)
pub const LIQUID_PULL: f32 = 16.0;
const KEY_MS: f32 = 16.0; // a key frame every 16 ms, as spring_keys
const ORBIT_IN: f32 = 70.0 / 150.0; // Orbit's pill width as it swings in, and as it goes, for a 150 px pill
const ORBIT_OUT: f32 = 90.0 / 150.0;
pub const ORBIT_CLOSE: u32 = 220;
pub const LIQUID_CLOSE: u32 = 340;

// One ring pill on its way, logical px: its glass's centre from its place (dx, dy), size, scale and opacity; its label's
// offset from its place and opacity; Liquid's pull on its trailing edge, toward the cursor (negative: flung forward)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PillFrame {
    pub dx: f32,
    pub dy: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub opacity: f32,
    pub label: (f32, f32, f32),
    pub pull: f32,
}

impl PillFrame {
    pub fn rest((w, h): (f32, f32)) -> Self {
        PillFrame { dx: 0.0, dy: 0.0, w, h, scale: 1.0, opacity: 1.0, label: (0.0, 0.0, 1.0), pull: 0.0 }
    }
}

// Orbit's narrower pill (`k` of a 150 px one's width), never narrower than it is tall (an icon-only circle stays one)
fn orbit_w(w: f32, h: f32, k: f32) -> f32 {
    (w * k).max(h)
}

// A pill `t` ms into the ring's open; `order`: its place clockwise from the top left; `place`: its centre from the
// ring's centre (the cursor); `size`: at rest.
pub fn ring_open(m: Motion, t: f32, order: u32, (px, py): (f32, f32), (w, h): (f32, f32)) -> PillFrame {
    let unit = |x: f32| x.clamp(0.0, 1.0);
    let lerp = |a: f32, b: f32, k: f32| a + (b - a) * k;
    let o = order as f32;
    // Straight out of the cursor, `k` of the way
    let out = |k: f32| (-px * (1.0 - k), -py * (1.0 - k));
    match m {
        // Each pill grows from the circle on the cursor to its place (300 ms ease) from .9; fades in (180 ms), 15 ms
        // apart; the label rides with it, fading in (140 ms) once the glass is most of its size (40 ms)
        Motion::Today => {
            let e = bezier(EASE, unit(t / 300.0));
            let (dx, dy) = out(e);
            let l = t - o * 15.0;
            let opacity = bezier(EASE, unit(l / 180.0));
            PillFrame {
                dx,
                dy,
                w: lerp(SEED, w, e),
                h: lerp(SEED, h, e),
                scale: lerp(0.9, 1.0, e),
                opacity,
                label: (dx, dy, unit((l - 40.0) / 140.0)),
                pull: 0.0,
            }
        }
        // The same path on a spring (380 ms / .6) from .85, 20 ms apart; the label rides with it
        Motion::Spring => {
            let l = t - o * 20.0;
            let s = spring(l, 380.0, 0.6);
            let (dx, dy) = out(s);
            let label = (dx, dy, unit((l - 80.0) / 140.0));
            PillFrame { dx, dy, w: lerp(SEED, w, s), h: lerp(SEED, h, s), scale: lerp(0.85, 1.0, s), opacity: unit(l / 120.0), label, pull: 0.0 }
        }
        // All at once on one spring (420 ms / .6); the edge facing the cursor trails by the pill's speed
        Motion::Liquid => {
            let s = spring(t, 420.0, 0.6);
            let v = (s - spring(t - 8.0, 420.0, 0.6)) / 8.0;
            let (dx, dy) = out(s);
            let k = s.clamp(0.0, 1.1);
            let pull = (v * px.hypot(py) * 14.0).clamp(-LIQUID_PULL, LIQUID_PULL);
            let label = (dx, dy, unit((t - 120.0) / 160.0));
            PillFrame { dx, dy, w: lerp(SEED, w, k), h: lerp(SEED, h, k), scale: lerp(0.9, 1.0, unit(s)), opacity: unit(t / 60.0), label, pull }
        }
        // In place, 25 ms apart: the glass frosts in (320 ms ease) from .96; the label rises 4 px. The host backdrop
        // comes blurred, so the glass fades in over the sharp desktop.
        Motion::Frost => {
            let l = t - o * 25.0;
            let e = bezier(EASE, unit(l / 320.0));
            PillFrame { dx: 0.0, dy: 0.0, w, h, scale: 0.96 + 0.04 * e, opacity: e, label: (0.0, 4.0 * (1.0 - e), unit((l - 80.0) / 200.0)), pull: 0.0 }
        }
        // Along the ring from 40° back and 55 % of its distance, on a spring (420 ms / .65), 20 ms apart, widening
        Motion::Orbit => {
            let l = t - o * 20.0;
            let s = spring(l, 420.0, 0.65);
            let a = py.atan2(px) - 40f32.to_radians() * (1.0 - s);
            let rad = px.hypot(py) * (0.55 + 0.45 * s);
            let (dx, dy) = (rad * a.cos() - px, rad * a.sin() - py);
            let label = (dx, dy, unit((l - 60.0) / 150.0));
            PillFrame { dx, dy, w: lerp(orbit_w(w, h, ORBIT_IN), w, unit(s)), h, scale: 1.0, opacity: unit(l / 150.0), label, pull: 0.0 }
        }
        // All at once in place: the glass fades in (STILL_MS ease), the label from 40 ms (140 ms)
        Motion::Still => {
            let label = (0.0, 0.0, unit((t - 40.0) / 140.0));
            PillFrame { opacity: bezier(EASE, unit(t / STILL_MS as f32)), label, ..PillFrame::rest((w, h)) }
        }
    }
}

// Still's open; its close fades in STILL_OUT (app.rs close_ring). Neither follows look.ms (app.rs show_ring).
pub const STILL_MS: u32 = 180;
pub const STILL_OUT: u32 = 160;

// How long a ring of `n` pills takes to open: its last pill settled and every label in (ms)
pub fn ring_open_ms(m: Motion, n: usize) -> u32 {
    let last = n.saturating_sub(1) as u32;
    match m {
        Motion::Today => (last * 15 + 180).max(300),
        Motion::Spring => last * 20 + spring_keys(380.0, 0.6).0,
        Motion::Liquid => spring_keys(420.0, 0.6).0.max(280),
        Motion::Frost => last * 25 + 320,
        Motion::Orbit => last * 20 + spring_keys(420.0, 0.65).0,
        Motion::Still => STILL_MS,
    }
}

// A pill's open as key frames every 16 ms for Comp::frames: its length (ms) and each (progress, frame), the first where
// it starts (progress 0), the last at rest
pub fn ring_open_keys(m: Motion, n: usize, order: u32, place: (f32, f32), size: (f32, f32)) -> (u32, Vec<(f32, PillFrame)>) {
    let len = ring_open_ms(m, n);
    let steps = (len as f32 / KEY_MS).ceil().max(1.0) as usize;
    let keys = (0..=steps)
        .map(|i| {
            let at = i as f32 / steps as f32;
            (at, if i == steps { PillFrame::rest(size) } else { ring_open(m, at * len as f32, order, place, size) })
        })
        .collect();
    (len, keys)
}

// The rest of a pill's open from `t` ms in (a ring drawn again in place, app.rs show_ring's "swap"): its length from
// there and its key frames, the first where it is at `t`; past the open, only its rest (set at once)
pub fn ring_open_keys_from(m: Motion, n: usize, order: u32, place: (f32, f32), size: (f32, f32), t: f32) -> (u32, Vec<(f32, PillFrame)>) {
    let (len, keys) = ring_open_keys(m, n, order, place, size);
    if t <= 0.0 {
        return (len, keys);
    }
    if t >= len as f32 {
        return (0, vec![(0.0, PillFrame::rest(size))]);
    }
    let p = t / len as f32;
    let rest = keys.into_iter().filter(|(at, _)| *at > p).map(|(at, f)| ((at - p) / (1.0 - p), f));
    let keys = std::iter::once((0.0, ring_open(m, t, order, place, size))).chain(rest).collect();
    (((len as f32 - t).round() as u32).max(1), keys)
}

// Orbit's close from where the pill is (`from`, ring_open's): it swings on 35° and in to 65 % of its distance, narrowing
// and fading (220 ms fall). Key frames from the first after it starts.
pub fn orbit_close(from: &PillFrame, (px, py): (f32, f32), (w, h): (f32, f32)) -> (u32, Vec<(f32, PillFrame)>) {
    let (cx, cy) = (px + from.dx, py + from.dy);
    let (r, a0) = (cx.hypot(cy), cy.atan2(cx));
    let to = orbit_w(w, h, ORBIT_OUT);
    let steps = (ORBIT_CLOSE as f32 / KEY_MS).ceil() as usize;
    let keys = (1..=steps)
        .map(|i| {
            let at = i as f32 / steps as f32;
            let e = bezier(FALL, at);
            let (a, rad) = (a0 + 35f32.to_radians() * e, r * (1.0 - 0.35 * e));
            let f = PillFrame {
                dx: rad * a.cos() - px,
                dy: rad * a.sin() - py,
                w: from.w + (to - from.w) * e,
                h: from.h,
                scale: from.scale,
                opacity: from.opacity * (1.0 - e),
                label: (0.0, 0.0, 0.0),
                pull: 0.0,
            };
            (at, f)
        })
        .collect();
    (ORBIT_CLOSE, keys)
}

// Liquid's close `t` ms in, for a pill of `size` when it began: its size and how far its edge facing the cursor reaches
// for it. The edge reaches out (120 ms ease) while the pill is still, then the pill is drawn in (200 ms fall) to the
// circle, the reach shrinking with it.
pub fn liquid_reach(t: f32, (w, h): (f32, f32)) -> (f32, f32, f32) {
    let reach = 22.0 * bezier(EASE, (t / 120.0).clamp(0.0, 1.0));
    let e = bezier(FALL, ((t - 120.0) / 200.0).clamp(0.0, 1.0));
    (w + (SEED - w) * e, h + (SEED - h) * e, (reach * (1.0 - e)).min(LIQUID_PULL))
}

// Liquid's close from where the pill is (`from`, ring_open's) as key frames from the first after it starts: still while
// its edge reaches (liquid_reach), then drawn in to the circle on the cursor at .9 on the same fall, fading straight
// over the last 80 ms. (The comp's own fade eases out: it was mostly gone before the fall,
// slow at first, had moved the pill.)
pub fn liquid_close(from: &PillFrame, (px, py): (f32, f32)) -> (u32, Vec<(f32, PillFrame)>) {
    let steps = (LIQUID_CLOSE as f32 / KEY_MS).ceil() as usize;
    let keys = (1..=steps)
        .map(|i| {
            let at = i as f32 / steps as f32;
            let t = at * LIQUID_CLOSE as f32;
            let e = bezier(FALL, ((t - 120.0) / 200.0).clamp(0.0, 1.0));
            let (w, h, _) = liquid_reach(t, (from.w, from.h));
            let f = PillFrame {
                dx: (px + from.dx) * (1.0 - e) - px,
                dy: (py + from.dy) * (1.0 - e) - py,
                w,
                h,
                scale: from.scale + (0.9 - from.scale) * e,
                opacity: from.opacity * (1.0 - ((t - 260.0) / 80.0).clamp(0.0, 1.0)),
                label: (0.0, 0.0, 0.0),
                pull: 0.0,
            };
            (at, f)
        })
        .collect();
    (LIQUID_CLOSE, keys)
}

// --- Sphere ring (settings rings[].look.formation "sphere"; app.rs sphere_tick): a ball of SPHERE_SLOTS discs lying on its surface, the ring's pills on the slots nearest the front at rest and
// faint ghosts on the rest, turned by an orbit controller ---

// A direction: x right, y up, z toward the viewer (the screen's y is -y)
pub type V3 = [f32; 3];

pub const SPHERE_SLOTS: usize = 32;
pub const SPHERE_R: f32 = 150.0; // logical px a radian at the front of the ball (the distance adds to it)
pub const SPHERE_LIMB: f32 = 0.784_464_5; // the ball's outline as the camera sees it, of SPHERE_R
pub const SPHERE_DEAD: f32 = 10.0; // logical px round the press point that turn nothing and select nothing
pub const SPHERE_TAP_DEAD: f32 = 26.0; // and that select nothing while the press may still be a tap (app.rs DEAD_ZONE)
pub const SPHERE_HOT: f32 = 1.14; // the selected disc is drawn this much bigger
pub const SPHERE_HOT_ICON: f32 = 1.35; // and its icon this much
pub const SPHERE_ICON: f32 = 0.36; // an icon is this much of its disc across
const SPHERE_DISC: f64 = 0.46; // a disc's radius, of the angle to its nearest neighbour: an even gap of about 8 %
const SPHERE_STAGGER: f32 = 14.0; // ms between pills as it opens
const SPHERE_GHOST_ORDER: f32 = 0.6; // a ghost opens with the slot's index times this as its order
const SPHERE_CAM: f32 = 4.2; // the camera's distance from the centre, in radii
const SPHERE_RIM: f32 = 1.0 / SPHERE_CAM; // the depth of the outline the camera sees: a disc centred behind it is culled
const SPHERE_SPRING: (f32, f32) = (380.0, 0.6); // each disc grows out of the cursor on it (response ms, damping)
const SPHERE_SPRING_MS: f32 = 640.0; // spring_keys(SPHERE_SPRING)'s length: settled, it is exactly 1
const SPHERE_SWING: f32 = 0.9; // radians the ball swings in about the vertical as it opens
const YAW_PER_PX: f32 = 0.72; // degrees: 250 px is half a turn
const PITCH_PER_PX: f32 = 0.55;
const YAW_MAX: f32 = 185.0;
const PITCH_MAX: f32 = 80.0;
const SPHERE_FOLLOW: f32 = 0.07; // s: the ball eases after the pointer
const SPHERE_STILL: (f32, f32) = (40.0, 0.12); // a pointer under 40 px/s for 0.12 s is still: the ball settles
const SPHERE_LET_GO: f32 = 5.0; // logical px the pointer moves from where it stopped before the settle lets go
const SPHERE_HYSTERESIS: f32 = 4.0; // degrees another pill must be nearer the front to take the selection

fn dot3(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// A turn, as a unit quaternion
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub w: f32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Quat {
    pub const ID: Quat = Quat { w: 1.0, x: 0.0, y: 0.0, z: 0.0 };

    // `ang` radians about `axis` (any length; none: no turn)
    pub fn axis(axis: V3, ang: f32) -> Self {
        let l = dot3(axis, axis).sqrt();
        if l < 1e-9 || ang.abs() < 1e-9 {
            return Quat::ID;
        }
        let s = (ang / 2.0).sin() / l;
        Quat { w: (ang / 2.0).cos(), x: axis[0] * s, y: axis[1] * s, z: axis[2] * s }
    }

    // `b`, then self
    pub fn mul(self, b: Quat) -> Self {
        let a = self;
        Quat {
            w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
            x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
            y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
            z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        }
    }

    fn len(self) -> f32 {
        (self.w * self.w + self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }

    fn unit(self) -> Self {
        let l = self.len();
        if l < 1e-12 {
            return Quat::ID;
        }
        Quat { w: self.w / l, x: self.x / l, y: self.y / l, z: self.z / l }
    }

    pub fn rotate(self, v: V3) -> V3 {
        let Quat { w, x, y, z } = self;
        let t = [2.0 * (y * v[2] - z * v[1]), 2.0 * (z * v[0] - x * v[2]), 2.0 * (x * v[1] - y * v[0])];
        [v[0] + w * t[0] + (y * t[2] - z * t[1]), v[1] + w * t[1] + (z * t[0] - x * t[2]), v[2] + w * t[2] + (x * t[1] - y * t[0])]
    }

    // `t` of the way to `b`, the short way round
    pub fn slerp(self, b: Quat, t: f32) -> Self {
        let mut d = self.w * b.w + self.x * b.x + self.y * b.y + self.z * b.z;
        let b = if d < 0.0 {
            d = -d;
            Quat { w: -b.w, x: -b.x, y: -b.y, z: -b.z }
        } else {
            b
        };
        let (wa, wb) = if d > 0.9995 {
            (1.0 - t, t)
        } else {
            let th = d.acos();
            let s = th.sin();
            (((1.0 - t) * th).sin() / s, (t * th).sin() / s)
        };
        Quat { w: self.w * wa + b.w * wb, x: self.x * wa + b.x * wb, y: self.y * wa + b.y * wb, z: self.z * wa + b.z * wb }.unit()
    }

    // The shortest turn taking unit `a` to unit `b`
    pub fn from_to(a: V3, b: V3) -> Self {
        let d = dot3(a, b);
        if d > 0.999_999 {
            return Quat::ID;
        }
        if d < -0.999_999 {
            let p = if a[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            return Quat::axis(cross3(a, p), std::f32::consts::PI);
        }
        let c = cross3(a, b);
        Quat { w: 1.0 + d, x: c[0], y: c[1], z: c[2] }.unit()
    }
}

// The ball's slots (sphere_slots): where each disc sits, its tangent frame (east, north), the discs' radius in radians
// and the turn at rest
pub struct Slots {
    pub c: [V3; SPHERE_SLOTS],
    pub e: [V3; SPHERE_SLOTS],
    pub n: [V3; SPHERE_SLOTS],
    pub radius: f32,
    pub base: Quat,
    rest: [[f64; 3]; SPHERE_SLOTS], // each slot at rest (sphere_assign)
}

type D3 = [f64; 3];

fn dot64(a: D3, b: D3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit64(a: D3) -> D3 {
    let l = dot64(a, a).sqrt();
    let l = if l > 0.0 { l } else { 1.0 };
    [a[0] / l, a[1] / l, a[2] / l]
}

fn ang64(a: D3, b: D3) -> f64 {
    dot64(a, b).clamp(-1.0, 1.0).acos()
}

// n points evenly over a sphere (a golden-angle spiral, top to bottom)
fn fib64(n: usize) -> Vec<D3> {
    (0..n)
        .map(|i| {
            let y = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
            let r = (1.0 - y * y).max(0.0).sqrt();
            let a = i as f64 * 2.399_963_229_728_653;
            [r * a.cos(), y, r * a.sin()]
        })
        .collect()
}

// Quaternion [w, x, y, z] steps in f64 for the rest turn (as Quat's)
fn qaxis64(ax: D3, an: f64) -> [f64; 4] {
    let s = (an / 2.0).sin() / dot64(ax, ax).sqrt();
    [(an / 2.0).cos(), ax[0] * s, ax[1] * s, ax[2] * s]
}

fn qrot64(q: [f64; 4], v: D3) -> D3 {
    let [w, x, y, z] = q;
    let t = [2.0 * (y * v[2] - z * v[1]), 2.0 * (z * v[0] - x * v[2]), 2.0 * (x * v[1] - y * v[0])];
    [v[0] + w * t[0] + (y * t[2] - z * t[1]), v[1] + w * t[1] + (z * t[0] - x * t[2]), v[2] + w * t[2] + (x * t[1] - y * t[0])]
}

fn qmul64(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
        a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
        a[0] * b[2] - a[1] * b[3] + a[2] * b[0] + a[3] * b[1],
        a[0] * b[3] + a[1] * b[2] - a[2] * b[1] + a[3] * b[0],
    ]
}

// SPHERE_SLOTS points spread evenly (the spiral relaxed until they repel evenly: no rows or poles), a disc's radius from
// the nearest two, and the rest turn: the view that leaves the middle clear (nothing selected at rest, like the ring's
// empty centre) while showing as many discs as it can, by yaw then pitch so up stays up. In f64 and in the
// steps of settings/look.js sphereSlots, so the two agree (tests/fixtures/sphere-rest.txt).
fn make_slots() -> Slots {
    let mut p = fib64(SPHERE_SLOTS);
    for _ in 0..400 {
        let was = p.clone();
        for (i, a) in was.iter().enumerate() {
            let mut f = [0.0f64; 3];
            for (j, b) in was.iter().enumerate() {
                if i != j {
                    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
                    let l = dot64(d, d).sqrt();
                    let l = if l > 0.0 { l } else { 1e-6 };
                    for k in 0..3 {
                        f[k] += d[k] / (l * l * l);
                    }
                }
            }
            let r = dot64(f, *a);
            let f = [f[0] - r * a[0], f[1] - r * a[1], f[2] - r * a[2]];
            p[i] = unit64([a[0] + f[0] * 0.02, a[1] + f[1] * 0.02, a[2] + f[2] * 0.02]);
        }
    }
    let mut near = 9.0f64;
    for i in 0..p.len() {
        for j in i + 1..p.len() {
            near = near.min(ang64(p[i], p[j]));
        }
    }
    let (mut best, mut score) = ([0.0, 0.0, 1.0], -1e9);
    for v in fib64(1500) {
        let (mut sum, mut dmin) = (0.0f64, 9.0f64);
        for c in &p {
            let d = dot64(v, *c);
            if d > 0.0 {
                sum += d;
            }
            dmin = dmin.min(d.clamp(-1.0, 1.0).acos());
        }
        let s = 1.5 * dmin.min(0.4) + 0.3 * sum / p.len() as f64;
        if s > score {
            (score, best) = (s, v);
        }
    }
    let qy = qaxis64([0.0, 1.0, 0.0], -best[0].atan2(best[2]));
    let b2 = qrot64(qy, best);
    let base = qmul64(qaxis64([1.0, 0.0, 0.0], b2[1].atan2(b2[2])), qy);
    let f = |v: D3| [v[0] as f32, v[1] as f32, v[2] as f32];
    let mut slots = Slots {
        c: [[0.0; 3]; SPHERE_SLOTS],
        e: [[0.0; 3]; SPHERE_SLOTS],
        n: [[0.0; 3]; SPHERE_SLOTS],
        radius: (near * 0.5 * (2.0 * SPHERE_DISC)) as f32,
        base: Quat { w: base[0] as f32, x: base[1] as f32, y: base[2] as f32, z: base[3] as f32 },
        rest: [[0.0; 3]; SPHERE_SLOTS],
    };
    for (i, c) in p.iter().enumerate() {
        let e0 = [c[2], 0.0, -c[0]]; // up × c
        let e = if dot64(e0, e0).sqrt() < 1e-3 { [1.0, 0.0, 0.0] } else { unit64(e0) };
        let n = [c[1] * e[2] - c[2] * e[1], c[2] * e[0] - c[0] * e[2], c[0] * e[1] - c[1] * e[0]];
        (slots.c[i], slots.e[i], slots.n[i], slots.rest[i]) = (f(*c), f(e), f(n), qrot64(base, *c));
    }
    slots
}

pub fn sphere_slots() -> &'static Slots {
    static SLOTS: std::sync::OnceLock<Slots> = std::sync::OnceLock::new();
    SLOTS.get_or_init(make_slots)
}

// A ring of n pills' slots, in ring order: the slots nearest the front at rest, spread as far apart as that allows (the
// next pill goes where it is near the front and far from the others), numbered clockwise from the top
pub fn sphere_assign(n: usize) -> Vec<usize> {
    let fr = &sphere_slots().rest;
    let mut chosen: Vec<usize> = Vec::new();
    for _ in 0..n.min(SPHERE_SLOTS) {
        let (mut bi, mut bs) = (0, -1e9);
        for (i, f) in fr.iter().enumerate() {
            if chosen.contains(&i) {
                continue;
            }
            let far = chosen.iter().map(|&c| ang64(*f, fr[c])).fold(f64::INFINITY, f64::min);
            let s = -ang64(*f, [0.0, 0.0, 1.0]) + 0.9 * if chosen.is_empty() { 0.0 } else { far.min(1.7) };
            if s > bs {
                (bi, bs) = (i, s);
            }
        }
        chosen.push(bi);
    }
    let at = |i: usize| fr[i][0].atan2(fr[i][1]).rem_euclid(std::f64::consts::TAU);
    chosen.sort_by(|&a, &b| at(a).total_cmp(&at(b)));
    chosen
}

// The pill nearest the front with the ball turned by q, and its angle from the front
pub fn sphere_front(pts: &[V3], q: Quat) -> (usize, f32) {
    let (i, z) = pts.iter().enumerate().fold((0, -2.0f32), |b, (i, p)| {
        let z = q.rotate(*p)[2];
        if z > b.1 {
            (i, z)
        } else {
            b
        }
    });
    (i, z.clamp(-1.0, 1.0).acos())
}

// Whether the pointer at `off` (logical px from the press point) is out far enough to select: SPHERE_DEAD, but while
// the press may still be a tap as far as the circle's dead zone, so a mouse that slipped a little on a quick tap leaves
// the ball open for clicking (as the circle does) instead of running whatever pill is in front at rest
pub fn sphere_away(off: (f32, f32), may_tap: bool) -> bool {
    off.0.hypot(off.1) > if may_tap { SPHERE_TAP_DEAD } else { SPHERE_DEAD }
}

// The selection: the front-most pill once the pointer has left the dead zone (`away`), so a release while it still
// turns picks something; the selected one keeps it until another is nearer the front by SPHERE_HYSTERESIS. Never a
// pill that can't be seen: a small ring turned far round has its pills all behind the outline, and then nothing is.
pub fn sphere_pick(pts: &[V3], q: Quat, prev: Option<usize>, away: bool) -> Option<usize> {
    if !away || pts.is_empty() {
        return None;
    }
    let seen = |p: usize| q.rotate(pts[p])[2] > SPHERE_RIM;
    let (i, a) = sphere_front(pts, q);
    match prev.filter(|&p| p != i && p < pts.len() && seen(p)) {
        Some(p) if q.rotate(pts[p])[2].clamp(-1.0, 1.0).acos() < a + SPHERE_HYSTERESIS.to_radians() => Some(p),
        _ => seen(i).then_some(i),
    }
}

// A disc on screen with the ball turned so its centre is at `c` and its tangent frame (east, north) at `e`, `n` (a
// perspective camera SPHERE_CAM radii away): its centre in radii (the screen's y down; the front's would be 0, 0); the
// 2D affine that lays the disc, drawn upright at its size at the front, on the surface (its x goes to (m[0], m[1]), its
// y down to (m[2], m[3])), so a disc toward the rim is an ellipse turned along the outline; its depth; its opacity for
// that depth (0 once its centre is behind the outline: culled; a pill's glass dims to 72 % toward the rim, a ghost's to
// 35 %); its icon's opacity; and the size of the icon, which is drawn upright and not skewed (overlay.slint), for how
// much the disc faces the viewer (never wider than the ellipse's short side).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiscPose {
    pub x: f32,
    pub y: f32,
    pub m: [f32; 4],
    pub z: f32,
    pub opacity: f32,
    pub icon: f32,
    pub facing: f32,
}

pub fn disc_pose(c: V3, e: V3, n: V3, real: bool) -> DiscPose {
    let k = (SPHERE_CAM - 1.0) / (SPHERE_CAM - c[2]);
    let dk = k / (SPHERE_CAM - c[2]);
    // The projection's derivative along a tangent: the flat disc as the camera sees it, to a few percent
    let along = |t: V3| (t[0] * k + c[0] * dk * t[2], -(t[1] * k + c[1] * dk * t[2]));
    let ((ex, ey), (nx, ny)) = (along(e), along(n));
    let m = [ex, ey, -nx, -ny];
    let det = (m[0] * m[3] - m[1] * m[2]).abs();
    let s2 = m.iter().map(|v| v * v).sum::<f32>();
    let short = ((s2 - (s2 * s2 - 4.0 * det * det).max(0.0).sqrt()) / 2.0).max(0.0).sqrt();
    let depth = if real { 1.0 - 0.28 * (1.0 - smoothstep(-0.1, 0.5, c[2])) } else { 1.0 - 0.65 * (1.0 - smoothstep(-0.1, 0.6, c[2])) };
    DiscPose {
        x: c[0] * k,
        y: -c[1] * k,
        m,
        z: c[2],
        opacity: smoothstep(SPHERE_RIM, SPHERE_RIM + 0.12, c[2]) * depth,
        icon: smoothstep(0.12, 0.4, c[2]),
        facing: det.sqrt().min(2.0 * short),
    }
}

// Half the box (in radii) every disc stays inside at any turn, as it opens (its spring overshoots under 10 %) and with
// the selected one SPHERE_HOT
pub const SPHERE_EXTENT: f32 = 1.05;

// The open `t` ms in: how far a disc opening as the `order`-th has grown out of the cursor (a spring, SPHERE_STAGGER
// apart; exactly 1 once settled), and the ball's swing in
pub fn sphere_open(t: f32, order: f32) -> f32 {
    let t = t - order * SPHERE_STAGGER;
    if t >= SPHERE_SPRING_MS {
        1.0
    } else {
        spring(t, SPHERE_SPRING.0, SPHERE_SPRING.1)
    }
}

pub fn sphere_swing(t: f32) -> Quat {
    Quat::axis([0.0, 1.0, 0.0], -SPHERE_SWING * (1.0 - sphere_open(t, 0.0).clamp(0.0, 1.0)))
}

// A ghost on slot i opens as this order (the pills open as their ring order, 0 to 9, all within the ghosts' time)
pub fn ghost_order(i: usize) -> f32 {
    i as f32 * SPHERE_GHOST_ORDER
}

// How long the whole ball takes to open (ms)
pub fn sphere_open_ms() -> u32 {
    (ghost_order(SPHERE_SLOTS - 1) * SPHERE_STAGGER + SPHERE_SPRING_MS).ceil() as u32
}

// The held ball (position control): the pointer's offset from the press point (logical px, the
// screen's y down) is the turn, yaw YAW_PER_PX and pitch PITCH_PER_PX a px past the dead zone. The sign is "Aim": moving
// toward a pill brings it to the front, as moving toward one picks it in the circle. Back at the press point it is at
// rest. It follows in SPHERE_FOLLOW; a pointer still for a moment settles it onto a pill (blended in over about 140
// ms, out in 40), so a stop is always a clean selection. The pill is chosen once, as the pointer stops, and kept until
// the pointer moves SPHERE_LET_GO px from there: chosen afresh every tick, a pointer resting between two pills flipped it
// with each pixel of a hand's tremor and hauled the ball from one to the other (tests: sphere_rests_between_two_pills).
pub struct SphereCtl {
    pub slots: Vec<usize>, // each pill's slot (sphere_assign), in ring order
    pub pts: Vec<V3>,      // and where that is on the ball
    pub base: Quat,        // at rest
    pub q: Quat,
    spacing: f32, // about the angle between neighbours
    last: (f32, f32),
    vel: (f32, f32),    // the pointer's velocity (px/s, smoothed: a tremor's back and forth cancels out, its path wouldn't)
    still: f32,         // s it has been still
    snap: f32,          // how much the settle holds (0–1)
    pin: Option<usize>, // the pill it settles on
    pin_at: (f32, f32), // where the pointer was when that was chosen
    pin_age: f32,       // s since
    held: bool,         // the pointer is still within SPHERE_LET_GO of there: the settle holds
    sel: Option<usize>, // the selection pick last made
}

impl SphereCtl {
    pub fn new(n: usize) -> Self {
        let s = sphere_slots();
        let slots = sphere_assign(n);
        let pts = slots.iter().map(|&i| s.c[i]).collect();
        let spacing = (4.0 * std::f32::consts::PI / n.max(6) as f32).sqrt();
        SphereCtl {
            slots,
            pts,
            base: s.base,
            q: s.base,
            spacing,
            last: (0.0, 0.0),
            vel: (0.0, 0.0),
            still: 0.0,
            snap: 0.0,
            pin: None,
            pin_at: (0.0, 0.0),
            pin_age: 0.0,
            held: false,
            sel: None,
        }
    }

    // Where the offset turns the ball, before it settles
    pub fn target(&self, (ox, oy): (f32, f32)) -> Quat {
        let len = ox.hypot(oy);
        let m = (len - SPHERE_DEAD).max(0.0);
        if m <= 0.0 {
            return self.base;
        }
        // Aim: right turns the front to the left (a negative turn about y), down turns it up (negative about x)
        let yaw = (-ox / len * m * YAW_PER_PX).clamp(-YAW_MAX, YAW_MAX).to_radians();
        let pitch = (-oy / len * m * PITCH_PER_PX).clamp(-PITCH_MAX, PITCH_MAX).to_radians();
        Quat::axis([1.0, 0.0, 0.0], pitch).mul(Quat::axis([0.0, 1.0, 0.0], yaw)).mul(self.base)
    }

    // `dt` s on, the pointer at `off`
    pub fn step(&mut self, dt: f32, off: (f32, f32)) -> Quat {
        let dt = dt.clamp(0.0, 0.05);
        let mut target = self.target(off);
        if dt > 0.0 {
            let k = 1.0 - (-dt / 0.06).exp();
            self.vel.0 += ((off.0 - self.last.0) / dt - self.vel.0) * k;
            self.vel.1 += ((off.1 - self.last.1) / dt - self.vel.1) * k;
        }
        self.last = off;
        let slow = self.vel.0.hypot(self.vel.1) < SPHERE_STILL.0;
        self.still = if slow { self.still + dt } else { 0.0 };
        let away = off.0.hypot(off.1) > SPHERE_DEAD;
        self.pin_age += dt;
        let out = (off.0 - self.pin_at.0).hypot(off.1 - self.pin_at.1) > SPHERE_LET_GO;
        // Out of there slower than SPHERE_STILL (on average or now), it crept: the settle chooses again from there, not
        // letting go
        let crept = self.held && out && (slow || self.pin_age * SPHERE_STILL.0 > SPHERE_LET_GO);
        self.held &= away && !out;
        // Chosen as the pointer stops: the pill nearest where the pointer aims, but the selection while no other is
        // nearer by the hysteresis, so the two agree
        if away
            && !self.held
            && (crept || (slow && self.still > SPHERE_STILL.1))
            && !self.pts.is_empty()
            && sphere_front(&self.pts, target).1 < 0.9 * self.spacing
        {
            if let Some(p) = sphere_pick(&self.pts, target, self.sel.or(self.pin), true) {
                (self.pin, self.pin_at, self.pin_age, self.held) = (Some(p), off, 0.0, true);
            }
        }
        // In over 140 ms; out in 40, so a move off a pill isn't held back (an instant let go would jerk the ball)
        let rate = if self.held { 7.0 } else { -25.0 };
        self.snap = (self.snap + rate * dt).clamp(0.0, 1.0);
        if let Some(p) = self.pin.filter(|_| self.snap > 0.0 && away) {
            let on = Quat::from_to(target.rotate(self.pts[p]), [0.0, 0.0, 1.0]).mul(target);
            target = target.slerp(on, self.snap);
        }
        self.q = self.q.slerp(target, 1.0 - (-dt / SPHERE_FOLLOW).exp());
        self.q
    }

    // The selection with the ball turned by q (sphere_pick), but while it settles the pill it settles on, so the
    // selection never runs ahead to a pill the ball is about to leave
    pub fn pick(&mut self, q: Quat, prev: Option<usize>, away: bool) -> Option<usize> {
        let pinned = self.pin.filter(|&p| self.held && away && q.rotate(self.pts[p])[2] > SPHERE_RIM);
        self.sel = pinned.or_else(|| sphere_pick(&self.pts, q, prev, away));
        self.sel
    }
}

// --- The welcome window (Settings' :welcome) ---

// Whether it opens at startup: once, on a fresh install (onboarded false: store.rs), never over a settings file that
// couldn't be read (the defaults run then); a test build (not installed) only when asked (--welcome), which opens it
// whatever onboarded says, so it can be tried again
pub fn welcome_opens(asked: bool, installed: bool, unreadable: bool, onboarded: bool) -> bool {
    asked || installed && !unreadable && !onboarded
}

// While the welcome window is open (`welcome`) a press (ring hotkey, pill hotkey, gesture) starts nothing, so a first
// run's stray press doesn't open the user's rings over it; one that gets Try it's practice (`practice`) still runs
pub fn welcome_blocks(welcome: bool, practice: bool) -> bool {
    welcome && !practice
}

// --- Built-in models (core/builtin) ---

// The catalog role this PC is recommended (Settings → Models): "general" (the 4B) with a GPU of 6 GB or more, or 16 GB of
// RAM and a CPU with AVX2 (Windows reports a 16 GB PC as ~15.7); "general-light" (the 2B) otherwise. "minimal" (the
// 0.8B) is only ever picked by hand.
pub fn builtin_role(ram_gb: f64, vram_gb: f64, avx2: bool) -> &'static str {
    if vram_gb >= 6.0 || ram_gb >= 15.0 && avx2 {
        "general"
    } else {
        "general-light"
    }
}

// The small model for Rondell's own quick jobs (answer titles, which conversation a prompt continues) and its yes
// threshold: the 2B ("general-light") on a PC the 4B is recommended for, else the 0.8B ("minimal"), which leans to yes
// and needs 0.6 (measured on 42 conversations with model-written titles and summaries: the 2B
// 83 % at 0.41, the 0.8B 81-88 % at 0.6, its leave-one-out threshold, against 76-79 % at 0.5). A 4 GB PC reports ~3.8.
// None: too little memory for either.
pub fn small_role(ram_gb: f64, vram_gb: f64, avx2: bool) -> Option<(&'static str, f64)> {
    if builtin_role(ram_gb, vram_gb, avx2) == "general" {
        Some(SMALL_2B)
    } else if ram_gb >= 3.5 {
        Some(SMALL_08B)
    } else {
        None
    }
}

const SMALL_2B: (&str, f64) = ("general-light", 0.41);
const SMALL_08B: (&str, f64) = ("minimal", 0.6);

// The other small model and its own threshold, for a PC whose pick isn't downloaded but that one is
pub fn small_other(role: &str) -> (&'static str, f64) {
    if role == SMALL_2B.0 {
        SMALL_08B
    } else {
        SMALL_2B
    }
}

// Where a 206 reply's body starts ("bytes 100-199/200" → 100)
pub fn content_range_start(value: &str) -> Option<u64> {
    let rest = value.trim().strip_prefix("bytes ")?;
    let (start, _) = rest.split_once('-')?;
    start.trim().parse().ok()
}

// A catalog archive's extension: it unpacks into a folder beside it (archive_dir)
pub const ARCHIVE: &str = ".tar.bz2";

// A catalog file's name in its folder (ext ".gguf" for a model, ".zip" for the runtime, ARCHIVE for an archive): a plain
// name, nothing that could reach another folder
pub fn download_name_ok(name: &str, ext: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(ext)
        && name.len() <= 120
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        // an archive's folder takes the rest of its name, and Windows drops a folder name's last dot
        && (ext != ARCHIVE || !name[..name.len() - ARCHIVE.len()].ends_with('.'))
}

// The folder a catalog archive unpacks into, beside it: its name without ARCHIVE; None: not an archive's name
pub fn archive_dir(name: &str) -> Option<&str> {
    download_name_ok(name, ARCHIVE).then(|| &name[..name.len() - ARCHIVE.len()])
}

// --- What the selection is, and the small model's yes/no (core/route) ---

// At most n characters of a text (cut on a character)
pub fn cut_chars(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

// An answer as text to read (titles, routing, a later step): an OpenUI program (panel.openui; its first line a statement
// such as `root = Card(`, as qs-page.js openuiSource tells) is its strings, one a line, without the short lowercase ones
// that pick a look ("info", "grouped"); anything else as it is
pub fn answer_plain(text: &str) -> String {
    let t = text.trim_start();
    let t = t
        .strip_prefix("```openui-lang")
        .or_else(|| t.strip_prefix("```openui"))
        .or_else(|| t.strip_prefix("```"))
        .map_or(t, |r| r.trim_start_matches([' ', '\t']).strip_prefix('\n').unwrap_or(r));
    let first = t.lines().next().unwrap_or("");
    let statement = first.split_once('=').is_some_and(|(name, call)| {
        let name = name.trim_end();
        let call = call.trim_start();
        name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && call.starts_with(|c: char| c.is_ascii_uppercase())
            && call.find('(').is_some_and(|i| call[..i].trim_end().chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    });
    if !statement {
        return text.to_string();
    }
    let look = |s: &str| {
        s.len() <= 14 && s.starts_with(|c: char| c.is_ascii_lowercase()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    let mut out: Vec<String> = Vec::new();
    let mut chars = t.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut s = String::new();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => s.push('\n'),
                    Some('t') => s.push('\t'),
                    Some(o) => s.push(o),
                    None => {}
                },
                _ => s.push(c),
            }
        }
        if !s.trim().is_empty() && !look(&s) {
            out.push(without_cites(&s));
        }
    }
    out.join("\n")
}

// Claude's citation tags left in a string (`<cite index="3-1">`, `</cite>`; turn.rs literal_cites cites them) go
fn without_cites(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.find("<cite") {
        out += &rest[..i];
        let Some(j) = rest[i..].find('>') else {
            rest = &rest[i..];
            break;
        };
        rest = &rest[i + j + 1..];
    }
    (out + rest).replace("</cite>", "")
}

// A vector at unit length (a zero vector stays as it is)
pub fn unit(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

// Each label's examples averaged, at unit length; labels in the order they first come
pub fn centroids(examples: &[(&str, Vec<f32>)]) -> Vec<(String, Vec<f32>)> {
    let mut out: Vec<(String, Vec<f32>)> = Vec::new();
    for (label, v) in examples {
        match out.iter_mut().find(|(l, _)| l == label) {
            Some((_, sum)) => sum.iter_mut().zip(v).for_each(|(s, x)| *s += x),
            None => out.push((label.to_string(), v.clone())),
        }
    }
    out.iter_mut().for_each(|(_, v)| unit(v));
    out
}

// The label of the closest centroid (all unit length: the largest dot product)
pub fn nearest<'a>(centroids: &'a [(String, Vec<f32>)], v: &[f32]) -> Option<&'a str> {
    centroids.iter().map(|(l, c)| (l, dot(c, v))).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(l, _)| l.as_str())
}

// P(yes) from the first token's top logprobs: yes against no, any case or spacing (the prompt asks for English yes or
// no); None when neither is there
pub fn p_yes<'a>(top: impl IntoIterator<Item = (&'a str, f64)>) -> Option<f64> {
    let (mut yes, mut no) = (0.0, 0.0);
    for (token, logprob) in top {
        match token.trim().to_lowercase().as_str() {
            "yes" => yes += logprob.exp(),
            "no" => no += logprob.exp(),
            _ => {}
        }
    }
    (yes + no > 0.0).then(|| yes / (yes + no))
}

// The languages a file search is translated into (files::translations): the user's languages' English names (as
// settings/base.js LANGUAGES names them), in order, at most `max`; a code without a name is left out, and Nynorsk beside
// Bokmål (Windows' "no" is both). None: fewer than two, nothing to translate between.
pub fn translation_languages(codes: &[String], max: usize) -> Option<Vec<&'static str>> {
    const NAMES: [(&str, &str); 21] = [
        ("en", "English"),
        ("cs", "Czech"),
        ("da", "Danish"),
        ("nl", "Dutch"),
        ("et", "Estonian"),
        ("fi", "Finnish"),
        ("fr", "French"),
        ("de", "German"),
        ("is", "Icelandic"),
        ("it", "Italian"),
        ("lv", "Latvian"),
        ("lt", "Lithuanian"),
        ("nb", "Norwegian Bokmål"),
        ("nn", "Norwegian Nynorsk"),
        ("pl", "Polish"),
        ("pt", "Portuguese"),
        ("ro", "Romanian"),
        ("ru", "Russian"),
        ("es", "Spanish"),
        ("sv", "Swedish"),
        ("uk", "Ukrainian"),
    ];
    let both = codes.iter().any(|c| c == "nb");
    let names: Vec<&str> = codes.iter().filter(|c| !(both && *c == "nn")).filter_map(|c| NAMES.iter().find(|n| n.0 == c).map(|n| n.1)).take(max).collect();
    (names.len() >= 2).then_some(names)
}

// Windows' language tags ("de-DE", "nb-NO") as ISO 639-1 codes, in order, once each; Norwegian ("no") is both its
// written forms
pub fn language_codes<'a>(tags: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let code = tag.trim().split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
        let codes = if code == "no" { vec!["nb".to_string(), "nn".to_string()] } else { vec![code] };
        for c in codes {
            if c.len() == 2 && c.bytes().all(|b| b.is_ascii_lowercase()) && !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

// The words a language detector should see: no codes (ASCII letters with digits, "ZQX001"), and no all-caps words
// beside lowercase ones (acronyms, markers). One such token in a sentence made lingua call English Estonian;
// all-caps text is kept, as is a word with other letters (unspaced CJK: "今日はiPhone15を")
pub fn language_words(text: &str) -> String {
    let letters = |w: &str| w.chars().filter(|c| c.is_alphabetic()).collect::<Vec<_>>();
    let code = |w: &str| w.bytes().any(|b| b.is_ascii_digit()) && w.bytes().any(|b| b.is_ascii_alphabetic()) && letters(w).iter().all(char::is_ascii);
    let caps = |w: &str| letters(w).len() >= 2 && letters(w).iter().all(|c| c.is_uppercase());
    let words: Vec<&str> = text.split_whitespace().filter(|w| !code(w)).collect();
    let lower = words.iter().any(|w| w.chars().any(char::is_lowercase));
    words.into_iter().filter(|w| !(lower && caps(w))).collect::<Vec<_>>().join(" ")
}

// A key typed into a page window whose page isn't ready (panel.rs Panel::hold_keys): WM_CHAR's UTF-16 unit `c` into
// `held`. Backspace takes the last character back, Enter is a line break, other control keys type nothing.
pub fn hold_char(held: &mut Vec<u16>, c: u16) {
    match c {
        0x08 => {
            if held.pop().is_some_and(|u| (0xdc00..=0xdfff).contains(&u)) && held.last().is_some_and(|u| (0xd800..=0xdbff).contains(u)) {
                held.pop();
            }
        }
        0x0d => held.push(0x0a),
        0x20.. if c != 0x7f => held.push(c),
        _ => {}
    }
}

// A text that runs right to left (overlay.slint Pill.rtl): its first letter is Hebrew, Arabic, Syriac, Thaana, N'Ko or
// another right-to-left script's, as the text layout's own first-strong rule decides
pub fn rtl(text: &str) -> bool {
    text.chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(|c| matches!(c as u32, 0x0590..=0x08ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1efff))
}

// A text's letters, and how many of them are Latin or Cyrillic (the scripts of the detector's languages)
pub fn script_letters(text: &str) -> (usize, usize) {
    let latin_cyrillic = |c: char| matches!(c as u32, 0x41..=0x5a | 0x61..=0x7a | 0xc0..=0x24f | 0x1e00..=0x1eff | 0x400..=0x52f);
    text.chars().filter(|c| c.is_alphabetic()).fold((0, 0), |(n, lc), c| (n + 1, lc + latin_cyrillic(c) as usize))
}

// Letters from which a text the detector can't place (None) is another language even in a script its languages use;
// below that it's too short to tell ("OK", "Hi", "5 kg")
pub const FOREIGN_LETTERS: usize = 20;

// "prose" (one of the user's languages) or "foreign", from the language the detector found (an ISO 639-1 code; None: it
// couldn't tell), whether it knows each of the user's, and the text's letters (script_letters). Bokmål and Nynorsk count
// as one; text without letters is in no language, so it isn't foreign. Undecided text is foreign only when it's mostly
// in a script none of the detector's languages use, or long enough to tell, and every user language is one it knows.
pub fn prose_or_foreign(detected: Option<&str>, user: &[String], known: impl Fn(&str) -> bool, (letters, latin_cyrillic): (usize, usize)) -> &'static str {
    let norsk = |c: &str| if c == "nn" { "nb".to_string() } else { c.to_string() };
    let foreign = match detected {
        _ if letters == 0 => false,
        Some(d) => !user.iter().any(|u| norsk(u) == norsk(d)),
        None => (latin_cyrillic * 2 < letters || letters >= FOREIGN_LETTERS) && user.iter().all(|u| known(u)),
    };
    if foreign {
        "foreign"
    } else {
        "prose"
    }
}

// FNV-1a (64 bits): a cache key that stays the same from build to build, unlike std's hasher
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ *b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

// --- Answers (core/answers) ---

// An answer's title until the small model names it, or when it can't: the question's first line, at most 60
// characters, cut at a word
pub fn short_title(question: &str) -> String {
    let line = question.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= 60 {
        return words;
    }
    let cut = cut_chars(&words, 59);
    // 30 characters, not bytes: the page's shortTitle cuts the same way
    let at = cut.rfind(' ').filter(|&i| cut[..i].chars().count() >= 30).unwrap_or(cut.len());
    format!("{}…", cut[..at].trim_end_matches([' ', ',', ';', ':', '.', '-']))
}

// Every word of `words` (parted by spaces) is somewhere in `text`, any case (the Chat panel step's conversation by
// words); no words: false
pub fn has_words(text: &str, words: &str) -> bool {
    let text = text.to_lowercase();
    let mut words = words.split_whitespace().peekable();
    words.peek().is_some() && words.all(|w| text.contains(&w.to_lowercase()))
}

// The recent conversation a new prompt may continue (core/answers/session.rs): the most similar one by the embedding
// model's cosine (of equals the first, the newest), only from `floor` up; below it the prompt is new without asking
// the small model. A conversation without a vector (NaN) is never picked, nor hides another.
pub fn session_pick(sims: &[f32], floor: f32) -> Option<usize> {
    let best = sims.iter().enumerate().filter(|(_, s)| s.is_finite()).fold(None, |best: Option<(usize, f32)>, (i, &s)| match best {
        Some((_, b)) if b >= s => best,
        _ => Some((i, s)),
    });
    best.filter(|&(_, s)| s >= floor).map(|(i, _)| i)
}

// A prompt as it's compared with a conversation's question for a repeat: lowercase, letters and digits of any script
// only, one space between words
pub fn session_words(text: &str) -> String {
    let text: String = text.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// The recent conversation whose question `prompt` repeats (session_words equal; of several the first, the newest).
// Text without letters or digits repeats nothing.
pub fn session_repeat<'a>(prompt: &str, questions: impl IntoIterator<Item = &'a str>) -> Option<usize> {
    let p = session_words(prompt);
    if p.is_empty() {
        return None;
    }
    questions.into_iter().position(|q| session_words(q) == p)
}

// The conversation a prompt continues: the one it repeats (session_repeat) whatever a model says; else the most similar
// from `floor` up (session_pick) when the small model's P(yes) reaches `yes_at`, or, when it couldn't answer (None),
// when the embedding model alone is `sure`
pub fn session_route(repeat: Option<usize>, sims: &[f32], p_yes: Option<f64>, yes_at: f64, floor: f32, sure: f32) -> Option<usize> {
    if repeat.is_some() {
        return repeat;
    }
    let best = session_pick(sims, floor)?;
    match p_yes {
        Some(p) => (p >= yes_at).then_some(best),
        None => (sims[best] >= sure).then_some(best),
    }
}

// What Enter does in a prompt bar that may continue a recent conversation (app.rs Cont)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContEnter {
    Send,     // as a new conversation, as before
    Show,     // the option row shows instead; Enter again continues
    Continue, // into the conversation the option names
    Wait,     // the check for this text isn't in yet: Enter waits for it a moment
}

// shown: the option shows; dismissed: Escape hid it (until the text changes); found: the check's answer for the text
// as it is (None: typed and not checked yet, or the check is still out)
pub fn cont_enter(shown: bool, dismissed: bool, found: Option<bool>) -> ContEnter {
    match (shown, dismissed, found) {
        (true, _, _) => ContEnter::Continue,
        (_, true, _) | (_, _, Some(false)) => ContEnter::Send,
        (_, _, Some(true)) => ContEnter::Show,
        (_, _, None) => ContEnter::Wait,
    }
}

// What of a text the log may keep when the request may echo in it (a provider's error can quote what it was sent):
// its first line, at most `max` characters, with "…" for every run of ECHO or more characters that one of `sent` holds,
// every whole `sent` text (trimmed, any case) and every word of 2+ letters or digits one of `sent` holds in any case
pub const ECHO: usize = 12;

pub fn log_safe(text: &str, sent: &[&str], max: usize) -> String {
    let line: Vec<char> = text.lines().next().unwrap_or("").chars().take(max).collect();
    let mut hide = vec![false; line.len()];
    for i in 0..line.len().saturating_sub(ECHO - 1) {
        let w: String = line[i..i + ECHO].iter().collect();
        if sent.iter().any(|s| s.contains(&w)) {
            hide[i..i + ECHO].iter_mut().for_each(|h| *h = true);
        }
    }
    // char by char on both sides, so a lowered match maps back to the line's characters
    fn lower(s: impl Iterator<Item = char>) -> String {
        s.flat_map(char::to_lowercase).collect()
    }
    let low_sent: Vec<String> = sent.iter().map(|s| lower(s.chars())).collect();
    let (mut low, mut from) = (String::new(), Vec::new());
    for (i, c) in line.iter().enumerate() {
        for l in c.to_lowercase() {
            low.push(l);
            from.extend(std::iter::repeat_n(i, l.len_utf8()));
        }
    }
    for s in low_sent.iter().map(|s| s.trim()).filter(|s| !s.is_empty() && s.len() <= low.len()) {
        let mut at = 0;
        while let Some(p) = low[at..].find(s) {
            let b = at + p;
            hide[from[b]..=from[b + s.len() - 1]].iter_mut().for_each(|h| *h = true);
            at = b + low[b..].chars().next().map_or(1, char::len_utf8);
        }
    }
    let mut i = 0;
    while i < line.len() {
        let n = line[i..].iter().take_while(|c| c.is_alphanumeric()).count();
        if n >= 2 {
            let w = lower(line[i..i + n].iter().copied());
            if low_sent.iter().any(|s| s.contains(&w)) {
                hide[i..i + n].iter_mut().for_each(|h| *h = true);
            }
        }
        i += n.max(1);
    }
    let mut out = String::new();
    for (i, c) in line.iter().enumerate() {
        if !hide[i] {
            out.push(*c);
        } else if i == 0 || !hide[i - 1] {
            out.push('…');
        }
    }
    out
}

// --- Record and replay (core/actions.rs, docs/actions-step.md) ---

// A recorded gap is capped at this; keys with a longer pause between them become two type actions
pub const GAP_MAX: u32 = 10_000;
pub const TYPE_PAUSE: u32 = 1500;

// ms from the end of the last action (an event's tick count) to this one's start; the first action has none. A time that
// went backwards (ticks wrap after 49 days) is 0.
pub fn action_gap(prev_end: Option<u32>, start: u32) -> u32 {
    let Some(prev) = prev_end else { return 0 };
    let d = start.wrapping_sub(prev);
    if d > u32::MAX / 2 {
        0
    } else {
        d.min(GAP_MAX)
    }
}

// Ramer–Douglas–Peucker: the points of a recorded mouse path [x, y, ms] that stay more than `eps` px from the segment
// between the points kept around them; the first and the last always stay
pub fn simplify_path(points: &[[i32; 3]], eps: f64) -> Vec<[i32; 3]> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let dist = |p: [i32; 3], a: [i32; 3], b: [i32; 3]| {
        let (px, py, ax, ay, bx, by) = (p[0] as f64, p[1] as f64, a[0] as f64, a[1] as f64, b[0] as f64, b[1] as f64);
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = dx * dx + dy * dy;
        let t = if len2 == 0.0 { 0.0 } else { (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0) };
        ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
    };
    let last = points.len() - 1;
    let mut keep = vec![false; points.len()];
    (keep[0], keep[last]) = (true, true);
    let mut todo = vec![(0, last)];
    while let Some((a, b)) = todo.pop() {
        let far = (a + 1..b).map(|i| (i, dist(points[i], points[a], points[b]))).fold((0, 0.0), |m, x| if x.1 > m.1 { x } else { m });
        if far.1 > eps {
            keep[far.0] = true;
            todo.push((a, far.0));
            todo.push((far.0, b));
        }
    }
    points.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

// A character as the keys step's grammar (AutoHotkey's Send) types it: ^ ! + # { } are its symbols
pub fn send_char(c: char) -> String {
    match c {
        '^' | '!' | '+' | '#' | '{' | '}' => format!("{{{c}}}"),
        _ => c.to_string(),
    }
}

// The grammar's name for a key that types no character, by its vk
pub fn send_key_name(vk: u16) -> Option<String> {
    let name = match vk {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x21 => "PgUp",
        0x22 => "PgDn",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2D => "Insert",
        0x2E => "Delete",
        0x5D => "AppsKey",
        0x70..=0x87 => return Some(format!("F{}", vk - 0x6F)),
        _ => return None,
    };
    Some(name.into())
}

// A key with modifiers held, as the grammar writes it: "^l", "^+t", "!{F4}"
pub fn send_combo(ctrl: bool, alt: bool, shift: bool, win: bool, key: &str) -> String {
    let mut out = String::new();
    for (on, sym) in [(ctrl, '^'), (alt, '!'), (shift, '+'), (win, '#')] {
        if on {
            out.push(sym);
        }
    }
    out + key
}

// A type action's text from its keys in order; a named key pressed again and again is written once with its count
// ("{Backspace 3}")
pub fn join_keys(keys: &[String]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < keys.len() {
        let k = &keys[i];
        let n = keys[i..].iter().take_while(|x| *x == k).count();
        let named = k.len() > 2 && k.starts_with('{') && k.ends_with('}') && !k.contains(' ');
        if named && n > 1 {
            out.push_str(&format!("{} {n}}}", &k[..k.len() - 1]));
            i += n;
        } else {
            out.push_str(k);
            i += 1;
        }
    }
    out
}

// The combining mark for a dead key's character: "´" then "e" types "é"
pub fn dead_mark(c: char) -> Option<char> {
    Some(match c {
        '`' => '\u{300}',
        '´' | '\'' => '\u{301}',
        '^' => '\u{302}',
        '~' => '\u{303}',
        '¯' => '\u{304}',
        '˘' => '\u{306}',
        '˙' => '\u{307}',
        '¨' | '"' => '\u{308}',
        '°' | '˚' => '\u{30A}',
        '˝' => '\u{30B}',
        'ˇ' => '\u{30C}',
        '¸' => '\u{327}',
        '˛' => '\u{328}',
        _ => return None,
    })
}

// UI Automation's control types in id order (UIA_ButtonControlTypeId is 50000): an element's `role`
const ROLES: [&str; 41] = [
    "Button",
    "Calendar",
    "CheckBox",
    "ComboBox",
    "Edit",
    "Hyperlink",
    "Image",
    "ListItem",
    "List",
    "Menu",
    "MenuBar",
    "MenuItem",
    "ProgressBar",
    "RadioButton",
    "ScrollBar",
    "Slider",
    "Spinner",
    "StatusBar",
    "Tab",
    "TabItem",
    "Text",
    "ToolBar",
    "ToolTip",
    "Tree",
    "TreeItem",
    "Custom",
    "Group",
    "Thumb",
    "DataGrid",
    "DataItem",
    "Document",
    "SplitButton",
    "Window",
    "Pane",
    "Header",
    "HeaderItem",
    "Table",
    "TitleBar",
    "Separator",
    "SemanticZoom",
    "AppBar",
];

pub fn role_name(id: i32) -> &'static str {
    id.checked_sub(50000).and_then(|i| ROLES.get(i as usize)).copied().unwrap_or("Custom")
}

pub fn role_id(name: &str) -> Option<i32> {
    ROLES.iter().position(|r| *r == name).map(|i| 50000 + i as i32)
}

// A click on the text or picture inside a link or button is the link's or the button's: what does something
pub fn passive_role(role: &str) -> bool {
    matches!(role, "Text" | "Image")
}

pub fn acting_role(role: &str) -> bool {
    matches!(
        role,
        "Button"
            | "CheckBox"
            | "ComboBox"
            | "Edit"
            | "Hyperlink"
            | "ListItem"
            | "MenuItem"
            | "RadioButton"
            | "SplitButton"
            | "TabItem"
            | "TreeItem"
            | "DataItem"
            | "HeaderItem"
    )
}

// A container's centre isn't where it was clicked (a page, a pane, a list, a game's window): those clicks keep only the
// position
pub fn findable_role(role: &str) -> bool {
    !matches!(
        role,
        "Window"
            | "Pane"
            | "Document"
            | "Group"
            | "Custom"
            | "List"
            | "Tree"
            | "Table"
            | "DataGrid"
            | "Tab"
            | "ToolBar"
            | "MenuBar"
            | "StatusBar"
            | "TitleBar"
            | "ScrollBar"
            | "Thumb"
            | "Header"
            | "Menu"
            | "AppBar"
            | "SemanticZoom"
    )
}

// What Try it and Settings call a role ("Hyperlink" → "link"; settings/steps.js ROLE_WORDS says the same)
pub fn role_word(role: &str) -> String {
    let word = match role {
        "Hyperlink" => "link",
        "ListItem" => "list item",
        "MenuItem" => "menu item",
        "TabItem" => "tab",
        "RadioButton" => "radio button",
        "Edit" => "text field",
        "ComboBox" => "dropdown",
        "TreeItem" => "tree item",
        "DataItem" => "item",
        "" => "item",
        _ => {
            let mut out = String::new();
            for (i, c) in role.chars().enumerate() {
                if c.is_uppercase() && i > 0 {
                    out.push(' ');
                }
                out.extend(c.to_lowercase());
            }
            return out;
        }
    };
    word.into()
}

// How alike an element's path [(role, index)] is to the recorded one: the steps that agree from the top plus those that
// agree from the bottom (of several elements with the same role and name, the nearest wins)
pub fn path_likeness(recorded: &[(String, u32)], found: &[(String, u32)]) -> usize {
    let top = recorded.iter().zip(found).take_while(|(a, b)| a == b).count();
    let bottom = recorded.iter().rev().zip(found.iter().rev()).take_while(|(a, b)| a == b).count();
    top + bottom.min(recorded.len().min(found.len()) - top)
}

// "First in its list": counts[j] is how many children of the path's ancestor j (top first) have the role of the path's
// next step there (2 = two or more). The list is the nearest of them to the element with two or more; none: its parent.
pub fn list_level(counts: &[usize]) -> usize {
    counts.iter().rposition(|n| *n >= 2).unwrap_or(counts.len().saturating_sub(1))
}

// Screen px ↔ a window's client area in px at 96 DPI (`origin`: the client area's top left on screen), so a recorded
// position survives another scale
pub fn to_client((x, y): (i32, i32), (ox, oy): (i32, i32), dpi: u32) -> (i32, i32) {
    let k = 96.0 / if dpi == 0 { 96.0 } else { dpi as f64 };
    (((x - ox) as f64 * k).round() as i32, ((y - oy) as f64 * k).round() as i32)
}

pub fn from_client((x, y): (i32, i32), (ox, oy): (i32, i32), dpi: u32) -> (i32, i32) {
    let k = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
    (ox + (x as f64 * k).round() as i32, oy + (y as f64 * k).round() as i32)
}

// The replay speed: 0.5, 1, 2 or 4 (anything else is 1)
pub fn action_speed(v: f64) -> f64 {
    if [0.5, 1.0, 2.0, 4.0].contains(&v) {
        v
    } else {
        1.0
    }
}

// A recorded pause (or a moment of a mouse path) as replayed: at the speed, never longer than the 10 s kept
pub fn replay_wait(ms: f64, speed: f64) -> Duration {
    Duration::from_millis((ms.clamp(0.0, GAP_MAX as f64) / action_speed(speed)).round() as u64)
}

// A key typed while recording at tick `t` is kept only when its focus is known to be no password field: the last focus
// move heard at or before t (`log`: (tick heard, a password field? None = couldn't tell), the recording's start first)
// says so, and no move heard within `settle` after t (a move is heard a moment after it happens) went to a password
// field or to one it couldn't tell. None: `settle` hasn't passed since t, ask again; else Some(keep).
pub fn focus_safe(log: &[(u32, Option<bool>)], t: u32, now: u32, settle: u32) -> Option<bool> {
    let at_or_after = |a: u32, b: u32| a.wrapping_sub(b) < u32::MAX / 2;
    let until = t.wrapping_add(settle);
    if !at_or_after(now, until) {
        return None;
    }
    let mut heard = log.to_vec();
    if let Some(&(first, _)) = log.first() {
        heard.sort_by_key(|(a, _)| a.wrapping_sub(first));
    }
    let mut state = None;
    for (a, password) in heard {
        if at_or_after(t, a) {
            state = password;
        } else if at_or_after(until, a) && password != Some(false) {
            return Some(false);
        }
    }
    Some(state == Some(false))
}

// Remote-session clients (IHWindowClass: the Remote Desktop control's input window, in mstsc and the apps hosting it)
// and VMware: like terminals, their password prompts (another PC's sign-in, sudo in it) show UI Automation no password
// field
const TYPING_BLIND: [&str; 3] = ["TscShellContainerClass", "IHWindowClass", "VMUIFrame"];

// A typed key is recorded only when UI Automation said its focus is no password field (`is_password`: Some(false) for
// the whole time it may have gone there, pure::focus_safe), its top-level window is no terminal (`terminal`:
// capture::window_terminal) and its windows (`classes`: the top-level one, the one in front, the focus) were read and
// none is one of those
pub fn typing_kept(classes: &[&str], terminal: bool, is_password: Option<bool>) -> bool {
    is_password == Some(false) && !terminal && !classes.is_empty() && !classes.iter().any(|c| TYPING_BLIND.contains(c))
}

// The thread whose keyboard focus a key's classes read (GetWindowThreadProcessId of its window). 0: the window is gone,
// and GetGUIThreadInfo(0) would read whatever thread is in front now
pub fn focus_thread(tid: u32) -> Option<u32> {
    (tid != 0).then_some(tid)
}

// A second press of the same button within Windows' double-click time and box (w, h) makes the click a double click
pub fn double_click(prev: (u8, i32, i32, u32), now: (u8, i32, i32, u32), time: u32, (w, h): (i32, i32)) -> bool {
    let d = now.3.wrapping_sub(prev.3);
    prev.0 == now.0 && d <= time && (now.1 - prev.1).abs() <= w / 2 && (now.2 - prev.2).abs() <= h / 2
}

// --- Stuck keys (hook.rs) ---

// The hook's swallowed keys (`list`: their down was kept from the app, so their up is too), after a key or button went
// down. A down that reaches the app takes the key off: a key-repeat let through once the swallowing mode ended, or an
// entry left by an up the hook never saw, would otherwise eat that down's up and Windows would hold the key down for
// good. A swallowed repeat of a press whose first down reached the app isn't put on (its up must reach the app too).
pub fn swallow_down(list: &mut Vec<u16>, vk: u16, swallowed: bool, repeat: bool) {
    if !swallowed {
        list.retain(|v| *v != vk);
    } else if !repeat && !list.contains(&vk) {
        list.push(vk);
    }
}

// … and after it came up: true when the up is swallowed (its down was)
pub fn swallow_up(list: &mut Vec<u16>, vk: u16) -> bool {
    let Some(i) = list.iter().position(|v| *v == vk) else { return false };
    list.swap_remove(i);
    true
}

// GetAsyncKeyState reads the physical mouse buttons and the hook the logical ones: with the buttons swapped, the one is
// the other's other (the same both ways)
pub fn os_button(vk: u16, swapped: bool) -> u16 {
    match vk {
        1 if swapped => 2,
        2 if swapped => 1,
        _ => vk,
    }
}

// Keys and mouse buttons Windows holds down (`os`, GetAsyncKeyState) that nobody holds: the ones to let go, as virtual
// keys (1 / 2: the physical buttons). `phys`: what the hook saw (the user's and other programs' input, never ours; a
// program sending a plain Shift / Ctrl / Alt holds both sides); `ours`: what Rondell holds on purpose (a keys step's
// `{Shift down}`); `sticky`: StickyKeys is on, so a modifier down may be one it latched. Plain Shift, Ctrl and Alt are
// their left and right keys.
pub fn stuck_keys(os: &[bool; 256], phys: &[bool; 256], ours: &[bool; 256], swapped: bool, sticky: bool) -> Vec<u16> {
    (1..255u16)
        .filter(|&vk| os[vk as usize] && !matches!(vk, 0x10..=0x12) && !ours[vk as usize] && !(sticky && sided_modifier(vk)) && !phys_held(phys, vk, swapped))
        .collect()
}

// A modifier StickyKeys may latch: Shift, Ctrl, Alt, Win (either side)
fn sided_modifier(vk: u16) -> bool {
    matches!(vk, 0xA0..=0xA5 | 0x5B | 0x5C)
}

// The hook has this key (as Windows names it) down: a plain Shift / Ctrl / Alt it saw holds both sides
fn phys_held(phys: &[bool; 256], vk: u16, swapped: bool) -> bool {
    let plain = match vk {
        0xA0 | 0xA1 => 0x10,
        0xA2 | 0xA3 => 0x11,
        0xA4 | 0xA5 => 0x12,
        _ => 0,
    };
    phys[os_button(vk, swapped) as usize] || (plain != 0 && phys[plain])
}

// Keys Windows has down (`os`, GetAsyncKeyState) that the hook never saw go down (`phys`) for `grace` ms: the keyboard
// hook is no longer called (Windows removed it, or a newer hook keeps keys from it) even while the mouse hook is. Mouse
// buttons, plain Shift / Ctrl / Alt (Windows' either-side state), what a keys step holds on purpose (`skip`) and, with
// `sticky` (StickyKeys on), modifiers it may have latched don't count; our own Send is tagged, so its keys are never in
// `phys`, but it holds a key for a moment only. `since`: when each key was first seen so (0 = it isn't; u64::MAX = told
// already, until it goes up or the hook sees it).
pub fn missed_downs(since: &mut [u64], phys: &[bool; 256], os: &[bool; 256], skip: &[bool; 256], sticky: bool, now: u64, grace: u64) -> Vec<u16> {
    let mut missed = Vec::new();
    for vk in 1..256usize {
        let key = vk as u16;
        if !os[vk] || matches!(key, 1 | 2 | 4 | 5 | 6 | 0x10..=0x12) || skip[vk] || (sticky && sided_modifier(key)) || phys_held(phys, key, false) {
            since[vk] = 0;
        } else if since[vk] == 0 {
            since[vk] = now.max(1);
        } else if since[vk] != u64::MAX && now - since[vk] >= grace {
            since[vk] = u64::MAX;
            missed.push(key);
        }
    }
    missed
}

// Keys the hook saw go down whose up it missed: Windows has let them go (`os`, buttons as os_button reads them) for
// `grace` ms while the hook still has them down (`phys`). A window above Rondell's integrity level in front (an elevated
// app, Win+Shift+S's overlay) or the secure desktop keeps input from the hook, never from Windows. `skip`: keys whose down
// the hook swallowed, which Windows never saw; `since`: when each key was first seen so (0 = it isn't). Our own Send lets
// a held modifier go for a moment only, well within the grace. A pen button or touch hold (`pointer_key`) Windows never
// has down: only its up ends it.
pub fn missed_ups(since: &mut [u64], phys: &[bool; 256], os: &[bool; 256], skip: &[u16], now: u64, grace: u64) -> Vec<u16> {
    let mut missed = Vec::new();
    for vk in 1..256usize {
        if !phys[vk] || os[vk] || skip.contains(&(vk as u16)) || pointer_key(vk as u16) {
            since[vk] = 0;
        } else if since[vk] == 0 {
            since[vk] = now.max(1);
        } else if now - since[vk] >= grace {
            since[vk] = 0;
            missed.push(vk as u16);
        }
    }
    missed
}

// Raw keyboard input names Shift, Ctrl and Alt without their side; the keyboard hook names it (right Shift by its scan
// code 0x36, right Ctrl and Alt by the E0 prefix)
pub fn raw_vk(vk: u16, make: u16, e0: bool) -> u16 {
    match vk {
        0x10 if make == 0x36 => 0xA1,
        0x10 => 0xA0,
        0x11 if e0 => 0xA3,
        0x11 => 0xA2,
        0x12 if e0 => 0xA5,
        0x12 => 0xA4,
        _ => vk,
    }
}

// The last key event of one key that the keyboard hook or raw keyboard input applied (hook.rs `key_event`)
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyEdge {
    time: u32, // GetTickCount ms
    up: bool,
    raw: bool,
    open: bool, // applied and not yet met by the other source's copy
}

// One key event both the hook and raw input deliver counts once: an event the other source applied in the same
// direction within `window` ms is that event's copy (false; each applied event pairs with one copy). Otherwise true when
// it `applies` (raw input only while it's in charge), and it's kept as the key's last edge.
pub fn key_edge(last: &mut KeyEdge, up: bool, raw: bool, time: u32, window: u32, applies: bool) -> bool {
    if last.open && last.raw != raw && last.up == up && (time.wrapping_sub(last.time) as i32).unsigned_abs() <= window {
        last.open = false;
        return false;
    }
    if applies {
        *last = KeyEdge { time, up, raw, open: true };
    }
    applies
}

// Raw input applies a key event only while it's in charge (our window has the keyboard) and the hook hasn't been called
// since the event (`hook_last`, GetTickCount): a hook still being called stays in charge, as its calls run before the
// thread's queued WM_INPUT (a stalled tap: hook down, hook up, raw down, raw up)
pub fn raw_applies(in_charge: bool, hook_last: u32, time: u32) -> bool {
    in_charge && time.wrapping_sub(hook_last) as i32 > 0
}

// A key event in one of our windows belongs to the hotkey being held (`held`: its trigger key, 0 = none; hook.rs
// chord_vk / chord_text), so the window drops it: raw input can't swallow it there. A digit counts for its numpad key too (the bar
// only knows the typed text, "0" for Alt+Numpad0).
pub fn chord_key(held: u16, vk: u16) -> bool {
    const VK_0: u16 = 0x30;
    const VK_NUMPAD0: u16 = 0x60;
    held != 0 && (vk == held || (VK_NUMPAD0..=VK_NUMPAD0 + 9).contains(&held) && vk == held - VK_NUMPAD0 + VK_0)
}

// --- The hotkey recorder's key catch (core/keycatch.rs; docs/hotkeys-and-gestures.md) ---

// Held modifiers as bits, in the page's order
pub const CATCH_CTRL: u8 = 1;
pub const CATCH_ALT: u8 = 2;
pub const CATCH_SHIFT: u8 = 4;
pub const CATCH_WIN: u8 = 8;

// A modifier key's bit (left, right or side-less); 0: not a modifier
pub fn catch_mod(vk: u16) -> u8 {
    match vk {
        0x11 | 0xA2 | 0xA3 => CATCH_CTRL,
        0x12 | 0xA4 | 0xA5 => CATCH_ALT,
        0x10 | 0xA0 | 0xA1 => CATCH_SHIFT,
        0x5B | 0x5C => CATCH_WIN,
        _ => 0,
    }
}

pub fn catch_mod_names(mods: u8) -> Vec<&'static str> {
    [(CATCH_CTRL, "Ctrl"), (CATCH_ALT, "Alt"), (CATCH_SHIFT, "Shift"), (CATCH_WIN, "Win")].into_iter().filter(|(b, _)| mods & b != 0).map(|(_, n)| n).collect()
}

// The symbol keys, named by scan code (keys.rs vk_sc reads "sc029"): a symbol is another key on another layout, and a
// one-character name means the key that types it on the current one (keys::char_vk). (scan code, name, its US symbol:
// the label where the layout types nothing there (keys::sc_label), whether a recording from before named it so: store.rs
// migrate_keys; not the keys it refused). controls.js SYMBOL_KEYS.
pub const SYMBOL_KEYS: [(u16, &str, char, bool); 12] = [
    (0x0C, "sc00C", '-', true),
    (0x0D, "sc00D", '=', true),
    (0x1A, "sc01A", '[', true),
    (0x1B, "sc01B", ']', true),
    (0x27, "sc027", ';', true),
    (0x28, "sc028", '\'', true),
    (0x29, "sc029", '`', false),
    (0x2B, "sc02B", '\\', true),
    (0x33, "sc033", ',', true),
    (0x34, "sc034", '.', true),
    (0x35, "sc035", '/', true),
    (0x56, "sc056", '\\', false),
];

fn old_symbol(c: char) -> Option<&'static str> {
    SYMBOL_KEYS.iter().find(|k| k.3 && k.2 == c).map(|k| k.1)
}

// A hotkey from before the recorder named symbol keys by scan code, its key renamed ("!;" → "!sc027"); None: nothing to
// rename. settings/state.js scHotkey, tests/fixtures/symbol-keys.json.
pub fn sc_hotkey(hk: &str) -> Option<String> {
    let (pre, key) = hk.split_at(hk.char_indices().last()?.0);
    let name = old_symbol(key.chars().next()?)?;
    pre.chars().all(|c| "$~*<>^!+#".contains(c)).then(|| format!("{pre}{name}"))
}

// A Press keys string from then, each bare symbol key renamed ("^;-" → "^{sc027}{sc00C}"); a {Name} stays (read as
// controls.js parseCombos does), and after {Text} or {Raw} everything is typed text (keys.rs parse_send). None: nothing
// to rename. settings/state.js scSend.
pub fn sc_send(keys: &str) -> Option<String> {
    let chars: Vec<char> = keys.chars().collect();
    let (mut out, mut i, mut changed) = (String::new(), 0, false);
    while i < chars.len() {
        if chars[i] == '{' {
            if let Some(n) = chars[i + 1..].iter().position(|c| *c == '}').filter(|&n| n > 0) {
                let name: String = chars[i..i + n + 2].iter().collect();
                out.push_str(&name);
                i += n + 2;
                if matches!(name.to_ascii_lowercase().as_str(), "{text}" | "{raw}") {
                    out.extend(&chars[i..]);
                    break;
                }
                continue;
            }
        }
        match old_symbol(chars[i]) {
            Some(name) => {
                out.push_str(&format!("{{{name}}}"));
                changed = true;
            }
            None => out.push(chars[i]),
        }
        i += 1;
    }
    changed.then_some(out)
}

// A key as the page's recorder names it (controls.js codeToKey), from where it is on the keyboard like the DOM's `code`:
// its set-1 scan code and extended flag; Pause, PrintScreen (Alt+PrintScreen's scan code is SysRq's) and the F keys by
// their virtual key; the symbol keys as SYMBOL_KEYS. None: a key the recorder can't use.
pub fn catch_key_name(vk: u16, scan: u16, ext: bool) -> Option<&'static str> {
    const F: [&str; 24] = [
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23",
        "F24",
    ];
    let row = |keys: &'static str, first: u16| scan.checked_sub(first).map(usize::from).filter(|&i| i < keys.len()).map(|i| &keys[i..i + 1]);
    match vk {
        0x13 => return Some("Pause"),
        0x2C => return Some("PrintScreen"),
        0x70..=0x87 => return Some(F[(vk - 0x70) as usize]),
        _ => {}
    }
    if ext {
        return Some(match scan {
            0x1C => "NumpadEnter",
            0x35 => "NumpadDiv",
            0x37 => "PrintScreen",
            0x47 => "Home",
            0x48 => "Up",
            0x49 => "PgUp",
            0x4B => "Left",
            0x4D => "Right",
            0x4F => "End",
            0x50 => "Down",
            0x51 => "PgDn",
            0x52 => "Insert",
            0x53 => "Delete",
            _ => return None,
        });
    }
    if let Some(k) = row("1234567890", 0x02).or_else(|| row("qwertyuiop", 0x10)).or_else(|| row("asdfghjkl", 0x1E)).or_else(|| row("zxcvbnm", 0x2C)) {
        return Some(k);
    }
    if let Some(k) = SYMBOL_KEYS.iter().find(|k| k.0 == scan) {
        return Some(k.1);
    }
    Some(match scan {
        0x01 => "Esc",
        0x0E => "Backspace",
        0x0F => "Tab",
        0x1C => "Enter",
        0x37 => "NumpadMult",
        0x39 => "Space",
        0x46 => "ScrollLock",
        0x47 => "Numpad7",
        0x48 => "Numpad8",
        0x49 => "Numpad9",
        0x4A => "NumpadSub",
        0x4B => "Numpad4",
        0x4C => "Numpad5",
        0x4D => "Numpad6",
        0x4E => "NumpadAdd",
        0x4F => "Numpad1",
        0x50 => "Numpad2",
        0x51 => "Numpad3",
        0x52 => "Numpad0",
        0x53 => "NumpadDot",
        _ => return None,
    })
}

// What the key catch tells Rondell: the held modifiers changed, a key went down with them, or one it can't name
#[derive(Debug, PartialEq)]
pub enum Say {
    Mods(u8),
    Key(u8, &'static str),
    Bad(u8),
}

#[derive(Debug, PartialEq)]
pub struct CatchOut {
    pub swallow: bool,
    pub say: Option<Say>,
}

// The key catch's state: the keys whose down it swallowed (only their ups are swallowed, N19) and the modifiers it
// last told
#[derive(Default)]
pub struct KeyCatch {
    held: Vec<u16>,
    said: u8,
}

impl KeyCatch {
    // One key event. `os_down`: Windows already has the key down (a press that reached the app before the catch began:
    // its repeats and its up pass); `outside`: the modifiers Windows has down, which the catch didn't swallow. Esc alone
    // passes (the page cancels on it); with a modifier it's a key like any other.
    pub fn feed(&mut self, vk: u16, scan: u16, ext: bool, down: bool, os_down: bool, outside: u8) -> CatchOut {
        let m = catch_mod(vk);
        let known = self.held.contains(&vk);
        let swallow = if !down {
            self.held.retain(|&v| v != vk);
            known
        } else if known {
            return CatchOut { swallow: true, say: None }; // a repeat
        } else if os_down || (vk == 0x1B && self.mods(outside) == 0) {
            false
        } else {
            self.held.push(vk);
            true
        };
        // An outside modifier going up still shows down to Windows until this event is through
        let mods = self.mods(if down || known { outside } else { outside & !m });
        let say = if m != 0 {
            Some(Say::Mods(mods)).filter(|_| mods != self.said)
        } else if !down || !swallow {
            None
        } else {
            Some(catch_key_name(vk, scan, ext).map_or(Say::Bad(mods), |k| Say::Key(mods, k)))
        };
        if say.is_some() {
            self.said = mods;
        }
        CatchOut { swallow, say }
    }

    fn mods(&self, outside: u8) -> u8 {
        self.held.iter().fold(outside, |m, &vk| m | catch_mod(vk))
    }
}

// --- A ring hotkey's hold (hook.rs) ---

pub const HOLD_GIVE_UP: u64 = 60_000; // ms: a hold this long is given up
pub const OS_ONLY_GRACE: u64 = 250; // ms Windows alone may hold the trigger (the hook having missed a down) before it's up
pub const NO_FOREGROUND_GRACE: u64 = 300; // ms with no foreground window (a switch between windows has none briefly)

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    Held,
    Up,   // released: the hovered pill is chosen
    Lost, // given up: the ring closes without a choice
}

// What the hook thread knows about a hold at each poll
#[derive(Clone, Copy, Debug, Default)]
pub struct HoldSeen {
    pub user: bool,         // the hook has its key, or all its modifiers, down
    pub os_ms: Option<u64>, // Windows alone holds them (a key or modifier left down that nobody holds), for so long
    pub missed: bool,       // the hook missed an up of one of its keys: it was blind, so its key state is stale
    pub away: bool,         // another program's window took the foreground
    pub no_window_ms: u64,  // no window has the foreground (UAC, Ctrl+Alt+Del, the lock screen) for so long
    pub ms: u64,            // since the press
}

pub fn hold_state(s: &HoldSeen) -> Hold {
    if s.missed {
        return Hold::Lost;
    }
    if !s.user && s.os_ms.is_none_or(|ms| ms >= OS_ONLY_GRACE) {
        return Hold::Up;
    }
    if s.away || s.no_window_ms >= NO_FOREGROUND_GRACE || s.ms > HOLD_GIVE_UP {
        return Hold::Lost;
    }
    Hold::Held
}

// --- Pen and touch (hook.rs mouse_proc; core/pointer_probe.rs) ---

// A pen's buttons come from raw input (hook.rs on_pen_input), a touch press-and-hold as a right button the mouse hook
// sees marked as a finger's; the hook names them by these unassigned vks, which no keyboard sends and GetAsyncKeyState
// never has down
pub const PEN_BUTTON: u16 = 0x0E; // Barrel Switch: "Pen button 1"
pub const TOUCH_HOLD: u16 = 0x0F;
pub const PEN_BUTTON2: u16 = 0x0A; // Secondary Barrel Switch, or Eraser without Invert: "Pen button 2"
pub const PEN_ERASER: u16 = 0x0B; // the flipped pen's eraser pressed down

pub fn pointer_key(vk: u16) -> bool {
    matches!(vk, PEN_BUTTON | TOUCH_HOLD | PEN_BUTTON2 | PEN_ERASER)
}

// The HID digitizer usages (page 0x0D) a pen report's buttons are read from, the same for every brand
pub const HID_DIGITIZER: u16 = 0x0D;
const USAGE_INVERT: u16 = 0x3C;
const USAGE_TIP: u16 = 0x42;
const USAGE_BARREL: u16 = 0x44;
const USAGE_ERASER: u16 = 0x45;
const USAGE_BARREL2: u16 = 0x5A;

// One pen report's buttons, from the usages HidP_GetUsages found on (page 0x0D): Barrel Switch is pen button 1;
// Secondary Barrel Switch, or Eraser without Invert (pens whose upper button reports so), pen button 2; Eraser with
// Invert the flipped pen's eraser
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct PenState {
    pub keys: [bool; 3], // PEN_KEYS' order
    pub tip: bool,
}

pub const PEN_KEYS: [u16; 3] = [PEN_BUTTON, PEN_BUTTON2, PEN_ERASER];

// A pen key's hotkey name (keys.rs Trigger), as the recorder is told it
pub fn pen_name(vk: u16) -> Option<&'static str> {
    PEN_KEYS.iter().position(|&k| k == vk).map(|k| ["PenButton", "PenButton2", "PenEraser"][k])
}

// A mouse's side button's (keys.rs NAMES)
pub fn side_name(button: u16) -> Option<&'static str> {
    match button {
        5 => Some("XButton1"),
        6 => Some("XButton2"),
        _ => None,
    }
}

pub fn pen_state(usages: &[u16]) -> PenState {
    let has = |u| usages.contains(&u);
    let (eraser, invert) = (has(USAGE_ERASER), has(USAGE_INVERT));
    PenState { keys: [has(USAGE_BARREL), has(USAGE_BARREL2) || (eraser && !invert), eraser && invert], tip: has(USAGE_TIP) }
}

// Several pens or tablets each keep their own buttons (`pens`: by raw input's device handle). A device's new report
// gives each pen key's edges: down when no other device has it down already, up when no other one still has it.
// (vk, down, the tip went down: a click after this one is the tip's)
pub fn pen_edges(pens: &mut Vec<(isize, PenState)>, device: isize, now: PenState) -> (Vec<(u16, bool)>, bool) {
    let i = pens.iter().position(|(d, _)| *d == device).unwrap_or_else(|| {
        pens.push((device, PenState::default()));
        pens.len() - 1
    });
    let was = std::mem::replace(&mut pens[i].1, now);
    let others = |k: usize| pens.iter().any(|(d, s)| *d != device && s.keys[k]);
    let edges = (0..PEN_KEYS.len()).filter(|&k| was.keys[k] != now.keys[k] && !others(k)).map(|k| (PEN_KEYS[k], now.keys[k])).collect();
    (edges, now.tip && !was.tip)
}

// Windows makes clicks from a pen's buttons: the barrel with the tip down is a right click; pen button 2 (an Eraser
// without Invert) and the eraser are a contact, a left click at the release or up to ~300 ms after it. While a pen key
// is Rondell's (its press swallowed, or the recorder's) every pen-marked click is swallowed; after its release the next
// one within PEN_LATE is too, unless a tip went down first (that click is a real tap's).
pub const PEN_LATE: u64 = 600;

#[derive(Default, Debug)]
pub struct PenClicks {
    held: u8,        // PEN_KEYS bits held and Rondell's
    late_until: u64, // 0: no late click expected
}

impl PenClicks {
    pub fn key(&mut self, vk: u16, down: bool, ours: bool, now: u64) {
        let Some(bit) = PEN_KEYS.iter().position(|&k| k == vk).map(|k| 1u8 << k) else { return };
        if down {
            if ours {
                self.held |= bit;
            }
        } else if self.held & bit != 0 {
            self.held &= !bit;
            if self.held == 0 {
                self.late_until = now + PEN_LATE;
            }
        }
    }

    pub fn tip_down(&mut self) {
        if self.held == 0 {
            self.late_until = 0;
        }
    }

    // A pen-marked button down: swallow it (its up goes with it, N19)
    pub fn click(&mut self, now: u64) -> bool {
        if self.held != 0 {
            return true;
        }
        let late = self.late_until != 0 && now <= self.late_until;
        self.late_until = 0;
        late
    }
}

// The key a finger's right button down or up is (`vk`: its pointer key): that key at a down a hotkey has
// (`bound`) and at an up while the hook has it down (`held`: its down was), else the right button (2)
pub fn pointer_button(vk: u16, up: bool, bound: bool, held: bool) -> u16 {
    if (up && held) || (!up && bound) {
        vk
    } else {
        2
    }
}

// A touch hold's down or up that passed reached Windows as the right button, so the hook's right button follows it
// (release_stuck, the gesture feed); a swallowed one Windows never saw. Some: the right button's state from now on
pub fn pointer_right(up: bool, swallowed: bool) -> Option<bool> {
    (!swallowed).then_some(!up)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Mouse,
    Pen,
    Touch,
}

// Who made a mouse event, from its dwExtraInfo: Windows marks mouse input promoted from a pen or a finger with
// MI_WP_SIGNATURE (0xFF5157xx); bit 0x80 is a finger, else a pen. Only the low 32 bits carry it
pub fn pointer_source(extra: usize) -> Pointer {
    match extra as u32 {
        e if e & 0xFFFF_FF00 != 0xFF51_5700 => Pointer::Mouse,
        e if e & 0x80 != 0 => Pointer::Touch,
        _ => Pointer::Pen,
    }
}

// --- Full screen in front (hook.rs, gesture.rs: fullScreenAside) ---

// The foreground window is full screen: never ours or the desktop; it covers its monitor's whole rectangle (left, top,
// right, bottom) and has no caption or the shell says so (`quns`: a D3D game, presentation mode, busy). A maximized
// captioned window with an auto-hidden taskbar covers it too, and isn't; `quns` alone isn't either: it is read only
// when the foreground changes, so it stays set after a window leaves full screen in place (Esc in a browser)
pub fn full_screen(own: bool, shell: bool, quns: bool, caption: bool, win: (i32, i32, i32, i32), mon: (i32, i32, i32, i32)) -> bool {
    !own && !shell && (quns || !caption) && win.0 <= mon.0 && win.1 <= mon.1 && win.2 >= mon.2 && win.3 >= mon.3
}

// --- Mouse gestures (core/gesture.rs, docs/hotkeys-and-gestures.md) ---

pub const GESTURE_POINTS: usize = 64; // a drawing and a stretch of moves are compared as this many points
pub const GESTURE_MIN_PX: f32 = 60.0; // a stretch smaller than this on its larger side is no gesture (at 96 DPI)
const GESTURE_SHIFT: usize = 1; // a closed drawing may start at any point (every 4th let a sloppy circle need 19 %)
                                // Time margin and size margin, in %: least, most, an older gesture's (settings/rings.js GESTURE_TIME, GESTURE_SIZE). 60 %
                                // time is about the fixed 0.6–1.6 × ms stretches checked before there was a margin; 50 % size takes how much a hand's
                                // repeats of one drawing vary (about a third either way) and still tells a flick from a sweep
pub const GESTURE_TIME: (f32, f32, f32) = (10.0, 100.0, 60.0);
pub const GESTURE_SIZE: (f32, f32, f32) = (10.0, 100.0, 50.0);
const GESTURE_SPAN_STEP: f32 = 1.27; // the stretches checked are at most this much longer than the one before

// How long a stroke may take: ms / (1 + t) to ms × (1 + t), t the time margin in % (60: 0.63–1.6 × ms)
pub fn gesture_time_window(ms: f32, time_margin: f32) -> (f32, f32) {
    let k = 1.0 + time_margin / 100.0;
    (ms / k, ms * k)
}

// The stretches of moves checked, in parts of the gesture's ms: from the window's shortest to its longest, evenly on a
// log scale
pub fn gesture_spans(time_margin: f32) -> Vec<f32> {
    let k = 1.0 + time_margin / 100.0;
    let n = ((2.0 * k.ln() / GESTURE_SPAN_STEP.ln()).ceil() as usize).max(2);
    (0..=n).map(|i| k.powf(2.0 * i as f32 / n as f32 - 1.0)).collect()
}

// A size is a stroke's larger side over the height of the monitor it starts on, so the same drawing is as big on any
// screen, resolution or DPI. Whether a stroke's is the recorded one's within the size margin (m %): saved / (1 + m) to
// saved × (1 + m)
pub fn gesture_size_ok(saved: f32, got: f32, size_margin: f32) -> bool {
    let k = 1.0 + size_margin / 100.0;
    saved > 0.0 && got >= saved / k && got <= saved * k
}

fn gesture_dist2((ax, ay): (f32, f32), (bx, by): (f32, f32)) -> f32 {
    (ax - bx) * (ax - bx) + (ay - by) * (ay - by)
}

// The polyline as `n` points evenly spaced along its length, its ends kept; None without two points or a length
pub fn gesture_resample(points: &[(f32, f32)], n: usize) -> Option<Vec<(f32, f32)>> {
    let seg = |i: usize| gesture_dist2(points[i - 1], points[i]).sqrt();
    let len: f32 = (1..points.len()).map(seg).sum();
    if points.len() < 2 || n < 2 || len.is_nan() || len <= 0.0 {
        return None;
    }
    let step = len / (n - 1) as f32;
    let mut out = Vec::with_capacity(n);
    out.push(points[0]);
    let (mut i, mut walked) = (1, 0.0); // the segment ending at points[i], and the length before it
    for k in 1..n - 1 {
        let at = step * k as f32;
        while i < points.len() - 1 && walked + seg(i) < at {
            walked += seg(i);
            i += 1;
        }
        let ((ax, ay), (bx, by), d) = (points[i - 1], points[i], seg(i));
        let t = if d > 0.0 { ((at - walked) / d).clamp(0.0, 1.0) } else { 0.0 };
        out.push((ax + (bx - ax) * t, ay + (by - ay) * t));
    }
    out.push(points[points.len() - 1]);
    Some(out)
}

// The larger side of the points' bounding box
pub fn gesture_size(points: &[(f32, f32)]) -> f32 {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in points {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    if points.is_empty() {
        0.0
    } else {
        (x1 - x0).max(y1 - y0)
    }
}

// A drawing or a stretch of moves as they're compared: resampled, centred on its bounding box and scaled so its larger
// side is 1 (the other keeps its proportion)
pub fn gesture_shape(points: &[(f32, f32)]) -> Option<Vec<(f32, f32)>> {
    let p = gesture_resample(points, GESTURE_POINTS)?;
    let size = gesture_size(&p);
    let (x0, y0, x1, y1) = p.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(a, b, c, d), &(x, y)| (a.min(x), b.min(y), c.max(x), d.max(y)));
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    Some(p.into_iter().map(|(x, y)| ((x - cx) / size, (y - cy) / size)).collect())
}

// Its ends closer than a quarter of its size: it may be drawn starting anywhere along it
pub fn gesture_closed(shape: &[(f32, f32)]) -> bool {
    match (shape.first(), shape.last()) {
        (Some(&a), Some(&b)) => gesture_dist2(a, b).sqrt() < 0.25 * gesture_size(shape),
        _ => false,
    }
}

// Whether `stroke` can be laid along `drawing` in order, start to end, never further than `margin` from it: some
// monotone alignment of the two point lists (each point of either paired with one or more of the other's, in order)
// whose largest distance is at most `margin` (a bottleneck DTW, answered yes / no, row by row, giving up at a row with
// no reachable pair). A closed drawing is also tried starting at each of its points.
pub fn gesture_match(drawing: &[(f32, f32)], stroke: &[(f32, f32)], margin: f32, closed: bool) -> bool {
    let n = drawing.len();
    if n == 0 || stroke.is_empty() {
        return false;
    }
    let m2 = margin * margin;
    let near = |a, b| gesture_dist2(a, b) <= m2;
    let (mut prev, mut cur) = (vec![false; n], vec![false; n]);
    let shifts = if closed { n } else { 1 };
    (0..shifts).step_by(GESTURE_SHIFT).any(|s| {
        let d = |j: usize| drawing[(j + s) % n];
        // Both ends must pair first: most tries end here
        if !near(stroke[0], d(0)) || !near(stroke[stroke.len() - 1], d(n - 1)) {
            return false;
        }
        for (i, &p) in stroke.iter().enumerate() {
            let mut any = false;
            for j in 0..n {
                let from = (i == 0 && j == 0) || (i > 0 && prev[j]) || (j > 0 && cur[j - 1]) || (i > 0 && j > 0 && prev[j - 1]);
                cur[j] = from && near(p, d(j));
                any |= cur[j];
            }
            if !any {
                return false;
            }
            std::mem::swap(&mut prev, &mut cur);
        }
        prev[n - 1]
    })
}

// --- The screen picker (picker.rs, docs/native-ui.md): a dragged region, the loupe's pixel, its color ---
// Every place is in screen px: the process is per-monitor DPI aware, so a drag across monitors of different DPI is one
// rectangle, and sizes drawn on a monitor are its logical px × its scale.

pub const PICK_MIN: i32 = 4; // a drag smaller than this either way is a click, not a region
pub const LOUPE_CELLS: i32 = 15; // the screen pixels across the loupe (odd: the picked one in the middle)
pub const LOUPE_CELL: f32 = 8.0; // logical px each is drawn at
const LOUPE_GAP: f32 = 20.0; // logical px from the pointer to the loupe
const LABEL_GAP: f32 = 6.0; // logical px between the loupe or a region and its label

// What a drag from `a` to `b` covers (either way round, the pixels under both ends in it): left, top, right, bottom,
// cut to `bounds` (the frozen screen). None: nothing of it is on the screen.
pub fn drag_rect(a: (i32, i32), b: (i32, i32), bounds: [i32; 4]) -> Option<[i32; 4]> {
    clip_rect([a.0.min(b.0), a.1.min(b.1), a.0.max(b.0) + 1, a.1.max(b.1) + 1], bounds)
}

// A drag big enough to be a region (a smaller one was a click)
pub fn is_region(r: [i32; 4]) -> bool {
    r[2] - r[0] >= PICK_MIN && r[3] - r[1] >= PICK_MIN
}

// The loupe for the pointer at `at` on the monitor `mon` (its whole rect) at `scale` (DPI / 96): its square and the label
// under it (as wide, `label_h` high). Below right of the pointer, on its other side where that would leave the monitor.
pub fn loupe_place(at: (i32, i32), mon: [i32; 4], scale: f32, label_h: i32) -> ([i32; 4], [i32; 4]) {
    let px = |v: f32| (v * scale).round() as i32;
    let (side, gap, lgap) = (px(LOUPE_CELLS as f32 * LOUPE_CELL), px(LOUPE_GAP), px(LABEL_GAP));
    let tall = side + lgap + label_h;
    let x = if at.0 + gap + side <= mon[2] { at.0 + gap } else { at.0 - gap - side };
    let y = if at.1 + gap + tall <= mon[3] { at.1 + gap } else { at.1 - gap - tall };
    let (x, y) = (x.clamp(mon[0], (mon[2] - side).max(mon[0])), y.clamp(mon[1], (mon[3] - tall).max(mon[1])));
    ([x, y, x + side, y + side], [x, y + side + lgap, x + side, y + tall])
}

// A region's size label (`w` x `h`) at `scale`: under its left end, else above it, else inside its top left; on the
// monitor `mon`
pub fn region_label(r: [i32; 4], mon: [i32; 4], scale: f32, w: i32, h: i32) -> [i32; 4] {
    let gap = (LABEL_GAP * scale).round() as i32;
    let y = if r[3] + gap + h <= mon[3] {
        r[3] + gap
    } else if r[1] - gap - h >= mon[1] {
        r[1] - gap - h
    } else {
        r[1] + gap
    };
    let x = r[0].clamp(mon[0], (mon[2] - w).max(mon[0]));
    [x, y, x + w, y + h]
}

// A screen pixel's place in a frame's top-down 4-byte pixels (`rect`: what the frame shows); None: outside it
pub fn frame_pixel(rect: [i32; 4], x: i32, y: i32) -> Option<usize> {
    let w = rect[2] - rect[0];
    (x >= rect[0] && x < rect[2] && y >= rect[1] && y < rect[3]).then(|| ((y - rect[1]) * w + (x - rect[0])) as usize * 4)
}

// A picked color as Pick a color gives it: "#1A2B3C", "rgb(26, 43, 60)", "hsl(210, 40%, 17%)"
pub fn color_texts((r, g, b): (u8, u8, u8)) -> (String, String, String) {
    let (h, s, l) = rgb_hsl(r, g, b);
    (format!("#{r:02X}{g:02X}{b:02X}"), format!("rgb({r}, {g}, {b})"), format!("hsl({h}, {s}%, {l}%)"))
}

// Hue in degrees, saturation and lightness in %, each rounded
fn rgb_hsl(r: u8, g: u8, b: u8) -> (u32, u32, u32) {
    let [r, g, b] = [r, g, b].map(|c| c as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (l, d) = ((max + min) / 2.0, max - min);
    if d == 0.0 {
        return (0, 0, (l * 100.0).round() as u32);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } * 60.0;
    ((h.round() as u32) % 360, (s * 100.0).round() as u32, (l * 100.0).round() as u32)
}

#[cfg(test)]
mod picker_tests {
    use super::*;

    // Two monitors side by side: a 1920 x 1080 one at 100 % and, right of it, a 3840 x 2160 one at 200 % (the same size
    // on the desk)
    const A: [i32; 4] = [0, 0, 1920, 1080];
    const B: [i32; 4] = [1920, 0, 5760, 2160];
    const ALL: [i32; 4] = [0, 0, 5760, 2160];

    #[test]
    fn a_drag_is_one_rectangle_across_monitors() {
        // Either way round, both end pixels in it
        assert_eq!(drag_rect((100, 200), (40, 50), ALL), Some([40, 50, 101, 201]));
        // From one monitor into the other: one rectangle in screen px, whatever their DPI
        assert_eq!(drag_rect((1800, 100), (2500, 900), ALL), Some([1800, 100, 2501, 901]));
        // Past the screens' edge: cut to them; wholly off them: none
        assert_eq!(drag_rect((5700, 2100), (6000, 2400), ALL), Some([5700, 2100, 5760, 2160]));
        assert_eq!(drag_rect((-50, -50), (-10, -10), ALL), None);
        assert!(is_region([0, 0, 4, 4]) && !is_region([0, 0, 3, 40]) && !is_region([0, 0, 40, 3]));
    }

    #[test]
    fn the_loupe_scales_with_its_monitor_and_stays_on_it() {
        // At 100 %: 15 pixels at 8 px = 120, 20 px from the pointer, the label 6 px under it
        let (loupe, label) = loupe_place((500, 400), A, 1.0, 24);
        assert_eq!((loupe, label), ([520, 420, 640, 540], [520, 546, 640, 570]));
        // At 200 % on the other monitor: twice as big and as far
        let (loupe, label) = loupe_place((3000, 800), B, 2.0, 48);
        assert_eq!((loupe, label), ([3040, 840, 3280, 1080], [3040, 1092, 3280, 1140]));
        // At the first monitor's right edge (the second starts there): on the pointer's left, not across the edge
        assert_eq!(loupe_place((1900, 400), A, 1.0, 24).0, [1760, 420, 1880, 540]);
        // At the bottom: above the pointer, its label too
        let (loupe, label) = loupe_place((500, 1070), A, 1.0, 24);
        assert_eq!((loupe, label), ([520, 900, 640, 1020], [520, 1026, 640, 1050]));
        // The second monitor's left edge: right of the pointer, on it
        assert_eq!(loupe_place((1925, 100), B, 2.0, 48).0, [1965, 140, 2205, 380]);
    }

    #[test]
    fn a_region_label_sits_under_it_else_above_else_inside() {
        assert_eq!(region_label([100, 100, 400, 300], A, 1.0, 90, 24), [100, 306, 190, 330]);
        assert_eq!(region_label([100, 900, 400, 1070], A, 1.0, 90, 24), [100, 870, 190, 894]);
        assert_eq!(region_label([100, 10, 400, 1075], A, 1.0, 90, 24), [100, 16, 190, 40]);
        // At 200 % its gap doubles; at the monitor's right edge it stays on it
        assert_eq!(region_label([5700, 100, 5760, 300], B, 2.0, 180, 48), [5580, 312, 5760, 360]);
    }

    #[test]
    fn a_pixel_of_the_frame() {
        let frame = [-1920, 0, 1920, 1080]; // a monitor left of the primary one
        assert_eq!(frame_pixel(frame, -1920, 0), Some(0));
        assert_eq!(frame_pixel(frame, 0, 1), Some((3840 + 1920) * 4));
        assert_eq!((frame_pixel(frame, 1920, 0), frame_pixel(frame, 0, 1080), frame_pixel(frame, -1921, 5)), (None, None, None));
    }

    #[test]
    fn colors_as_text() {
        let t = |c| color_texts(c);
        assert_eq!(t((26, 43, 60)), ("#1A2B3C".into(), "rgb(26, 43, 60)".into(), "hsl(210, 40%, 17%)".into()));
        assert_eq!(t((255, 255, 255)).2, "hsl(0, 0%, 100%)");
        assert_eq!(t((0, 0, 0)), ("#000000".into(), "rgb(0, 0, 0)".into(), "hsl(0, 0%, 0%)".into()));
        assert_eq!(t((255, 0, 0)).2, "hsl(0, 100%, 50%)");
        assert_eq!(t((0, 255, 0)).2, "hsl(120, 100%, 50%)");
        assert_eq!(t((0, 0, 255)).2, "hsl(240, 100%, 50%)");
        assert_eq!(t((140, 124, 91)), ("#8C7C5B".into(), "rgb(140, 124, 91)".into(), "hsl(40, 21%, 45%)".into()));
        assert_eq!(t((255, 0, 128)).2, "hsl(330, 100%, 50%)");
    }
}

// --- Find on screen (core/screen.rs, docs/jev-and-find-on-screen.md) ---

// Jev's image limits (docs.typesafe.ai/images): each side 280-1568 px; an image outside them is refused, never resized
pub const SHOT_MIN: u32 = 280;
pub const SHOT_MAX: u32 = 1568;

// The size a w x h screenshot is scaled to for Jev: its longest side at most SHOT_MAX, its shortest at least SHOT_MIN,
// the aspect kept (never padded). None: no such size (a screen over 5.6 times as wide as it is tall)
pub fn shot_size(w: u32, h: u32) -> Option<(u32, u32)> {
    if w == 0 || h == 0 {
        return None;
    }
    let (long, short) = (w.max(h) as f64, w.min(h) as f64);
    let s = (SHOT_MAX as f64 / long).min(1.0).max(SHOT_MIN as f64 / short);
    let (tw, th) = ((w as f64 * s).round() as u32, (h as f64 * s).round() as u32);
    (tw.max(th) <= SHOT_MAX && tw.min(th) >= SHOT_MIN).then_some((tw, th))
}

// A dragged region's size, which may be any shape: shot_size, else (Jev's limits hold no such shape, other models' do) its
// own, its longest side at most SHOT_MAX, the aspect kept, never padded or scaled up
pub fn region_size(w: u32, h: u32) -> (u32, u32) {
    shot_size(w, h).unwrap_or_else(|| {
        let s = (SHOT_MAX as f64 / w.max(h) as f64).min(1.0);
        (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1))
    })
}

// Try it's thumbnail of a Screenshot (docs/data-flow.md): at most THUMB_W wide, the aspect kept, never larger
pub const THUMB_W: u32 = 480;

pub fn thumb_size(w: u32, h: u32) -> (u32, u32) {
    if w <= THUMB_W {
        return (w.max(1), h.max(1));
    }
    (THUMB_W, ((h as f64 * THUMB_W as f64 / w as f64).round() as u32).max(1))
}

// Render element's value (core/engine): Jev's box as JSON (`{"top", "bottom", "left", "right"}`, also inside its "box"),
// a JSON array of four numbers, or four numbers apart by commas or spaces, which are left, top, right, bottom. As [left,
// top, right, bottom]; None: not a box.
pub fn box_value(text: &str) -> Option<[f64; 4]> {
    let s = text.trim();
    let named = |key: &str| -> Option<f64> {
        let at = s.find(&format!("\"{key}\""))? + key.len() + 2;
        let rest = s[at..].trim_start().strip_prefix(':')?.trim_start();
        let end = rest.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))).unwrap_or(rest.len());
        rest[..end].parse().ok()
    };
    let v = if s.starts_with('{') {
        [named("left")?, named("top")?, named("right")?, named("bottom")?]
    } else {
        let list = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')).unwrap_or(s);
        let nums: Vec<f64> = list.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).map(|p| p.parse().ok()).collect::<Option<_>>()?;
        <[f64; 4]>::try_from(nums).ok()?
    };
    v.iter().all(|x| x.is_finite()).then_some(v)
}

// A box as fractions of the screenshot from its top left (left, top, right, bottom) on what it shows (`area`, screen px:
// left, top, right, bottom: a monitor, a window or every screen): pixel_box of where that is on its monitor `mon`. Each
// fraction is clamped to 0-1.
pub fn screen_box(frac: [f64; 4], area: [i32; 4], mon: [i32; 4], min: i32, grow: i32) -> Option<[i32; 4]> {
    pixel_box(shot_px(frac, area), mon, min, grow)
}

// Fractions of a screenshot (left, top, right, bottom, each clamped to 0-1) on what it shows (`area`) in screen px
pub fn shot_px(frac: [f64; 4], area: [i32; 4]) -> [f64; 4] {
    let (w, h) = ((area[2] - area[0]) as f64, (area[3] - area[1]) as f64);
    let [l, t, r, b] = frac.map(|e| e.clamp(0.0, 1.0));
    [area[0] as f64 + l * w, area[1] as f64 + t * h, area[0] as f64 + r * w, area[1] as f64 + b * h]
}

// A box in screen px (left, top, right, bottom) as whole pixels [x, y, width, height]: its edges in order, the left and
// top rounded down and the right and bottom up, as pixel_box draws it (Find on screen's X, Y, Width, Height, so a
// Render element given them draws what it drew from the fractions). None: an edge isn't a number.
pub fn px_rect(px: [f64; 4]) -> Option<[i64; 4]> {
    if px.iter().any(|e| !e.is_finite()) {
        return None;
    }
    let (x0, x1) = (px[0].min(px[2]).floor(), px[0].max(px[2]).ceil());
    let (y0, y1) = (px[1].min(px[3]).floor(), px[1].max(px[3]).ceil());
    Some([x0 as i64, y0 as i64, (x1 - x0) as i64, (y1 - y0) as i64])
}

// Render element's X, Y, Width and Height, as typed or filled in (numbers, `.` as the decimal point), as [left, top,
// right, bottom]. None: one isn't a number (empty: a step that gave nothing).
pub fn xywh_box(x: &str, y: &str, w: &str, h: &str) -> Option<[f64; 4]> {
    let n = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    let (x, y, w, h) = (n(x)?, n(y)?, n(w)?, n(h)?);
    Some([x, y, x + w, y + h])
}

// A spot (docs/data-flow.md): a place on the screen as [left, top, width, height] in screen px of the virtual
// desktop, as text "812, 340, 160, 48" ({sN.spot}, Try it's out)
pub fn spot_text(s: [i64; 4]) -> String {
    format!("{}, {}, {}, {}", s[0], s[1], s[2], s[3])
}

// A spot read back: four numbers apart by commas or spaces, rounded. None: not four numbers, or a negative size.
pub fn parse_spot(text: &str) -> Option<[i64; 4]> {
    let nums: Vec<f64> = text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .map(|p| p.parse().ok().filter(|v: &f64| v.is_finite()))
        .collect::<Option<_>>()?;
    let s = <[f64; 4]>::try_from(nums).ok()?.map(|v| v.round() as i64);
    (s[2] >= 0 && s[3] >= 0).then_some(s)
}

// A spot's parts, given beside a spot field `key` as `{key}_{part}`, in this order everywhere (Centre X, Centre Y, Left,
// Top, Right, Bottom, Width, Height): the centre rounds down, right and bottom are left + width and top + height
pub fn spot_fields(key: &str, [l, t, w, h]: [i64; 4]) -> Vec<(String, i64)> {
    let parts =
        [("cx", l + w.div_euclid(2)), ("cy", t + h.div_euclid(2)), ("left", l), ("top", t), ("right", l + w), ("bottom", t + h), ("width", w), ("height", h)];
    parts.iter().map(|(p, v)| (format!("{key}_{p}"), *v)).collect()
}

// The point Click clicks: a spot's `part` (centre, the default; left, right, top, bottom: an edge's middle; topleft,
// topright, bottomleft, bottomright), moved dx right and dy down. Edges are inside the spot: the right one at left +
// width - 1.
pub fn spot_point([l, t, w, h]: [i64; 4], part: &str, dx: i64, dy: i64) -> (i64, i64) {
    let (cx, cy, r, b) = (l + w.div_euclid(2), t + h.div_euclid(2), l + (w - 1).max(0), t + (h - 1).max(0));
    let (x, y) = match part {
        "left" => (l, cy),
        "right" => (r, cy),
        "top" => (cx, t),
        "bottom" => (cx, b),
        "topleft" => (l, t),
        "topright" => (r, t),
        "bottomleft" => (l, b),
        "bottomright" => (r, b),
        _ => (cx, cy),
    };
    (x + dx, y + dy)
}

// A number as a step gives it (docs/data-flow.md): at most 4 decimals, `.` as the decimal point, no trailing
// zeros ("812", "0.4213", "0.5")
pub fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

pub fn plain_number(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

// How sure a step was (docs/data-flow.md, "certainty as a percent"): a 0-1 probability as the whole percent a
// step gives, half up (0.855 → 86). Snapped to 1/1000 % first so 0.855 * 100 = 85.4999… still rounds up.
pub fn percent(p: f64) -> i64 {
    let milli = (p.clamp(0.0, 1.0) * 100_000.0).round() as i64;
    (milli + 500) / 1000
}

// An If source that is a percent: a step's `confidence` ("s2.confidence") or the old {confidence} ("97%")
pub fn percent_source(source: &str) -> bool {
    let s = source.trim().trim_start_matches('{').trim_end_matches('}');
    s == "confidence"
        || s.strip_suffix(".confidence")
            .and_then(|id| id.strip_prefix('s'))
            .is_some_and(|n| !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
}

// A saved If threshold on a percent source from when confidence was 0-1: n × 100 when n ≤ 1 (0.8 → 80), else None, so it
// runs once (a migrated 80 stays)
pub fn percent_threshold(source: &str, test: &str, n: f64) -> Option<f64> {
    (percent_source(source) && matches!(test, "above" | "below" | "equals") && n <= 1.0).then(|| round4(n * 100.0))
}

// {uuid}: a version 4 UUID from 32 random hex digits, 8-4-4-4-12 with the version nibble 4 and the variant bits 10
pub fn uuid_v4(hex: &str) -> String {
    let h: Vec<char> = hex.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_lowercase()).chain(std::iter::repeat('0')).take(32).collect();
    let s = |r: std::ops::Range<usize>| h[r].iter().collect::<String>();
    let variant = ['8', '9', 'a', 'b'][(h[16].to_digit(16).unwrap_or(0) & 3) as usize];
    format!("{}-{}-4{}-{variant}{}-{}", s(0..8), s(8..12), s(13..16), s(17..20), s(20..32))
}

// The part of rectangle `a` inside `b` (left, top, right, bottom): a window cut to its monitor for a Screenshot of the
// active window. None: they don't overlap.
pub fn clip_rect(a: [i32; 4], b: [i32; 4]) -> Option<[i32; 4]> {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (r[2] > r[0] && r[3] > r[1]).then_some(r)
}

// A box in screen px (left, top, right, bottom) on its monitor (the same): the window rect of a frame `grow` px wide
// around it, on that monitor. Edges are put in order and kept on the monitor; a box under `min` px across grows to it
// about its centre. None: an edge isn't a number, or the monitor has no size.
pub fn pixel_box(px: [f64; 4], mon: [i32; 4], min: i32, grow: i32) -> Option<[i32; 4]> {
    if px.iter().any(|e| !e.is_finite()) || mon[2] <= mon[0] || mon[3] <= mon[1] {
        return None;
    }
    let [l, t, r, b] = px;
    // One axis: from..to of the monitor's lo..hi
    let axis = |a: f64, z: f64, lo: i32, hi: i32| {
        let (a, z) = (a.clamp(lo as f64, hi as f64), z.clamp(lo as f64, hi as f64));
        let (mut from, mut to) = (a.min(z).floor() as i32, a.max(z).ceil() as i32);
        if to - from < min {
            from = (from + to - min) / 2;
            to = from + min;
        }
        (from, to) = (from - grow, to + grow);
        // kept on the monitor: moved in first, cut only when it's bigger than the monitor
        if from < lo {
            (from, to) = (lo, to + lo - from);
        }
        if to > hi {
            (from, to) = ((from - (to - hi)).max(lo), hi);
        }
        (from, to)
    };
    let (x0, x1) = axis(l, r, mon[0], mon[2]);
    let (y0, y1) = axis(t, b, mon[1], mon[3]);
    Some([x0, y0, x1, y1])
}

// Render element's look (its step's color, thickness, radius, animation, stays; settings/state.js normSteps clamps them
// alike): missing or out of range = the default or the nearest allowed value. Sizes in logical px, scaled by the DPI.
pub const BOX_COLOR: (u8, u8, u8) = (0xE5, 0x48, 0x4D); // docs/design-core.md's error red #e5484d
pub const BOX_THICKNESS: (f64, f64, f64) = (3.0, 1.0, 20.0); // default, min, max
pub const BOX_RADIUS: (f64, f64, f64) = (8.0, 0.0, 64.0);
pub const BOX_STAYS: (f64, f64, f64) = (5.0, 0.5, 60.0); // seconds
                                                         // The draw-in: the stroke traces the outline over BOX_DRAW_MS, ease-out (CSS's easeOutCubic); a fade-in takes BOX_FADE_MS
pub const BOX_DRAW_MS: u32 = 450;
pub const BOX_DRAW_EASE: [f32; 4] = [0.33, 1.0, 0.68, 1.0];
pub const BOX_FADE_MS: u32 = 200;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoxAnim {
    Draw,
    Fade,
    None,
}

impl BoxAnim {
    // The step's `animation`: "draw" (also missing or unknown), "fade", "none"
    pub fn named(name: Option<&str>) -> Self {
        match name {
            Some("fade") => BoxAnim::Fade,
            Some("none") => BoxAnim::None,
            _ => BoxAnim::Draw,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            BoxAnim::Draw => "draw",
            BoxAnim::Fade => "fade",
            BoxAnim::None => "none",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxStyle {
    pub color: (u8, u8, u8),
    pub thickness: f32,
    pub radius: f32,
    pub anim: BoxAnim,
    pub stays_ms: u64,
}

impl BoxStyle {
    pub fn read(color: Option<&str>, thickness: Option<f64>, radius: Option<f64>, anim: Option<&str>, stays: Option<f64>) -> Self {
        let pick = |v: Option<f64>, (def, lo, hi): (f64, f64, f64)| v.filter(|v| v.is_finite()).map_or(def, |v| v.clamp(lo, hi));
        let hex = |s: &str| -> Option<(u8, u8, u8)> {
            let h = s.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
            let c = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
            Some((c(0)?, c(2)?, c(4)?))
        };
        BoxStyle {
            color: color.and_then(hex).unwrap_or(BOX_COLOR),
            thickness: pick(thickness, BOX_THICKNESS) as f32,
            radius: pick(radius, BOX_RADIUS) as f32,
            anim: BoxAnim::named(anim),
            stays_ms: (pick(stays, BOX_STAYS) * 1000.0).round() as u64,
        }
    }
}

// Room around the stroke in its window, for anti-aliasing (device px)
pub const BOX_PAD: i32 = 2;

// The frame's window (screen px) and its stroke's centre line in it (x, y, w, h) with its corner radius, for `outer`: the
// target grown by the stroke's width (screen_box / pixel_box with `grow` = thickness rounded up), so the stroke lies
// outside what it points at. The radius is never more than half the line's shorter side.
pub fn box_frame(outer: [i32; 4], thickness: f32, radius: f32) -> ([i32; 4], [f32; 4], f32) {
    let [l, t, r, b] = outer;
    let window = [l - BOX_PAD, t - BOX_PAD, r + BOX_PAD, b + BOX_PAD];
    let grow = thickness.ceil();
    // The centre line: half the stroke inside the outer edge, and as far out from the target as the stroke is wide
    let inset = BOX_PAD as f32 + grow - thickness / 2.0;
    let (w, h) = (((r - l) as f32 - 2.0 * (grow - thickness / 2.0)).max(0.0), ((b - t) as f32 - 2.0 * (grow - thickness / 2.0)).max(0.0));
    let radius = radius.clamp(0.0, w.min(h) / 2.0);
    (window, [inset, inset, w, h], radius)
}

// --- The Text step, If's numbers and times, Read a file (core/engine, docs/steps.md) ---

// Title case: each word's first letter up and the rest down (a word starts after a space; punctuation before its first
// letter doesn't count, a digit does: "3rd")
pub fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if c.is_whitespace() {
            start = true;
            out.push(c);
        } else if c.is_alphanumeric() {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
        }
    }
    out
}

// Sentence case: all down, then the text's first letter and the first after . ! ? and a space up
pub fn sentence_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut cap, mut ended) = (true, false);
    for c in s.chars() {
        if c.is_alphanumeric() {
            if cap && c.is_alphabetic() {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            (cap, ended) = (false, false);
            continue;
        }
        if matches!(c, '.' | '!' | '?') {
            ended = true;
        } else if c.is_whitespace() && ended {
            cap = true;
        }
        out.push(c);
    }
    out
}

// A text's lines, the line break it uses and whether it ends with one
fn text_lines(s: &str) -> (Vec<&str>, &'static str, bool) {
    (s.lines().collect(), if s.contains("\r\n") { "\r\n" } else { "\n" }, s.ends_with('\n'))
}

fn join_lines(lines: &[&str], nl: &str, trailing: bool) -> String {
    let mut out = lines.join(nl);
    if trailing {
        out.push_str(nl);
    }
    out
}

// Lines in order, any case first, then as written
pub fn sort_lines(s: &str) -> String {
    let (mut lines, nl, trailing) = text_lines(s);
    lines.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));
    join_lines(&lines, nl, trailing)
}

// Lines seen before go (exact match), the first of each stays where it was
pub fn dedupe_lines(s: &str) -> String {
    let (lines, nl, trailing) = text_lines(s);
    let mut seen = std::collections::HashSet::new();
    let kept: Vec<&str> = lines.into_iter().filter(|l| seen.insert(*l)).collect();
    join_lines(&kept, nl, trailing)
}

// One of the lines with text, picked by `r` (random); None: there's none
pub fn pick_line(s: &str, r: u64) -> Option<&str> {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    (!lines.is_empty()).then(|| lines[(r % lines.len() as u64) as usize])
}

// %XX decoded (UTF-8; a broken sequence shows as U+FFFD), anything else as it is (+ stays a plus)
pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |j: usize| b.get(j).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// Valid JSON laid out again, its keys' order and numbers as written: minified, or indented by two spaces
pub fn json_layout(json: &str, pretty: bool) -> String {
    let (mut min, mut quoted, mut escaped) = (String::with_capacity(json.len()), false, false);
    for c in json.chars() {
        if quoted {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
            min.push(c);
        } else if !c.is_whitespace() {
            quoted = c == '"';
            min.push(c);
        }
    }
    if !pretty {
        return min;
    }
    let chars: Vec<char> = min.chars().collect();
    let mut out = String::with_capacity(min.len() * 2);
    let mut depth = 0usize;
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    (quoted, escaped) = (false, false);
    for (i, &c) in chars.iter().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
            out.push(c);
            continue;
        }
        match c {
            '"' => {
                quoted = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                if !matches!(chars.get(i + 1), Some('}' | ']')) {
                    depth += 1;
                    line(&mut out, depth);
                }
            }
            '}' | ']' => {
                // (the character before it outside a string: an empty one's opening)
                if !(i > 0 && matches!(chars[i - 1], '{' | '[')) {
                    depth = depth.saturating_sub(1);
                    line(&mut out, depth);
                }
                out.push(c);
            }
            ',' => {
                out.push(c);
                line(&mut out, depth);
            }
            ':' => out.push_str(": "),
            _ => out.push(c),
        }
    }
    out
}

// The Text step's Calculate: + - * / % ^ (right-associative, above a unary minus: -2^2 = -4), parentheses, decimals
// with a point; × ÷ − too, and a trailing = is ignored
pub fn calc(expr: &str) -> Result<f64, &'static str> {
    const BAD: &str = "not a calculation";
    struct P {
        c: Vec<char>,
        i: usize,
        depth: u32, // nesting, so a long chain of ( or - can't run the stack out
    }
    impl P {
        fn peek(&mut self) -> Option<char> {
            while self.c.get(self.i).is_some_and(|c| c.is_whitespace()) {
                self.i += 1;
            }
            self.c.get(self.i).copied()
        }
        fn eat(&mut self, want: char) -> bool {
            let hit = self.peek() == Some(want);
            self.i += hit as usize;
            hit
        }
        fn expr(&mut self) -> Result<f64, &'static str> {
            let mut v = self.term()?;
            loop {
                if self.eat('+') {
                    v += self.term()?;
                } else if self.eat('-') {
                    v -= self.term()?;
                } else {
                    return Ok(v);
                }
            }
        }
        fn term(&mut self) -> Result<f64, &'static str> {
            let mut v = self.unary()?;
            loop {
                let op = match self.peek() {
                    Some(c @ ('*' | '/' | '%')) => c,
                    _ => return Ok(v),
                };
                self.i += 1;
                let r = self.unary()?;
                if op != '*' && r == 0.0 {
                    return Err("can't divide by zero");
                }
                v = match op {
                    '*' => v * r,
                    '/' => v / r,
                    _ => v % r,
                };
            }
        }
        fn unary(&mut self) -> Result<f64, &'static str> {
            self.depth += 1;
            if self.depth > 200 {
                return Err(BAD);
            }
            let v = if self.eat('-') {
                -self.unary()?
            } else if self.eat('+') {
                self.unary()?
            } else {
                let base = self.atom()?;
                if self.eat('^') {
                    let exp = self.unary()?;
                    let v = base.powf(exp);
                    // NaN from two plain numbers: a negative one to a fraction (any other NaN comes from too big a number)
                    if v.is_nan() && base.is_finite() && exp.is_finite() {
                        return Err("not a real number");
                    }
                    v
                } else {
                    base
                }
            };
            self.depth -= 1;
            Ok(v)
        }
        fn atom(&mut self) -> Result<f64, &'static str> {
            if self.eat('(') {
                let v = self.expr()?;
                return if self.eat(')') { Ok(v) } else { Err(BAD) };
            }
            self.peek();
            let start = self.i;
            while self.c.get(self.i).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
                self.i += 1;
            }
            self.c[start..self.i].iter().collect::<String>().parse().map_err(|_| BAD)
        }
    }
    let norm: String = expr
        .trim()
        .trim_end_matches('=')
        .chars()
        .map(|c| match c {
            '×' => '*',
            '÷' => '/',
            '\u{2212}' => '-',
            c => c,
        })
        .collect();
    let mut p = P { c: norm.chars().collect(), i: 0, depth: 0 };
    let v = p.expr()?;
    if p.peek().is_some() {
        return Err(BAD);
    }
    if !v.is_finite() {
        return Err("too big a number");
    }
    Ok(v)
}

// A calculation's result as text: whole numbers plainly, others with up to 10 decimals
pub fn calc_text(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{v:.10}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

// A value an If step compares as a number: spaces and a % at the end ignored, − as a minus, a lone comma (no point) as
// the decimal point. None: not a number.
pub fn loose_number(s: &str) -> Option<f64> {
    let t: String =
        s.trim().trim_end_matches('%').chars().filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}')).map(|c| if c == '\u{2212}' { '-' } else { c }).collect();
    let t = if t.matches(',').count() == 1 && !t.contains('.') { t.replace(',', ".") } else { t };
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

// "HH:MM" (24-hour, "8:05" too) as minutes after midnight
pub fn day_minute(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let ok = |p: &str, len: std::ops::RangeInclusive<usize>| len.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
    if !ok(h, 1..=2) || !ok(m, 2..=2) {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

// from ≤ now < to; `to` before `from` spans midnight; equal is never
pub fn in_day_window(now: u32, from: u32, to: u32) -> bool {
    match from.cmp(&to) {
        std::cmp::Ordering::Less => from <= now && now < to,
        std::cmp::Ordering::Greater => now >= from || now < to,
        std::cmp::Ordering::Equal => false,
    }
}

// A text file's bytes as text: UTF-8 (its BOM dropped), UTF-16 LE / BE with a BOM, else `ansi` (the PC's code page).
// None: NUL bytes without a UTF-16 BOM, which isn't a text file.
pub fn decode_text(bytes: &[u8], ansi: impl Fn(&[u8]) -> String) -> Option<String> {
    let utf16 = |b: &[u8], le: bool| {
        let units: Vec<u16> = b.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(b) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some(String::from_utf8_lossy(b).into_owned());
    }
    if let Some(b) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return Some(utf16(b, true));
    }
    if let Some(b) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Some(utf16(b, false));
    }
    if bytes.contains(&0) {
        return None;
    }
    Some(std::str::from_utf8(bytes).map_or_else(|_| ansi(bytes), str::to_string))
}

// --- Save as a file, Rename files, Convert images (core/engine, docs/steps.md) ---

// A name no file has: `name` itself, else "Note (2).txt", "Note (3).txt", … (`taken`: a name in use)
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    (2u32..).map(|n| format!("{stem} ({n}){ext}")).find(|n| !taken(n)).unwrap_or_default()
}

// How Convert images sizes a picture: as it is, its longest side at most so many px, a percent of each side, or exactly
// this size with its edges cut (cover_crop)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resize {
    Keep,
    Long(u32),
    Pct(u32),
    Cover(u32, u32),
}

// A w x h picture's new size: Long scales it down to its px, the aspect kept, never up; Pct rounds each side; at least 1
pub fn resized(w: u32, h: u32, r: Resize) -> (u32, u32) {
    let scale = |s: f64| (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1));
    match r {
        Resize::Long(px) if w.max(h) > px => scale(px as f64 / w.max(h) as f64),
        Resize::Pct(p) => scale(p as f64 / 100.0),
        Resize::Cover(tw, th) => (tw, th),
        _ => (w, h),
    }
}

// The part of a w x h picture that, scaled to tw x th, covers it unstretched: [left, top, width, height], the middle, its
// two cut edges within a pixel of each other. All sizes above 0.
pub fn cover_crop(w: u32, h: u32, tw: u32, th: u32) -> [u32; 4] {
    let (wide, high) = (w as u64 * th as u64, h as u64 * tw as u64);
    if wide > high {
        let keep = ((high + th as u64 / 2) / th as u64).clamp(1, w as u64) as u32;
        [(w - keep) / 2, 0, keep, h]
    } else {
        let keep = ((wide + tw as u64 / 2) / tw as u64).clamp(1, h as u64) as u32;
        [0, (h - keep) / 2, w, keep]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_bytes() {
        let w = wav_of(&[1, 2, 3, 4], 24_000, 1, 16);
        assert_eq!(w.len(), 48);
        assert_eq!((&w[..4], &w[8..16], &w[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
        let u32_at = |i: usize| u32::from_le_bytes([w[i], w[i + 1], w[i + 2], w[i + 3]]);
        let u16_at = |i: usize| u16::from_le_bytes([w[i], w[i + 1]]);
        assert_eq!(
            (u32_at(4), u32_at(16), u16_at(20), u16_at(22), u32_at(24), u32_at(28), u16_at(32), u16_at(34), u32_at(40)),
            (40, 16, 1, 1, 24_000, 48_000, 2, 16, 4)
        );
        assert_eq!(&w[44..], &[1, 2, 3, 4]);
    }

    #[test]
    fn a_tick_leaves_a_question_and_another_pills_text() {
        assert!(tick_shows(None, "a"), "nothing showing");
        assert!(tick_shows(Some((false, "a")), "a"), "its own busy text");
        assert!(!tick_shows(Some((true, "a")), "a"), "a question");
        assert!(!tick_shows(Some((true, "")), "a"), "the core's question");
        assert!(!tick_shows(Some((false, "b")), "a"), "another pill's");
        assert!(!tick_shows(Some((false, "")), "a"), "the core's notice");
    }

    #[test]
    fn show_box_looks() {
        let d = BoxStyle::read(None, None, None, None, None);
        assert_eq!(d, BoxStyle { color: (0xE5, 0x48, 0x4D), thickness: 3.0, radius: 8.0, anim: BoxAnim::Draw, stays_ms: 5000 }, "missing: the defaults");
        let s = BoxStyle::read(Some("#22AAff"), Some(6.5), Some(0.0), Some("fade"), Some(2.5));
        assert_eq!(s, BoxStyle { color: (0x22, 0xAA, 0xFF), thickness: 6.5, radius: 0.0, anim: BoxAnim::Fade, stays_ms: 2500 });
        let wild = BoxStyle::read(Some("red"), Some(500.0), Some(-3.0), Some("spin"), Some(0.0));
        assert_eq!(wild, BoxStyle { color: BOX_COLOR, thickness: 20.0, radius: 0.0, anim: BoxAnim::Draw, stays_ms: 500 }, "clamped, unknown = default");
        assert_eq!(
            BoxStyle::read(Some("#12345"), Some(f64::NAN), Some(1e9), Some("none"), Some(1e9)),
            BoxStyle { color: BOX_COLOR, thickness: 3.0, radius: 64.0, anim: BoxAnim::None, stays_ms: 60_000 }
        );
    }

    #[test]
    fn show_box_strokes_outside_its_target() {
        // A 100 x 40 target at (500, 300); 3 px stroke: outer = target grown by 3
        let (window, [x, y, w, h], r) = box_frame([497, 297, 603, 343], 3.0, 8.0);
        assert_eq!(window, [495, 295, 605, 345], "room to anti-alias");
        // In screen px the stroke's inner edge is the target's edge: (window.x + x + 1.5) = 500
        assert_eq!((window[0] as f32 + x + 1.5, window[1] as f32 + y + 1.5), (500.0, 300.0));
        assert_eq!((window[0] as f32 + x + w - 1.5, window[1] as f32 + y + h - 1.5), (600.0, 340.0), "and on the far side");
        assert_eq!(r, 8.0);
        // A fractional width rounds the room up: the stroke still stays off the target
        let (window, [x, _, w, _], _) = box_frame([497, 297, 603, 343], 2.5, 8.0);
        assert_eq!((window[0] as f32 + x + 1.25, window[0] as f32 + x + w - 1.25), (500.0, 600.0));
        // The radius: never more than half the shorter side
        assert_eq!(box_frame([0, 0, 30, 20], 2.0, 64.0).2, 9.0, "the line is 28 x 18");
        assert_eq!(box_frame([0, 0, 30, 20], 2.0, 0.0).2, 0.0, "square");
        assert_eq!(box_frame([0, 0, 2, 2], 3.0, 8.0).1[2], 0.0, "too small for its stroke: a zero line, not a negative one");
    }

    #[test]
    fn screenshots_fit_jevs_limits() {
        assert_eq!(shot_size(1920, 1080), Some((1568, 882)));
        assert_eq!(shot_size(3840, 2160), Some((1568, 882)));
        assert_eq!(shot_size(1080, 1920), Some((882, 1568)), "a portrait screen");
        assert_eq!(shot_size(1280, 720), Some((1280, 720)), "small enough: as it is");
        assert_eq!(shot_size(5120, 1440), Some((1568, 441)), "super ultrawide");
        assert_eq!(shot_size(800, 200), Some((1120, 280)), "a side under 280 is scaled up");
        assert_eq!(shot_size(1568, 1568), Some((1568, 1568)));
        assert_eq!(shot_size(10000, 1000), None, "too wide to fit both limits");
        assert_eq!(shot_size(0, 1080), None);
        for (w, h) in [(2560, 1440), (3440, 1440), (1366, 768), (2880, 1800), (7680, 2160)] {
            let (tw, th) = shot_size(w, h).unwrap();
            assert!((SHOT_MIN..=SHOT_MAX).contains(&tw) && (SHOT_MIN..=SHOT_MAX).contains(&th) && tw as u64 * th as u64 <= 2_458_624, "{w}x{h}: {tw}x{th}");
            assert!(((tw as f64 / th as f64) - (w as f64 / h as f64)).abs() < 0.01, "{w}x{h}: the aspect kept");
        }
        assert_eq!(region_size(1920, 1080), (1568, 882), "a shape Jev takes: its size");
        assert_eq!(region_size(861, 71), (861, 71), "too thin for Jev: as it is");
        assert_eq!(region_size(71, 861), (71, 861));
        assert_eq!(region_size(3136, 100), (1568, 50), "only ever smaller, the aspect kept");
        assert_eq!(region_size(4000, 2), (1568, 1), "never to nothing");
    }

    #[test]
    fn thumbs_are_480_wide_at_most() {
        assert_eq!(thumb_size(1568, 882), (480, 270));
        assert_eq!(thumb_size(882, 1568), (480, 853), "a portrait screen: the width counts");
        assert_eq!(thumb_size(400, 300), (400, 300), "never scaled up");
        assert_eq!(thumb_size(5000, 2), (480, 1), "never 0 px tall");
        assert_eq!(thumb_size(0, 0), (1, 1));
    }

    #[test]
    fn jevs_box_on_the_screen() {
        // A second monitor right of a 1920 px one, 2560 x 1440
        let mon = [1920, 0, 4480, 1440];
        assert_eq!(screen_box([0.1, 0.25, 0.2, 0.5], mon, mon, 8, 0), Some([2176, 360, 2432, 720]));
        assert_eq!(screen_box([0.1, 0.25, 0.2, 0.5], mon, mon, 8, 4), Some([2172, 356, 2436, 724]), "grown for the frame");
        assert_eq!(screen_box([0.2, 0.5, 0.1, 0.25], mon, mon, 8, 0), screen_box([0.1, 0.25, 0.2, 0.5], mon, mon, 8, 0), "swapped edges");
        assert_eq!(screen_box([-1.0, -0.2, 2.0, 1.4], mon, mon, 8, 0), Some(mon), "clamped to the screenshot");
        assert_eq!(screen_box([-1.0, -0.2, 2.0, 1.4], mon, mon, 8, 5), Some(mon), "never off its monitor");
        assert_eq!(screen_box([0.5, 0.5, 0.5, 0.5], mon, mon, 24, 0), Some([3188, 708, 3212, 732]), "a point grows about its centre");
        assert_eq!(screen_box([0.0, 0.0, 0.0, 0.0], mon, mon, 24, 3), Some([1920, 0, 1950, 30]), "at the corner it moves in, not off");
        assert_eq!(screen_box([1.0, 1.0, 1.0, 1.0], mon, mon, 24, 3), Some([4450, 1410, 4480, 1440]));
        // A monitor left of and above the primary one: negative coordinates
        let left = [-1280, -1024, 0, 0];
        assert_eq!(screen_box([0.0, 0.0, 0.5, 1.0], left, left, 8, 0), Some([-1280, -1024, -640, 0]));
        assert_eq!(screen_box([f64::NAN, 0.5, 0.1, 0.2], mon, mon, 8, 0), None);
        assert_eq!(screen_box([0.1, 0.1, 0.2, 0.5], [0, 0, 0, 1080], [0, 0, 0, 1080], 8, 0), None, "a monitor with no size");
        // A screenshot of a window on that monitor: fractions of the window; the frame may lie outside it, on the monitor
        let win = [2000, 100, 3000, 900];
        assert_eq!(screen_box([0.25, 0.25, 0.75, 0.75], win, mon, 8, 0), Some([2250, 300, 2750, 700]));
        assert_eq!(screen_box([0.0, 0.0, 0.0, 0.0], win, mon, 24, 3), Some([1985, 85, 2015, 115]), "past the window's corner");
        // Every screen: the virtual screen, the box kept on the monitor it falls on
        assert_eq!(screen_box([0.5, 0.0, 1.0, 1.0], [0, 0, 4480, 1440], mon, 8, 0), Some([2240, 0, 4480, 1440]));
        // Screen pixels: as they are, kept on their monitor
        assert_eq!(pixel_box([2176.0, 360.0, 2432.0, 720.0], mon, 8, 3), Some([2173, 357, 2435, 723]));
        assert_eq!(pixel_box([2432.0, 720.0, 2176.0, 360.0], mon, 8, 0), Some([2176, 360, 2432, 720]), "swapped");
        assert_eq!(pixel_box([1800.0, -50.0, 2000.0, 100.0], mon, 8, 0), Some([1920, 0, 2000, 100]), "cut to the monitor");
        assert_eq!(pixel_box([100.5, 100.5, 100.5, 100.5], [0, 0, 1920, 1080], 16, 0), Some([92, 92, 108, 108]), "a point grows");
    }

    #[test]
    fn a_window_is_cut_to_its_monitor() {
        let mon = [1920, 0, 4480, 1440];
        assert_eq!(clip_rect([2000, 100, 3000, 900], mon), Some([2000, 100, 3000, 900]), "inside: as it is");
        assert_eq!(clip_rect([1800, -20, 2600, 700], mon), Some([1920, 0, 2600, 700]), "hanging over the edge: cut");
        assert_eq!(clip_rect([-8, -8, 1928, 1088], [0, 0, 1920, 1080]), Some([0, 0, 1920, 1080]), "maximized, its hidden border off screen");
        assert_eq!(clip_rect([0, 0, 1920, 1080], mon), None, "on another monitor");
        assert_eq!(clip_rect([1920, 0, 1920, 500], mon), None, "no width");
    }

    #[test]
    fn show_box_reads_a_box() {
        let jev = r#"{"top": 0.91, "bottom": 0.95, "left": 0.61, "right": 0.66, "confidence": 0.85}"#;
        assert_eq!(box_value(jev), Some([0.61, 0.91, 0.66, 0.95]), "Jev's box: named edges");
        assert_eq!(
            box_value(r#"{"type": "box", "box": {"left": 1e-1, "right": 0.2, "top": 0, "bottom": 1}, "confidence": 0.9}"#),
            Some([0.1, 0.0, 0.2, 1.0]),
            "Jev's answer as it comes"
        );
        assert_eq!(box_value(" 100, 200, 300, 400 "), Some([100.0, 200.0, 300.0, 400.0]), "four numbers: left, top, right, bottom");
        assert_eq!(box_value("100 200\t300 400"), Some([100.0, 200.0, 300.0, 400.0]));
        assert_eq!(box_value("[-1280, -40.5, -640, 0]"), Some([-1280.0, -40.5, -640.0, 0.0]), "a JSON array, negative numbers");
        for bad in [
            "",
            "{box}",
            "1, 2, 3",
            "1, 2, 3, 4, 5",
            "1, 2, three, 4",
            r#"{"top": 0.1, "left": 0.2, "right": 0.3}"#,
            r#"{"top": "x", "bottom": 1, "left": 0, "right": 1}"#,
            "NaN, 1, 2, 3",
        ] {
            assert_eq!(box_value(bad), None, "{bad}");
        }
    }

    // Find on screen's X, Y, Width, Height (docs/data-flow.md) and Render element's four fields
    #[test]
    fn step_fields_in_pixels() {
        // Jev's fractions on a second monitor's screenshot: the pixels Render element drew from them
        let mon = [1920, 0, 4480, 1440];
        let frac = [0.42, 0.31, 0.5, 0.36];
        let px = px_rect(shot_px(frac, mon)).unwrap();
        assert_eq!(px, [2995, 446, 205, 73]);
        let [x, y, w, h] = px.map(|v| v as f64);
        assert_eq!(pixel_box([x, y, x + w, y + h], mon, 8, 3), screen_box(frac, mon, mon, 8, 3), "the same box either way");
        assert_eq!(px_rect(shot_px([0.5, 0.36, 0.42, 0.31], mon)), Some(px), "edges in order");
        assert_eq!(px_rect(shot_px([-0.5, 0.0, 1.5, 1.0], [-1280, -1024, 0, 0])), Some([-1280, -1024, 1280, 1024]), "clamped, negative coordinates");
        assert_eq!(px_rect([10.2, 20.7, 30.5, 40.0]), Some([10, 20, 21, 20]));
        assert_eq!(px_rect([f64::NAN, 0.0, 1.0, 1.0]), None);
        assert_eq!(xywh_box(" 812", "340 ", "96", "54"), Some([812.0, 340.0, 908.0, 394.0]));
        assert_eq!(xywh_box("0.42", "0.31", "0.08", "0.05").map(|b| b.map(round4)), Some([0.42, 0.31, 0.5, 0.36]));
        assert_eq!(xywh_box("-1280", "-40.5", "10", "-5"), Some([-1280.0, -40.5, -1270.0, -45.5]));
        for bad in [["", "1", "2", "3"], ["1", "2", "3", "four"], ["NaN", "1", "2", "3"], ["inf", "1", "2", "3"], ["1,5", "1", "2", "3"]] {
            assert_eq!(xywh_box(bad[0], bad[1], bad[2], bad[3]), None, "{bad:?}");
        }
    }

    // A spot as text and read back, its parts, and the points Click clicks (docs/data-flow.md)
    #[test]
    fn spots_and_their_parts() {
        let s = [812, 340, 160, 48];
        assert_eq!(spot_text(s), "812, 340, 160, 48");
        assert_eq!(parse_spot(&spot_text(s)), Some(s));
        assert_eq!(parse_spot(" 812 340\t160,48 "), Some(s), "commas or spaces");
        assert_eq!(parse_spot("811.6, 340.4, 160, 47.5"), Some(s), "rounded");
        assert_eq!(parse_spot("-1280, -40, 10, 0"), Some([-1280, -40, 10, 0]), "a left monitor; no height");
        for bad in ["", "{s2.spot}", "1, 2, 3", "1, 2, 3, 4, 5", "1, 2, three, 4", "NaN, 1, 2, 3", "inf, 1, 2, 3", "1, 2, -3, 4", "1, 2, 3, -4"] {
            assert_eq!(parse_spot(bad), None, "{bad}");
        }
        let names = |key: &str, s| spot_fields(key, s).into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        assert_eq!(names("spot", s), "spot_cx=892 spot_cy=364 spot_left=812 spot_top=340 spot_right=972 spot_bottom=388 spot_width=160 spot_height=48");
        assert_eq!(
            names("area", [-1280, -1024, 1280, 1024]),
            "area_cx=-640 area_cy=-512 area_left=-1280 area_top=-1024 area_right=0 area_bottom=0 area_width=1280 area_height=1024"
        );
        assert_eq!(
            names("spot", [-5, -5, 5, 3]),
            "spot_cx=-3 spot_cy=-4 spot_left=-5 spot_top=-5 spot_right=0 spot_bottom=-2 spot_width=5 spot_height=3",
            "the centre rounds down"
        );
        // Every part; edges inside the spot
        for (part, at) in [
            ("centre", (892, 364)),
            ("", (892, 364)),
            ("middle", (892, 364)),
            ("left", (812, 364)),
            ("right", (971, 364)),
            ("top", (892, 340)),
            ("bottom", (892, 387)),
            ("topleft", (812, 340)),
            ("topright", (971, 340)),
            ("bottomleft", (812, 387)),
            ("bottomright", (971, 387)),
        ] {
            assert_eq!(spot_point(s, part, 0, 0), at, "{part}");
        }
        assert_eq!(spot_point(s, "centre", -10, 5), (882, 369), "moved right and down, either way");
        assert_eq!(spot_point([-1280, -40, 10, 10], "bottomright", 0, 0), (-1271, -31), "a left monitor");
        assert_eq!(spot_point([-1280, -40, 10, 10], "centre", 0, -2), (-1275, -37));
        assert_eq!(spot_point([5, 5, 0, 0], "bottomright", 0, 0), (5, 5), "no size: its corner");
    }

    #[test]
    fn numbers_and_uuids_as_text() {
        assert_eq!(plain_number(812.0), "812");
        assert_eq!(plain_number(0.42), "0.42");
        assert_eq!(plain_number(0.123456), "0.1235");
        assert_eq!(plain_number(-0.00001), "0");
        assert_eq!(plain_number(-12.5), "-12.5");
        assert_eq!(plain_number(1.0), "1");
        assert_eq!(round4(0.853719), 0.8537);
        // The version nibble is 4 and the variant one of 8, 9, a, b, whatever the random digits were
        assert_eq!(uuid_v4("0123456789abcdefFEDCBA9876543210"), "01234567-89ab-4def-bedc-ba9876543210");
        assert_eq!(uuid_v4("ffffffffffffffff0fffffffffffffff"), "ffffffff-ffff-4fff-8fff-ffffffffffff");
        assert_eq!(uuid_v4("12"), "12000000-0000-4000-8000-000000000000", "too few digits: zeros");
    }

    // Certainty as a percent: whole, half up, 0-100; old 0-1 If thresholds on it ×100 once
    #[test]
    fn certainty_as_a_percent() {
        let cases = [(0.85, 85), (0.855, 86), (0.125, 13), (0.005, 1), (0.0049, 0), (0.8537, 85), (0.97, 97), (0.0, 0), (1.0, 100), (1.7, 100), (-0.2, 0)];
        for (p, want) in cases {
            assert_eq!(percent(p), want, "{p}");
        }
        for s in ["s2.confidence", "{s12.confidence}", "confidence", " {confidence} "] {
            assert!(percent_source(s), "{s}");
        }
        for s in ["s2.x", "s.confidence", "s01.confidence", "a2.confidence", "s2.confidence.x", "decision", ""] {
            assert!(!percent_source(s), "{s}");
        }
        assert_eq!(percent_threshold("s2.confidence", "above", 0.8), Some(80.0));
        assert_eq!(percent_threshold("{confidence}", "below", 0.57), Some(57.0));
        assert_eq!(percent_threshold("s2.confidence", "equals", 1.0), Some(100.0));
        assert_eq!(percent_threshold("s2.confidence", "above", 80.0), None, "already a percent: once only");
        assert_eq!(percent_threshold("s2.confidence", "longer", 0.8), None);
        assert_eq!(percent_threshold("s2.x", "above", 0.8), None);
    }

    #[test]
    fn swallowed_keys_lose_their_up_only() {
        let (esc, f8) = (0x1B, 0x77);
        let mut list = Vec::new();
        // A swallowed press: its up too; the key-repeat changes nothing
        swallow_down(&mut list, esc, true, false);
        swallow_down(&mut list, esc, true, true);
        assert!(swallow_up(&mut list, esc) && list.is_empty());
        assert!(!swallow_up(&mut list, esc), "an up whose down passed passes");
        // Esc held to end a recording: the repeat after it ended reaches the app, so its up must too
        swallow_down(&mut list, esc, true, false);
        swallow_down(&mut list, esc, false, true);
        assert!(!swallow_up(&mut list, esc));
        // An up the hook never saw: the next press passes, and so does its up
        swallow_down(&mut list, f8, true, false);
        swallow_down(&mut list, f8, false, false);
        assert!(!swallow_up(&mut list, f8) && list.is_empty());
        // F8 held (it reached the app), then Ctrl: the repeat is the ^F8 hotkey, swallowed, but the up isn't
        swallow_down(&mut list, f8, true, true);
        assert!(!swallow_up(&mut list, f8));
        // Two keys at once each keep their own
        swallow_down(&mut list, esc, true, false);
        swallow_down(&mut list, f8, true, false);
        assert!(swallow_up(&mut list, f8) && swallow_up(&mut list, esc));
    }

    // Key catch events: (vk, scan, extended)
    const LWIN: (u16, u16, bool) = (0x5B, 0x5B, true);
    const LALT: (u16, u16, bool) = (0xA4, 0x38, false);
    const LCTRL: (u16, u16, bool) = (0xA2, 0x1D, false);
    const LSHIFT: (u16, u16, bool) = (0xA0, 0x2A, false);
    const KEY_V: (u16, u16, bool) = (0x56, 0x2F, false);
    const SPACE: (u16, u16, bool) = (0x20, 0x39, false);
    const ESC: (u16, u16, bool) = (0x1B, 0x01, false);

    fn catch(c: &mut KeyCatch, (vk, scan, ext): (u16, u16, bool), down: bool, outside: u8) -> CatchOut {
        c.feed(vk, scan, ext, down, false, outside)
    }

    fn out(swallow: bool, say: Option<Say>) -> CatchOut {
        CatchOut { swallow, say }
    }

    #[test]
    fn key_catch_takes_win_v() {
        let mut c = KeyCatch::default();
        assert_eq!(catch(&mut c, LWIN, true, 0), out(true, Some(Say::Mods(CATCH_WIN))));
        assert_eq!(catch(&mut c, KEY_V, true, 0), out(true, Some(Say::Key(CATCH_WIN, "v"))));
        assert_eq!(catch(&mut c, KEY_V, false, 0), out(true, None));
        assert_eq!(catch(&mut c, LWIN, false, 0), out(true, Some(Say::Mods(0))));
        assert_eq!(catch_mod_names(CATCH_WIN), ["Win"]);
        assert_eq!(catch_mod_names(CATCH_WIN | CATCH_CTRL | CATCH_SHIFT | CATCH_ALT), ["Ctrl", "Alt", "Shift", "Win"], "the page's order");
        assert!(catch_mod_names(0).is_empty());
    }

    #[test]
    fn key_catch_takes_alt_space() {
        let mut c = KeyCatch::default();
        assert_eq!(catch(&mut c, LALT, true, 0), out(true, Some(Say::Mods(CATCH_ALT))));
        assert_eq!(catch(&mut c, SPACE, true, 0), out(true, Some(Say::Key(CATCH_ALT, "Space"))));
        assert_eq!(catch(&mut c, LALT, false, 0), out(true, Some(Say::Mods(0))), "Alt up first");
        assert_eq!(catch(&mut c, SPACE, false, 0), out(true, None));
        // Right Alt and right Ctrl are the same modifiers
        assert_eq!(catch(&mut c, (0xA5, 0x38, true), true, 0), out(true, Some(Say::Mods(CATCH_ALT))));
        assert_eq!(catch(&mut c, (0xA3, 0x1D, true), true, 0), out(true, Some(Say::Mods(CATCH_ALT | CATCH_CTRL))));
    }

    #[test]
    fn key_catch_passes_ups_it_never_swallowed() {
        let mut c = KeyCatch::default();
        // N19: a key held before the catch began, or whose down passed, comes up where it went down
        assert_eq!(catch(&mut c, KEY_V, false, 0), out(false, None));
        assert_eq!(catch(&mut c, LWIN, false, 0), out(false, None));
        assert_eq!(catch(&mut c, ESC, true, 0), out(false, None));
        assert_eq!(catch(&mut c, ESC, false, 0), out(false, None));
        // Windows already has it down (its press reached the app): its repeats pass, and so does its up
        assert_eq!(c.feed(KEY_V.0, KEY_V.1, false, true, true, 0), out(false, None));
        assert_eq!(catch(&mut c, KEY_V, false, 0), out(false, None));
    }

    #[test]
    fn key_catch_repeats_say_nothing() {
        let mut c = KeyCatch::default();
        catch(&mut c, LWIN, true, 0);
        assert_eq!(catch(&mut c, LWIN, true, 0), out(true, None));
        catch(&mut c, KEY_V, true, 0);
        assert_eq!(catch(&mut c, KEY_V, true, 0), out(true, None));
        assert_eq!(catch(&mut c, KEY_V, false, 0), out(true, None));
        // Pressed again after its up: a new key
        assert_eq!(catch(&mut c, KEY_V, true, 0), out(true, Some(Say::Key(CATCH_WIN, "v"))));
    }

    #[test]
    fn key_catch_leaves_esc_alone_to_the_page() {
        let mut c = KeyCatch::default();
        assert_eq!(catch(&mut c, ESC, true, 0), out(false, None));
        assert_eq!(catch(&mut c, ESC, false, 0), out(false, None));
        assert_eq!(catch(&mut c, LCTRL, true, 0), out(true, Some(Say::Mods(CATCH_CTRL))));
        assert_eq!(catch(&mut c, ESC, true, 0), out(true, Some(Say::Key(CATCH_CTRL, "Esc"))), "Ctrl+Esc is caught");
        assert_eq!(catch(&mut c, LCTRL, false, 0), out(true, Some(Say::Mods(0))));
        assert_eq!(catch(&mut c, ESC, false, 0), out(true, None), "its up too");
        // A modifier held from before counts
        assert_eq!(catch(&mut c, ESC, true, CATCH_SHIFT), out(true, Some(Say::Key(CATCH_SHIFT, "Esc"))));
    }

    #[test]
    fn key_catch_counts_outside_modifiers() {
        let mut c = KeyCatch::default();
        // Ctrl held before the catch began: Windows has it, it's reported with what the catch swallows
        assert_eq!(c.feed(LCTRL.0, LCTRL.1, false, true, true, CATCH_CTRL), out(false, Some(Say::Mods(CATCH_CTRL))), "its repeat passes");
        assert_eq!(catch(&mut c, LSHIFT, true, CATCH_CTRL), out(true, Some(Say::Mods(CATCH_CTRL | CATCH_SHIFT))));
        assert_eq!(catch(&mut c, (0x4B, 0x25, false), true, CATCH_CTRL), out(true, Some(Say::Key(CATCH_CTRL | CATCH_SHIFT, "k"))));
        assert_eq!(catch(&mut c, LSHIFT, false, CATCH_CTRL), out(true, Some(Say::Mods(CATCH_CTRL))));
        // Its up passes; Windows still shows it down during the event
        assert_eq!(catch(&mut c, LCTRL, false, CATCH_CTRL), out(false, Some(Say::Mods(0))));
        // A key with only outside modifiers
        let mut c = KeyCatch::default();
        assert_eq!(catch(&mut c, KEY_V, true, CATCH_WIN), out(true, Some(Say::Key(CATCH_WIN, "v"))));
        assert_eq!(catch(&mut c, LWIN, false, CATCH_WIN), out(false, Some(Say::Mods(0))));
    }

    #[test]
    fn key_catch_says_bad_for_keys_without_a_name() {
        let mut c = KeyCatch::default();
        catch(&mut c, LCTRL, true, 0);
        assert_eq!(catch(&mut c, (0xB3, 0x22, true), true, 0), out(true, Some(Say::Bad(CATCH_CTRL))), "Play/Pause");
        assert_eq!(catch(&mut c, (0x5D, 0x5D, true), true, 0), out(true, Some(Say::Bad(CATCH_CTRL))), "Menu");
        assert_eq!(catch(&mut c, (0xB3, 0x22, true), false, 0), out(true, None));
        // the key left of 1 (^ on a German keyboard, ` on a US one) by its scan code
        assert_eq!(catch(&mut c, (0xC0, 0x29, false), true, 0), out(true, Some(Say::Key(CATCH_CTRL, "sc029"))));
    }

    #[test]
    fn key_catch_names_the_pages_keys() {
        // (vk, scan, extended, name): every key in controls.js codeToKey's vocabulary
        let mut keys: Vec<(u16, u16, bool, String)> = Vec::new();
        for (row, first) in [("1234567890", 0x02u16), ("qwertyuiop", 0x10), ("asdfghjkl", 0x1E), ("zxcvbnm", 0x2C)] {
            for (i, ch) in row.chars().enumerate() {
                keys.push((ch.to_ascii_uppercase() as u16, first + i as u16, false, ch.to_string()));
            }
        }
        for n in 1..=24u16 {
            let scan = match n {
                1..=10 => 0x3A + n,
                11 | 12 => 0x4C + n,
                _ => 0x57 + n,
            };
            keys.push((0x6F + n, scan, false, format!("F{n}")));
        }
        let named: [(u16, u16, bool, &str); 48] = [
            (0x60, 0x52, false, "Numpad0"),
            (0x61, 0x4F, false, "Numpad1"),
            (0x62, 0x50, false, "Numpad2"),
            (0x63, 0x51, false, "Numpad3"),
            (0x64, 0x4B, false, "Numpad4"),
            (0x65, 0x4C, false, "Numpad5"),
            (0x66, 0x4D, false, "Numpad6"),
            (0x67, 0x47, false, "Numpad7"),
            (0x68, 0x48, false, "Numpad8"),
            (0x69, 0x49, false, "Numpad9"),
            (0x6B, 0x4E, false, "NumpadAdd"),
            (0x6D, 0x4A, false, "NumpadSub"),
            (0x6A, 0x37, false, "NumpadMult"),
            (0x6F, 0x35, true, "NumpadDiv"),
            (0x6E, 0x53, false, "NumpadDot"),
            (0x0D, 0x1C, true, "NumpadEnter"),
            (0x20, 0x39, false, "Space"),
            (0x0D, 0x1C, false, "Enter"),
            (0x09, 0x0F, false, "Tab"),
            (0x08, 0x0E, false, "Backspace"),
            (0x2E, 0x53, true, "Delete"),
            (0x2D, 0x52, true, "Insert"),
            (0x24, 0x47, true, "Home"),
            (0x23, 0x4F, true, "End"),
            (0x21, 0x49, true, "PgUp"),
            (0x22, 0x51, true, "PgDn"),
            (0x25, 0x4B, true, "Left"),
            (0x27, 0x4D, true, "Right"),
            (0x26, 0x48, true, "Up"),
            (0x28, 0x50, true, "Down"),
            // the symbol keys by scan code (US vks; on a German keyboard 0x29 is ^, 0x56 <)
            (0xBD, 0x0C, false, "sc00C"),
            (0xBB, 0x0D, false, "sc00D"),
            (0xBC, 0x33, false, "sc033"),
            (0xBE, 0x34, false, "sc034"),
            (0xBF, 0x35, false, "sc035"),
            (0xBA, 0x27, false, "sc027"),
            (0xDE, 0x28, false, "sc028"),
            (0xDB, 0x1A, false, "sc01A"),
            (0xDD, 0x1B, false, "sc01B"),
            (0xDC, 0x2B, false, "sc02B"),
            (0xC0, 0x29, false, "sc029"),
            (0xE2, 0x56, false, "sc056"),
            (0x2C, 0x37, true, "PrintScreen"),
            (0x13, 0x45, false, "Pause"),
            (0x91, 0x46, false, "ScrollLock"),
            (0x1B, 0x01, false, "Esc"),
            // Numpad keys with NumLock off are still the numpad's (the DOM's code is physical too)
            (0x24, 0x47, false, "Numpad7"),
            (0x2E, 0x53, false, "NumpadDot"),
        ];
        keys.extend(named.iter().map(|&(vk, scan, ext, name)| (vk, scan, ext, name.to_string())));
        for (vk, scan, ext, name) in &keys {
            assert_eq!(catch_key_name(*vk, *scan, *ext), Some(name.as_str()), "vk {vk:#x} scan {scan:#x} ext {ext}");
        }
        let mut names: Vec<&str> = keys.iter().map(|k| k.3.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 26 + 10 + 24 + 16 + 30, "the whole vocabulary");
        // Every symbol key, whatever vk the layout gives it (German: Ö is VK_OEM_3, ^ VK_OEM_5)
        for (scan, name, _, _) in SYMBOL_KEYS {
            assert_eq!(catch_key_name(0xC0, scan, false), Some(name));
            assert_eq!(name, format!("sc{scan:03X}"));
        }
        assert_eq!(catch_key_name(0xDC, 0x29, false), Some("sc029"), "^");
        // Look-alikes told apart by the extended flag
        assert_eq!(catch_key_name(0x0D, 0x1C, true), Some("NumpadEnter"));
        assert_eq!(catch_key_name(0x0D, 0x1C, false), Some("Enter"));
        assert_eq!(catch_key_name(0x6F, 0x35, true), Some("NumpadDiv"));
        assert_eq!(catch_key_name(0xBF, 0x35, false), Some("sc035"));
        assert_eq!(catch_key_name(0x2C, 0x37, true), Some("PrintScreen"));
        assert_eq!(catch_key_name(0x6A, 0x37, false), Some("NumpadMult"));
        assert_eq!(catch_key_name(0x2C, 0x54, false), Some("PrintScreen"), "Alt+PrintScreen sends SysRq's scan code");
        // Keys the recorder can't use
        assert_eq!(catch_key_name(0x90, 0x45, true), None, "NumLock");
        assert_eq!(catch_key_name(0x5D, 0x5D, true), None, "Menu");
        assert_eq!(catch_key_name(0xB3, 0x22, true), None, "Play/Pause, not g");
        assert_eq!(catch_key_name(0x03, 0x46, true), None, "Ctrl+Pause");
    }

    // Hotkeys and Press keys strings recorded before the symbol keys were named by scan code (store.rs migrate_keys;
    // the page's scHotkey / scSend judge the same cases)
    #[test]
    fn old_symbol_keys_take_their_scan_codes() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/symbol-keys.json")).unwrap();
        for (kind, f) in [("hotkeys", sc_hotkey as fn(&str) -> Option<String>), ("send", sc_send)] {
            let cases = v[kind].as_array().unwrap();
            assert!(cases.len() >= 8, "{kind}");
            for c in cases {
                let (from, to) = (c[0].as_str().unwrap(), c[1].as_str().unwrap());
                assert_eq!(f(from).unwrap_or_else(|| from.to_string()), to, "{kind} {from:?}");
            }
        }
    }

    #[test]
    fn missed_ups_need_the_grace() {
        let (alt, zero, f8) = (0xA4u16, 0x30u16, 0x77u16);
        let (mut since, mut phys, mut os) = ([0u64; 256], [false; 256], [false; 256]);
        phys[alt as usize] = true;
        phys[zero as usize] = true;
        // Alt+0 held: Alt reached Windows, the swallowed 0 never did
        os[alt as usize] = true;
        assert!(missed_ups(&mut since, &phys, &os, &[zero], 0, 150).is_empty());
        // Our Send lets Alt go for a moment: not missed
        os[alt as usize] = false;
        assert!(missed_ups(&mut since, &phys, &os, &[zero], 10, 150).is_empty());
        os[alt as usize] = true;
        assert!(missed_ups(&mut since, &phys, &os, &[zero], 20, 150).is_empty());
        assert_eq!(since[alt as usize], 0, "seen down again: the count starts over");
        // Released behind Win+Shift+S's overlay: Windows let Alt go, the hook didn't see it
        os[alt as usize] = false;
        assert!(missed_ups(&mut since, &phys, &os, &[zero], 30, 150).is_empty());
        assert!(missed_ups(&mut since, &phys, &os, &[zero], 100, 150).is_empty());
        assert_eq!(missed_ups(&mut since, &phys, &os, &[zero], 180, 150), [alt]);
        // A key the hook swallowed is never missed (Windows never had it), a key the hook has up never is
        phys[alt as usize] = false;
        phys[f8 as usize] = false;
        assert!(missed_ups(&mut since, &phys, &os, &[zero], 400, 150).is_empty());
        assert!(missed_ups(&mut since, &phys, &os, &[zero], 900, 150).is_empty());
    }

    // A pen button or touch hold is down only as the hook saw it (Windows never has it down): no safety net takes it up,
    // calls it stuck or missed, and its hold ends on its up
    #[test]
    fn pen_and_touch_keys_end_only_on_their_up() {
        let (mut since, mut phys, os, none) = ([0u64; 256], [false; 256], [false; 256], [false; 256]);
        phys[PEN_BUTTON as usize] = true;
        phys[TOUCH_HOLD as usize] = true;
        for now in [0, 200, 60_000] {
            assert!(missed_ups(&mut since, &phys, &os, &[], now, 150).is_empty(), "passed (~PenButton), not swallowed");
            assert!(missed_downs(&mut since, &phys, &os, &none, false, now, 150).is_empty());
        }
        assert!(stuck_keys(&os, &phys, &none, false, false).is_empty());
        let held = HoldSeen { user: true, ms: 5_000, ..Default::default() };
        assert_eq!(hold_state(&held), Hold::Held, "no OS state is no lost hold");
        assert_eq!(hold_state(&HoldSeen { user: false, ..held }), Hold::Up);
        assert!([PEN_BUTTON, TOUCH_HOLD, PEN_BUTTON2, PEN_ERASER].into_iter().all(pointer_key) && !pointer_key(2) && !pointer_key(0x10));
    }

    // mouse_proc's pairing for a finger's right button: the down picks the key, the up follows the down (N19); one that
    // passes holds the right button down too, as Windows does
    #[test]
    fn pointer_keys_pair_down_and_up() {
        // (bound at the down, bound at the up, swallowed) → (down's key, up's key, up swallowed, right button between)
        let cases = [
            (true, false, true, TOUCH_HOLD, TOUCH_HOLD, true, false), // a hotkey removed mid-press: the up is still its
            (false, true, false, 2, 2, false, true),                  // one added mid-press: the right button's up
            (true, true, false, TOUCH_HOLD, TOUCH_HOLD, false, true), // ~TouchHold, a stays-out app, paused
            (true, true, true, TOUCH_HOLD, TOUCH_HOLD, true, false),
        ];
        for (at_down, at_up, swallow, down_key, up_key, up_swallowed, right) in cases {
            let (mut phys, mut list) = ([false; 256], Vec::new());
            let key = pointer_button(TOUCH_HOLD, false, at_down, phys[TOUCH_HOLD as usize]);
            phys[key as usize] = true;
            swallow_down(&mut list, key, swallow, false);
            if let Some(down) = pointer_right(false, swallow).filter(|_| key != 2) {
                phys[2] = down;
            }
            assert_eq!((key, phys[2]), (down_key, right), "{at_down} {at_up} {swallow}");
            let up = pointer_button(TOUCH_HOLD, true, at_up, phys[TOUCH_HOLD as usize]);
            phys[up as usize] = false;
            let eaten = swallow_up(&mut list, up);
            if let Some(down) = pointer_right(true, eaten).filter(|_| up != 2) {
                phys[2] = down;
            }
            assert_eq!((up, eaten, phys[2], phys[TOUCH_HOLD as usize]), (up_key, up_swallowed, false, false), "{at_down} {at_up} {swallow}");
        }
    }

    // dwExtraInfo as the hook saw a pen's and a finger's input (core/pointer_probe.rs): the low 7 bits count, 0x80 is a finger
    #[test]
    fn pointer_sources_from_their_signature() {
        for pen in [0xFF51_570D, 0xFF51_5710, 0xFF51_5713] {
            assert_eq!(pointer_source(pen), Pointer::Pen, "{pen:#x}");
        }
        for finger in [0xFF51_578C, 0xFF51_578F, 0xFF51_5792, 0xFF51_5795] {
            assert_eq!(pointer_source(finger), Pointer::Touch, "{finger:#x}");
        }
        for mouse in [0, 0x524F_4E44, 0xFF51_5600, 0x0051_5780] {
            assert_eq!(pointer_source(mouse), Pointer::Mouse, "{mouse:#x}");
        }
        assert_eq!(pointer_source(0xFFFF_FFFF_FF51_5713), Pointer::Pen, "only the low 32 bits");
    }

    // A pen report's usages (page 0x0D) as HidP_GetUsages lists them: In Range 0x32, Tip 0x42, Barrel 0x44, Eraser 0x45,
    // Invert 0x3C, Secondary Barrel 0x5A. (A Huion's upper button is an Eraser without Invert, a Wacom's a 0x5A.)
    #[test]
    fn pen_buttons_from_the_digitizer_usages() {
        let keys = |u: &[u16]| pen_state(u).keys;
        assert_eq!(keys(&[0x32]), [false; 3], "hovering");
        assert_eq!(keys(&[0x32, 0x44]), [true, false, false], "the barrel: pen button 1");
        assert_eq!(keys(&[0x32, 0x45]), [false, true, false], "an eraser without invert: pen button 2");
        assert_eq!(keys(&[0x32, 0x5A]), [false, true, false], "a secondary barrel: pen button 2");
        assert_eq!(keys(&[0x32, 0x3C]), [false; 3], "flipped, hovering");
        assert_eq!(keys(&[0x32, 0x3C, 0x45]), [false, false, true], "flipped, the eraser down");
        assert_eq!(keys(&[0x32, 0x42, 0x44, 0x5A]), [true, true, false], "both buttons with the tip down");
        assert!(pen_state(&[0x32, 0x42]).tip && !pen_state(&[0x32, 0x45]).tip);
        assert_eq!(keys(&[]), [false; 3], "out of range");
    }

    // Two pens or tablets: a key goes down with the first device that presses it and up with the last that lets go;
    // one device's report never ends another's press
    #[test]
    fn several_pens_keep_their_own_buttons() {
        let st = |b1: bool, b2: bool, tip: bool| PenState { keys: [b1, b2, false], tip };
        let mut pens = Vec::new();
        assert_eq!(pen_edges(&mut pens, 1, st(true, false, false)), (vec![(PEN_BUTTON, true)], false));
        assert_eq!(pen_edges(&mut pens, 1, st(true, false, false)), (vec![], false), "the same report again");
        assert_eq!(pen_edges(&mut pens, 2, st(true, true, false)), (vec![(PEN_BUTTON2, true)], false), "pen button 1 is down already");
        assert_eq!(pen_edges(&mut pens, 2, st(false, false, true)), (vec![(PEN_BUTTON2, false)], true), "device 1 still holds button 1");
        assert_eq!(pen_edges(&mut pens, 1, st(false, false, false)), (vec![(PEN_BUTTON, false)], false));
        assert_eq!(pen_edges(&mut pens, 2, st(false, false, true)), (vec![], false), "the tip stays down: no new tip");
        assert_eq!(pens.len(), 2);
    }

    // The clicks Windows makes from a pen button Rondell took are swallowed: every one while it's held, then the late
    // one (an eraser's contact, ~300 ms after the release) within PEN_LATE; a tip going down first makes the next click
    // a real tap's. A press that isn't Rondell's (passed: ~PenButton2, an app it stays out of) swallows nothing.
    #[test]
    fn a_pen_buttons_clicks_are_swallowed_but_never_a_tap() {
        let mut c = PenClicks::default();
        assert!(!c.click(0), "a tip's tap with no pen key");
        c.key(PEN_BUTTON2, true, true, 1000);
        assert!(c.click(1100) && c.click(1150), "while held");
        c.key(PEN_BUTTON2, false, true, 1200);
        assert!(c.click(1500), "the late click after the release");
        assert!(!c.click(1550), "only one");
        c.key(PEN_BUTTON2, true, true, 2000);
        c.key(PEN_BUTTON2, false, true, 2100);
        assert!(!c.click(2100 + PEN_LATE + 1), "too late: a tap's");
        c.key(PEN_ERASER, true, true, 3000);
        c.key(PEN_ERASER, false, true, 3100);
        c.tip_down();
        assert!(!c.click(3200), "the tip went down after the release: its tap");
        c.key(PEN_BUTTON, true, true, 4000);
        c.tip_down();
        assert!(c.click(4100), "the barrel held with the tip down: its right click");
        c.key(PEN_BUTTON, false, true, 4200);
        c.key(PEN_BUTTON2, true, false, 5000);
        c.key(PEN_BUTTON2, false, false, 5100);
        assert!(!c.click(5000) && !c.click(5200), "not Rondell's press");
        c.key(PEN_BUTTON, true, true, 6000);
        c.key(PEN_BUTTON2, true, true, 6000);
        c.key(PEN_BUTTON, false, true, 6100);
        assert!(c.click(6150), "one still held");
        c.key(PEN_BUTTON2, false, true, 6200);
        c.tip_down();
        assert!(!c.click(6300), "a release then a tip in one report: the tip's tap (on_pen_input applies the tip last)");
    }

    #[test]
    fn missed_downs_need_the_grace() {
        let (alt, zero, shift) = (0xA4usize, 0x30usize, 0xA0usize);
        let none = [false; 256];
        let (mut since, mut phys, mut os) = ([0u64; 256], [false; 256], [false; 256]);
        // Alt+0 down in Windows while the keyboard hook isn't called: a moment is our Send's, the grace a dead hook's
        os[alt] = true;
        os[zero] = true;
        assert!(missed_downs(&mut since, &phys, &os, &none, false, 0, 150).is_empty());
        assert!(missed_downs(&mut since, &phys, &os, &none, false, 100, 150).is_empty());
        assert_eq!(missed_downs(&mut since, &phys, &os, &none, false, 250, 150), [zero as u16, alt as u16]);
        // Told once while they stay down
        assert!(missed_downs(&mut since, &phys, &os, &none, false, 500, 150).is_empty());
        // Up again (or seen by the hook): the count starts over
        os[alt] = false;
        phys[zero] = true;
        assert!(missed_downs(&mut since, &phys, &os, &none, false, 750, 150).is_empty());
        assert_eq!((since[alt], since[zero]), (0, 0));
        os[alt] = true;
        assert!(missed_downs(&mut since, &phys, &os, &none, false, 1000, 150).is_empty());
        assert_eq!(missed_downs(&mut since, &phys, &os, &none, false, 1250, 150), [alt as u16]);
        // A plain Shift the hook saw holds both sides; Windows' either-side Shift never counts
        let (mut since, mut phys, mut os) = ([0u64; 256], [false; 256], [false; 256]);
        os[shift] = true;
        os[0x10] = true;
        phys[0x10] = true;
        assert!(missed_downs(&mut since, &phys, &os, &none, false, 0, 150).is_empty());
        assert!(missed_downs(&mut since, &phys, &os, &none, false, 500, 150).is_empty());
        phys[0x10] = false;
        assert!(missed_downs(&mut since, &phys, &os, &none, false, 600, 150).is_empty());
        assert_eq!(missed_downs(&mut since, &phys, &os, &none, false, 800, 150), [shift as u16]);
        // Mouse buttons and keys a keys step holds on purpose ({Shift down}) never count
        let (mut since, mut os, mut ours) = ([0u64; 256], [false; 256], [false; 256]);
        for vk in [1, 2, 4, 5, 6, shift] {
            os[vk] = true;
        }
        ours[shift] = true;
        assert!(missed_downs(&mut since, &none, &os, &ours, false, 0, 150).is_empty());
        assert!(missed_downs(&mut since, &none, &os, &ours, false, 500, 150).is_empty());
        // StickyKeys on: a latched modifier (Win, Ctrl) is down in Windows only; other keys still count
        let (mut since, mut os) = ([0u64; 256], [false; 256]);
        for vk in [0x5B, 0xA2, 0x41] {
            os[vk] = true;
        }
        assert!(missed_downs(&mut since, &none, &os, &none, true, 0, 150).is_empty());
        assert_eq!(missed_downs(&mut since, &none, &os, &none, true, 250, 150), [0x41]);
        let mut since = [0u64; 256];
        assert!(missed_downs(&mut since, &none, &os, &none, false, 0, 150).is_empty());
        assert_eq!(missed_downs(&mut since, &none, &os, &none, false, 250, 150), [0x41, 0x5B, 0xA2]);
    }

    #[test]
    fn raw_keys_name_their_side() {
        assert_eq!((raw_vk(0x10, 0x2A, false), raw_vk(0x10, 0x36, false)), (0xA0, 0xA1));
        assert_eq!((raw_vk(0x11, 0x1D, false), raw_vk(0x11, 0x1D, true)), (0xA2, 0xA3));
        assert_eq!((raw_vk(0x12, 0x38, false), raw_vk(0x12, 0x38, true)), (0xA4, 0xA5));
        assert_eq!((raw_vk(0x30, 0x0B, false), raw_vk(0x2E, 0x53, true)), (0x30, 0x2E));
    }

    #[test]
    fn a_key_event_counts_once() {
        let (hook, raw, w) = (false, true, 250);
        let mut e = KeyEdge::default();
        // The hook applies a down; raw input's copy of it is skipped, once
        assert!(key_edge(&mut e, false, hook, 1000, w, true));
        assert!(!key_edge(&mut e, false, raw, 1003, w, true));
        // Key-repeats both deliver: each pairs with its own copy
        assert!(key_edge(&mut e, false, hook, 1033, w, true));
        assert!(!key_edge(&mut e, false, raw, 1034, w, true));
        // The hook isn't called any more (our window has the focus): raw input's events count
        assert!(key_edge(&mut e, false, raw, 1066, w, true));
        assert!(key_edge(&mut e, true, raw, 1100, w, true));
        // … and the other way round: the hook's late copy is skipped
        assert!(!key_edge(&mut e, true, hook, 1105, w, true));
        // Out of the window, or the other direction: another event
        let mut e = KeyEdge::default();
        assert!(key_edge(&mut e, false, hook, 0, w, true));
        assert!(key_edge(&mut e, false, raw, 400, w, true));
        let mut e = KeyEdge::default();
        assert!(key_edge(&mut e, false, hook, 0, w, true));
        assert!(key_edge(&mut e, true, raw, 10, w, true));
        // Raw input not in charge (another program has the focus): never applied, but it still meets the hook's event
        let mut e = KeyEdge::default();
        assert!(!key_edge(&mut e, false, raw, 0, w, false));
        assert!(key_edge(&mut e, false, hook, 5, w, true));
        assert!(!key_edge(&mut e, false, raw, 6, w, false));
        assert!(!key_edge(&mut e, false, raw, 40, w, false));
        assert!(key_edge(&mut e, false, hook, 60, w, true), "the hook's next repeat counts");
        // GetTickCount wraps
        let mut e = KeyEdge::default();
        assert!(key_edge(&mut e, false, hook, u32::MAX - 2, w, true));
        assert!(!key_edge(&mut e, false, raw, 3, w, true));
    }

    #[test]
    fn a_called_hook_stays_in_charge() {
        let (hook, raw, w) = (false, true, 250);
        // A stalled tap over our window: the hook's down and up run before the queued raw down and up
        let mut e = KeyEdge::default();
        let mut hook_last = 0;
        for (up, t) in [(false, 100), (true, 110)] {
            hook_last = t;
            assert!(key_edge(&mut e, up, hook, t, w, true));
        }
        assert!(!key_edge(&mut e, false, raw, 100, w, raw_applies(true, hook_last, 100)), "no ghost down after the up");
        assert!(!key_edge(&mut e, true, raw, 110, w, raw_applies(true, hook_last, 110)));
        // The hook isn't called (our window has the keyboard): raw input applies, only while in charge
        assert!(raw_applies(true, 110, 5000) && !raw_applies(false, 110, 5000));
        assert!(key_edge(&mut e, false, raw, 5000, w, raw_applies(true, 110, 5000)));
        // Called in the same tick: the hook's
        assert!(!raw_applies(true, 5000, 5000));
        assert!(raw_applies(true, u32::MAX - 5, 10), "GetTickCount wraps");
    }

    #[test]
    fn our_windows_drop_only_the_held_trigger() {
        // Alt+0 held: its 0 is dropped, any other key and a 0 with nothing held still type
        assert!(chord_key(0x30, 0x30));
        assert!(!chord_key(0x30, 0x31) && !chord_key(0x30, 0xA4), "another key, or the hold's Alt");
        assert!(!chord_key(0, 0x30), "nothing held");
        // Alt+Numpad0: the bar sees the text "0"; the main row's 0 held isn't a numpad key
        assert!(chord_key(0x60, 0x60) && chord_key(0x60, 0x30));
        assert!(!chord_key(0x30, 0x60) && !chord_key(0x61, 0x30));
        assert!(chord_key(0x4F, 0x4F), "Alt+O");
    }

    #[test]
    fn hold_ends_up_or_lost() {
        let held = HoldSeen { user: true, ..Default::default() };
        assert_eq!(hold_state(&held), Hold::Held);
        assert_eq!(hold_state(&HoldSeen { user: false, ..held }), Hold::Up);
        // Windows alone holds it: up once the grace is over (an Alt left down by nobody keeps no ring open)
        assert_eq!(hold_state(&HoldSeen { user: false, os_ms: Some(100), ..held }), Hold::Held);
        assert_eq!(hold_state(&HoldSeen { user: false, os_ms: Some(OS_ONLY_GRACE), ..held }), Hold::Up);
        // The hook missed an up: its "held" is stale, no choice
        assert_eq!(hold_state(&HoldSeen { missed: true, ..held }), Hold::Lost);
        assert_eq!(hold_state(&HoldSeen { missed: true, user: false, ..held }), Hold::Lost);
        // Another program in front, no window in front for a while (UAC, the lock screen), a minute: no choice
        assert_eq!(hold_state(&HoldSeen { away: true, ..held }), Hold::Lost);
        assert_eq!(hold_state(&HoldSeen { no_window_ms: 100, ..held }), Hold::Held);
        assert_eq!(hold_state(&HoldSeen { no_window_ms: NO_FOREGROUND_GRACE, ..held }), Hold::Lost);
        assert_eq!(hold_state(&HoldSeen { ms: HOLD_GIVE_UP + 1, ..held }), Hold::Lost);
        // Let go as the foreground changed: a release, as before
        assert_eq!(hold_state(&HoldSeen { user: false, away: true, ..held }), Hold::Up);
    }

    #[test]
    fn full_screen_is_a_borderless_window_over_its_monitor_or_the_shells_word() {
        let mon = (0, 0, 1920, 1080);
        assert!(!full_screen(true, false, true, false, mon, mon), "our own window never");
        assert!(!full_screen(false, true, true, false, mon, mon), "the desktop never");
        assert!(full_screen(false, false, true, true, mon, mon), "the shell says so, covering");
        assert!(!full_screen(false, false, true, true, (100, 100, 800, 600), mon), "the shell's word alone: stale after Esc");
        assert!(full_screen(false, false, false, false, mon, mon), "borderless, covering");
        assert!(!full_screen(false, false, false, true, mon, mon), "captioned: maximized under an auto-hidden taskbar");
        assert!(!full_screen(false, false, false, false, (0, 0, 1920, 1040), mon), "borderless, smaller");
        let second = (1920, -200, 4480, 1240);
        assert!(full_screen(false, false, false, false, second, second), "borderless over a second monitor");
        assert!(!full_screen(false, false, false, false, mon, second), "covering another monitor's spot");
        assert!(full_screen(false, false, false, false, (-8, -8, 1928, 1088), mon), "larger than its monitor");
    }

    #[test]
    fn stuck_keys_are_down_with_nobody_holding_them() {
        let (mut os, mut phys) = ([false; 256], [false; 256]);
        for vk in [0x1B, 0x10, 0xA0, 0x41, 1, 5] {
            os[vk] = true;
        }
        phys[0x41] = true; // the user holds A
        phys[0xA0] = true; // and left Shift (VK_SHIFT is the hook's VK_LSHIFT)
        let none = [false; 256];
        assert_eq!(stuck_keys(&os, &phys, &none, false, false), [1, 5, 0x1B]);
        phys[1] = true;
        assert_eq!(stuck_keys(&os, &phys, &none, false, false), [5, 0x1B]);
        // Swapped buttons: the physical left is the hook's right
        assert_eq!(stuck_keys(&os, &phys, &none, true, false), [1, 5, 0x1B]);
        phys[2] = true;
        assert_eq!(stuck_keys(&os, &phys, &none, true, false), [5, 0x1B]);
        assert!(stuck_keys(&none, &phys, &none, false, false).is_empty());
        assert_eq!((os_button(1, true), os_button(2, true), os_button(1, false), os_button(5, true)), (2, 1, 1, 5));
        // Held on purpose by a keys step ({Esc down}, {XButton1 down}): stays down
        let mut ours = [false; 256];
        ours[0x1B] = true;
        ours[5] = true;
        assert!(stuck_keys(&os, &phys, &ours, true, false).is_empty());
        // Another program sends a plain Ctrl (the hook's 0x11): both Ctrl keys are held
        let (mut os, mut phys) = ([false; 256], [false; 256]);
        os[0xA2] = true;
        os[0xA5] = true;
        phys[0x11] = true;
        assert_eq!(stuck_keys(&os, &phys, &none, false, false), [0xA5]);
        phys[0x12] = true;
        assert!(stuck_keys(&os, &phys, &none, false, false).is_empty());
        // StickyKeys on: a modifier may be latched, so it's left alone; other keys aren't
        os[0x5B] = true;
        os[0x1B] = true;
        assert_eq!(stuck_keys(&os, &[false; 256], &none, false, true), [0x1B]);
        assert_eq!(stuck_keys(&os, &[false; 256], &none, false, false), [0x1B, 0x5B, 0xA2, 0xA5]);
    }

    #[test]
    fn action_paths_and_gaps() {
        // A straight run keeps its ends, a corner stays, 2 px of wobble goes
        let line: Vec<[i32; 3]> = (0..=10).map(|i| [i * 10, if i % 2 == 0 { 0 } else { 1 }, i * 16]).collect();
        assert_eq!(simplify_path(&line, 2.0), vec![[0, 0, 0], [100, 0, 160]]);
        let corner = [[0, 0, 0], [50, 0, 10], [100, 0, 20], [100, 50, 30], [100, 100, 40]];
        assert_eq!(simplify_path(&corner, 2.0), vec![[0, 0, 0], [100, 0, 20], [100, 100, 40]]);
        // A path that comes back keeps where it turned (the distance is to the segment, not the line)
        let back = [[0, 0, 0], [80, 0, 10], [20, 0, 20]];
        assert_eq!(simplify_path(&back, 2.0), back.to_vec());
        assert_eq!(simplify_path(&[[1, 1, 0]], 2.0), vec![[1, 1, 0]]);
        assert_eq!((action_gap(None, 500), action_gap(Some(100), 600), action_gap(Some(100), 60_000), action_gap(Some(600), 100)), (0, 500, GAP_MAX, 0));
        assert_eq!(action_gap(Some(u32::MAX - 9), 10), 20, "the tick count wrapped");
        assert_eq!(
            (replay_wait(1000.0, 2.0), replay_wait(1000.0, 3.0), replay_wait(50_000.0, 0.5)),
            (Duration::from_millis(500), Duration::from_millis(1000), Duration::from_millis(20_000))
        );
        assert!(double_click((1, 10, 10, 1000), (1, 12, 9, 1300), 500, (4, 4)));
        assert!(!double_click((1, 10, 10, 1000), (2, 10, 10, 1100), 500, (4, 4)), "another button");
        assert!(!double_click((1, 10, 10, 1000), (1, 10, 10, 1600), 500, (4, 4)), "too late");
        assert!(!double_click((1, 10, 10, 1000), (1, 13, 10, 1100), 500, (4, 4)), "too far");
    }

    #[test]
    fn typing_needs_a_known_focus() {
        let log = [(1000, Some(false)), (2000, Some(true)), (3000, Some(false)), (4000, None)];
        assert_eq!(focus_safe(&log, 1500, 1700, 400), None, "too soon to tell");
        assert_eq!(focus_safe(&log, 1500, 1900, 400), Some(true), "a plain field, and nothing moved soon after");
        assert_eq!(focus_safe(&log, 1700, 2200, 400), Some(false), "the focus went to a password field just after: it may have gone before the key");
        assert_eq!(focus_safe(&log, 2500, 9000, 400), Some(false), "typed into the password field");
        assert_eq!(focus_safe(&log, 3500, 9000, 400), Some(true));
        assert_eq!(focus_safe(&log, 3700, 9000, 400), Some(false), "the next field couldn't be told");
        assert_eq!(focus_safe(&log, 4500, 9000, 400), Some(false), "typed where it couldn't be told");
        assert_eq!(focus_safe(&[(1000, None)], 1500, 9000, 400), Some(false), "the focus at the start unknown, nothing heard since");
        assert_eq!(focus_safe(&[], 1500, 9000, 400), Some(false), "no focus heard at all");
        // Heard out of order (two threads), and across the tick count's wrap
        assert_eq!(focus_safe(&[(1000, Some(false)), (3000, Some(false)), (2000, Some(true))], 2500, 9000, 400), Some(false));
        assert_eq!(focus_safe(&[(u32::MAX - 100, Some(false))], 50, 900, 400), Some(true));
    }

    #[test]
    fn typing_kept_only_where_a_password_shows() {
        assert!(typing_kept(&["Notepad", "Notepad", "RichEditD2DPT"], false, Some(false)));
        assert!(!typing_kept(&["Notepad", "Notepad", "RichEditD2DPT"], false, Some(true)), "a password field");
        assert!(!typing_kept(&["Notepad", "Notepad", "RichEditD2DPT"], false, None), "couldn't be told");
        assert!(
            !typing_kept(&["CASCADIA_HOSTING_WINDOW_CLASS", "CASCADIA_HOSTING_WINDOW_CLASS"], true, Some(false)),
            "a terminal: a sudo prompt shows no password field"
        );
        assert!(!typing_kept(&["TscShellContainerClass", "TscShellContainerClass", "IHWindowClass"], false, Some(false)), "Remote Desktop");
        assert!(
            !typing_kept(&["WindowsForms10.Window.8.app.0.1", "WindowsForms10.Window.8.app.0.1", "IHWindowClass"], false, Some(false)),
            "another remote-session client: its focus window"
        );
        assert!(!typing_kept(&["VMUIFrame"], false, Some(false)), "VMware");
        assert!(!typing_kept(&[], false, Some(false)), "no window could be read");
    }

    #[test]
    fn a_gone_window_has_no_focus_to_read() {
        assert_eq!(focus_thread(4242), Some(4242));
        assert_eq!(focus_thread(0), None, "a closed terminal's key must not take the focus class of the app now in front");
    }

    #[test]
    fn action_keys() {
        assert_eq!(['a', '+', '{', 'é'].map(send_char).concat(), "a{+}{{}é");
        assert_eq!((send_char('#'), send_char('}')), ("{#}".to_string(), "{}}".to_string()));
        assert_eq!((send_key_name(0x0D).as_deref(), send_key_name(0x7B).as_deref(), send_key_name(0x41)), (Some("Enter"), Some("F12"), None));
        assert_eq!(
            (send_combo(true, false, false, false, "l"), send_combo(true, false, true, false, "t"), send_combo(false, true, false, false, "{F4}")),
            ("^l".into(), "^+t".into(), "!{F4}".into())
        );
        let keys: Vec<String> = ["h", "i", "{Backspace}", "{Backspace}", "{Backspace}", "{}}", "{}}", "^v", "{Enter}"].map(String::from).to_vec();
        assert_eq!(join_keys(&keys), "hi{Backspace 3}{} 2}^v{Enter}");
        assert_eq!((dead_mark('´'), dead_mark('¨'), dead_mark('x')), (Some('\u{301}'), Some('\u{308}'), None));
    }

    #[test]
    fn action_elements() {
        assert_eq!((role_name(50005), role_name(50040), role_name(49999), role_name(60000)), ("Hyperlink", "AppBar", "Custom", "Custom"));
        assert_eq!((role_id("Hyperlink"), role_id("Pane"), role_id("nope")), (Some(50005), Some(50033), None));
        assert!(passive_role("Text") && acting_role("Hyperlink") && !acting_role("Text"));
        assert!(findable_role("Hyperlink") && findable_role("Text") && !findable_role("Document") && !findable_role("Pane"));
        assert_eq!((role_word("Hyperlink"), role_word("CheckBox"), role_word("Button")), ("link".to_string(), "check box".to_string(), "button".to_string()));
        let p = |v: &[(&str, u32)]| v.iter().map(|(r, i)| (r.to_string(), *i)).collect::<Vec<_>>();
        let rec = p(&[("Pane", 0), ("Document", 0), ("List", 0), ("ListItem", 2), ("Hyperlink", 0)]);
        let same = rec.clone();
        let other_item = p(&[("Pane", 0), ("Document", 0), ("List", 0), ("ListItem", 5), ("Hyperlink", 0)]);
        let elsewhere = p(&[("Pane", 0), ("Group", 1), ("Hyperlink", 0)]);
        assert_eq!(path_likeness(&rec, &same), 5);
        assert!(path_likeness(&rec, &other_item) > path_likeness(&rec, &elsewhere));
        assert_eq!(path_likeness(&rec, &[]), 0);
        // The list is the nearest ancestor with two or more of the next step's role; none: the parent
        assert_eq!((list_level(&[1, 1, 2, 1]), list_level(&[2, 1, 1]), list_level(&[1, 1]), list_level(&[])), (2, 0, 1, 0));
    }

    #[test]
    fn action_positions() {
        assert_eq!(to_client((300, 260), (100, 60), 144), (133, 133));
        assert_eq!(from_client((133, 133), (100, 60), 144), (300, 260));
        assert_eq!((to_client((150, 70), (100, 60), 96), from_client((50, 10), (100, 60), 0)), ((50, 10), (150, 70)), "no DPI: 96");
        assert_eq!((action_speed(2.0), action_speed(3.0), action_speed(f64::NAN)), (2.0, 1.0, 1.0));
    }

    #[test]
    fn find_list_keys() {
        assert_eq!((list_move(0, 12, "up", 5), list_move(0, 12, "down", 5), list_move(11, 12, "down", 5)), (0, 1, 11));
        assert_eq!((list_move(3, 12, "pgdn", 5), list_move(9, 12, "pgdn", 5), list_move(3, 12, "pgup", 5)), (8, 11, 0));
        assert_eq!((list_move(4, 12, "home", 5), list_move(4, 12, "end", 5), list_move(4, 12, "x", 5)), (0, 11, 4));
        assert_eq!(
            (list_move(0, 0, "down", 5), list_move(0, 0, "end", 5), list_move(2, 3, "pgdn", 0)),
            (0, 0, 2),
            "nothing to move to; a page is a row at least"
        );
        // A row below the window scrolls up to its bottom, one above it down to its top, one inside stays
        assert_eq!((scroll_into(500.0, 50.0, 400.0, 0.0), scroll_into(100.0, 50.0, 400.0, 200.0), scroll_into(250.0, 50.0, 400.0, 0.0)), (150.0, 100.0, 0.0));
    }

    // The reranker's order for the first rows; the rest stay; a bad order changes nothing
    #[test]
    fn find_list_reranked() {
        let rows = ["a", "b", "c", "d", "e"];
        assert_eq!(reorder_head(&rows, &[2, 0, 1]), Some(vec!["c", "a", "b", "d", "e"]));
        assert_eq!(reorder_head(&rows, &[]), Some(rows.to_vec()));
        assert_eq!(reorder_head(&rows, &[1, 0, 4, 3, 2]), Some(vec!["b", "a", "e", "d", "c"]));
        for bad in [&[0, 0][..], &[0, 2], &[0, 1, 2, 3, 4, 5]] {
            assert_eq!(reorder_head(&rows, bad), None, "{bad:?}");
        }
    }

    // After a row act's menu or dialog, the window before the bar gets the foreground back from the overlay or nobody,
    // never from another window, and never while a bar or ring is up
    #[test]
    fn foreground_back_after_a_row_act() {
        assert!(front_back(Front::Overlay, false) && front_back(Front::Nobody, false));
        assert!(!front_back(Front::Other, false), "the user went there");
        assert!(!front_back(Front::Overlay, true) && !front_back(Front::Nobody, true), "the overlay's own");
        assert_eq!((Front::of(true, false, false), Front::of(false, true, true), Front::of(false, false, true)), (Front::Nobody, Front::Overlay, Front::Other));
        assert!(front_back(Front::of(false, false, false), false), "an invisible window: the menu helper's owner kept up");
    }

    // Find files' icons: sizes, what's kept under what, the files never asked for a thumbnail, and the pixels
    #[test]
    fn find_icons() {
        assert_eq!(
            (physical_px(32.0, 1.0), physical_px(32.0, 1.5), physical_px(24.0, 1.25), physical_px(32.0, 1.1), physical_px(24.0, 1.75)),
            (32, 48, 30, 36, 42)
        );
        // Each program its icon; every PDF the same one, whatever its name's case; a changed file is made again
        let key = |p: &str, t: u64| {
            let ext = p[p.rfind('.').unwrap() + 1..].to_lowercase();
            icon_key(p, &ext, t, 10, 48, icon_per_file(&ext))
        };
        assert_ne!(key(r"C:\a\one.exe", 1), key(r"C:\a\two.exe", 1));
        assert_eq!(key(r"C:\a\one.pdf", 1), key(r"C:\b\TWO.PDF", 2));
        assert_eq!(key(r"C:\a\One.exe", 1), key(r"c:\A\one.EXE", 1), "a path in any case");
        assert_ne!(key(r"C:\a\one.exe", 1), key(r"C:\a\one.exe", 2), "rewritten");
        assert_ne!(icon_key("a.jpg", "jpg", 1, 10, 48, true), icon_key("a.jpg", "jpg", 1, 10, 64, true), "another monitor's size");
        assert!(icon_per_file("exe") && icon_per_file("ico") && !icon_per_file("pdf"));
        for ext in ["lnk", "url", "scf", "website", "library-ms", "appref-ms", "msc", "theme", "themepack", "deskthemepack"] {
            assert!(!icon_per_file(ext) && points_elsewhere(ext), "{ext}");
        }
        assert!(!points_elsewhere("jpg") && !points_elsewhere("exe"));
        // Cloud, offline, network, linked and unreadable files get their type's icon only
        let local = Some(0x20);
        assert!(!icon_type_only(r"C:\Users\anna\a.jpg", local, false) && !icon_type_only(r"\\?\C:\a.jpg", local, false));
        for attrs in [Some(0x40_0020), Some(0x4_0000), Some(0x1000), None, Some(0x40_0420)] {
            assert!(icon_type_only(r"C:\Users\anna\OneDrive\a.jpg", attrs, true), "{attrs:?}");
        }
        assert!(!icon_type_only(r"C:\Users\anna\OneDrive\a.jpg", Some(0x420), true), "a cloud file that's here");
        assert!(icon_type_only(r"C:\Users\anna\a.jpg", Some(0x420), false), "a symlink or another reparse point");
        for unc in [r"\\nas\photos\a.jpg", r"\\?\UNC\nas\photos\a.jpg", "//nas/photos/a.jpg"] {
            assert!(icon_type_only(unc, local, false), "{unc}");
        }
        // Any \\?\ path but a drive letter's or a volume's is remote: a share behind GLOBALROOT too
        for remote in [
            r"\\?\GLOBALROOT\Device\Mup\nas\photos\a.jpg",
            r"\\?\unc\nas\a.jpg",
            "//?/GlobalRoot/Device/Mup/nas/a.jpg",
            r"\\.\UNC\nas\a.jpg",
            r"\??\UNC\nas\a.jpg",
            r"\\?\",
            r"\\.\pipe\x",
        ] {
            assert!(unc_path(remote), "{remote}");
        }
        for local in
            [r"C:\a.jpg", r"\\?\C:\a.jpg", r"\\.\d:\a.jpg", r"\\?\Volume{1b2c3d4e-0000-0000-0000-000000000000}\a.jpg", r"\??\C:\a.jpg", r"Photos\a.jpg"]
        {
            assert!(!unc_path(local), "{local}");
        }
        // Three workers not stuck, six alive at most
        assert_eq!((workers_to_start(0, 0, 3, 6), workers_to_start(3, 0, 3, 6), workers_to_start(3, 1, 3, 6)), (3, 0, 1));
        assert_eq!((workers_to_start(5, 3, 3, 6), workers_to_start(6, 6, 3, 6), workers_to_start(2, 0, 3, 6)), (1, 0, 1));
        assert_eq!((drive_root(r"D:\x\a.jpg"), drive_root(r"\\?\e:\a"), drive_root(r"\\nas\a")), (Some(r"D:\".into()), Some(r"e:\".into()), None));
        // BGRA → RGBA: premultiplied stays, no alpha at all is opaque, straight gets premultiplied
        let mut px = vec![10, 20, 30, 128, 0, 0, 0, 0];
        shell_pixels(&mut px);
        assert_eq!(px, [30, 20, 10, 128, 0, 0, 0, 0]);
        let mut px = vec![10, 20, 30, 0, 40, 50, 60, 0];
        shell_pixels(&mut px);
        assert_eq!(px, [30, 20, 10, 255, 60, 50, 40, 255]);
        let mut px = vec![255, 255, 255, 128, 0, 0, 0, 255];
        shell_pixels(&mut px);
        assert_eq!(px, [128, 128, 128, 128, 0, 0, 0, 255]);
        // A wide 4 x 2 image: its middle 2 x 2 averaged into one px; an icon keeps its whole box; nothing grows
        let img: Vec<u8> = [0u8, 100, 200, 0].iter().flat_map(|&v| [v, v, v, 255]).cycle().take(4 * 2 * 4).collect();
        assert_eq!(fit_box(&img, 4, 2, 1, true), (vec![150, 150, 150, 255], 1, 1));
        assert_eq!(fit_box(&img, 4, 2, 2, false), (vec![50, 50, 50, 255, 100, 100, 100, 255], 2, 1));
        assert_eq!(fit_box(&img, 4, 2, 64, true).1, 2);
        // Round corners: a corner pixel goes, the middle and an edge's middle stay
        let mut sq = vec![200u8; 32 * 32 * 4];
        round_corners(&mut sq, 32, 32, 10.0);
        let at = |x: usize, y: usize| sq[(y * 32 + x) * 4 + 3];
        assert_eq!((at(0, 0), at(31, 31), at(16, 16), at(0, 16), at(16, 0)), (0, 0, 200, 200, 200));
        assert!(at(2, 3) < 200 && at(2, 3) > 0, "the arc is smoothed");
    }

    #[test]
    fn openui_answers_read_as_text() {
        let program = "root = Card([h, t, tbl])\nh = CardHeader(\"Fruit\", \"Prices this week\")\nt = TextContent(\"Apples are **cheap**.\\nPears \\\"too\\\".\", \"large\")\ntbl = Table([Col(\"Name\", [\"Apple\", \"Pear\"]), Col(\"Price\", [1, 2], \"number\")])\nc = Callout(\"info\", \"Note\", \"Prices change.\")";
        assert_eq!(
            answer_plain(program),
            "Fruit\nPrices this week\nApples are **cheap**.\nPears \"too\".\nName\nApple\nPear\nPrice\nNote\nPrices change.",
            "the strings, not the look's words"
        );
        assert_eq!(answer_plain(&format!("```openui-lang\n{program}\n```")), answer_plain(program), "a fenced program");
        assert_eq!(answer_plain("  x_1 = Tabs ([a])\na = TabItem(\"intro\", \"Intro\", [])"), "Intro");
        assert_eq!(answer_plain(r#"t = TextContent("Python <cite index=\"26-2\">leads</cite>.")"#), "Python leads.", "a citation tag left as text goes");
        // Markdown, prose and code that only look a little like it stay as they are
        for text in ["# Title\n\nroot = Card(", "The answer = Yes (mostly).", "```python\nx = Foo(1)\n```", "a = b(1)", "root = Card", ""] {
            assert_eq!(answer_plain(text), text);
        }
    }

    #[test]
    fn selection_kinds() {
        assert_eq!((cut_chars("éüñ", 2), cut_chars("ab", 5), cut_chars("", 0)), ("éü", "ab", ""));
        let mut v = vec![3.0, 4.0];
        unit(&mut v);
        assert_eq!(v, [0.6, 0.8]);
        let mut zero = vec![0.0, 0.0];
        unit(&mut zero);
        assert_eq!(zero, [0.0, 0.0]);
        let c = centroids(&[("a", vec![1.0, 0.0]), ("b", vec![0.0, 2.0]), ("a", vec![1.0, 2.0])]);
        assert_eq!(c.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>(), ["a", "b"], "labels as they first come");
        assert!((dot(&c[0].1, &c[0].1) - 1.0).abs() < 1e-6 && (c[0].1[0] - c[0].1[1]).abs() < 1e-6, "the mean (1, 1), at unit length");
        assert_eq!(nearest(&c, &[0.1, 0.9]), Some("b"));
        assert_eq!(nearest(&c, &[0.9, 0.8]), Some("a"));
        assert_eq!(nearest(&[], &[1.0]), None);
        // logprobs: yes / no in any case and spacing, nothing else
        let p = p_yes([("Yes", (0.6f64).ln()), (" no", (0.2f64).ln()), ("Maybe", (0.2f64).ln())]).unwrap();
        assert!((p - 0.75).abs() < 1e-9, "{p}");
        assert_eq!(p_yes([("NO", 0.0)]), Some(0.0));
        assert_eq!((p_yes([("<think>", 0.0)]), p_yes([("ja", -0.1)])), (None, None));
        assert_eq!(language_codes(["de-DE", "en-US", "en-GB", "no", "x", "ZH-Hans-CN"]), ["de", "en", "nb", "nn", "zh"]);
        let user = language_codes(["de-DE", "en-US"]);
        let known = |c: &str| c != "ja";
        let pf = |d: Option<&str>, u: &[String], t: &str| prose_or_foreign(d, u, known, script_letters(t));
        assert_eq!(pf(Some("de"), &user, "Bis morgen dann"), "prose");
        assert_eq!(pf(Some("nl"), &user, "Tot morgen dan"), "foreign", "Dutch isn't German");
        assert_eq!(pf(Some("nn"), &language_codes(["nb-NO"]), "Vi sjåast"), "prose", "Bokmål and Nynorsk are one");
        assert_eq!(pf(None, &user, "今日は会議があります"), "foreign", "a script none of the detector's languages use");
        assert_eq!(pf(None, &language_codes(["ja-JP"]), "今日は会議があります"), "prose", "it may be the user's own");
        assert_eq!(pf(Some("fr"), &user, "12 345"), "prose", "no letters, no language");
        // A file search's translations: two or more named languages, at most max, Bokmål and Nynorsk once
        assert_eq!(translation_languages(&user, 3), Some(vec!["German", "English"]));
        assert_eq!(translation_languages(&language_codes(["en-US"]), 3), None, "one language: nothing to translate");
        assert_eq!(translation_languages(&language_codes(["no", "de"]), 3), Some(vec!["Norwegian Bokmål", "German"]));
        assert_eq!(translation_languages(&language_codes(["nb-NO"]), 3), None, "Norwegian alone is one language");
        assert_eq!(translation_languages(&language_codes(["ja-JP", "en-US"]), 3), None, "a language without a name is left out");
        assert_eq!(translation_languages(&language_codes(["de", "fr", "es", "it"]), 3), Some(vec!["German", "French", "Spanish"]));
        for short in ["OK", "Hi", "5 kg", "Ja!"] {
            assert_eq!(pf(None, &user, short), "prose", "undecided and short: {short}");
        }
        assert_eq!(pf(None, &user, "Lorem ipsum dolor sit amet consectetur"), "foreign", "undecided but long");
        assert_eq!(script_letters("Öl для 5 日"), (6, 5));
        // What the detector sees: codes and acronyms beside words go, all-caps text and unspaced CJK stay
        assert_eq!(language_words("RUOFFMARK an ordinary sentence ZQXRU000Q"), "an ordinary sentence");
        assert_eq!(language_words("Встреча в 10:00, NATO и ООН A1B2"), "Встреча в 10:00, и");
        assert_eq!(language_words("GUTEN MORGEN, WIE GEHT ES?"), "GUTEN MORGEN, WIE GEHT ES?");
        assert_eq!(language_words("今日は2024年の会議 ZQX001"), "今日は2024年の会議");
        assert_eq!(language_words("今日はiPhone15を買いました ok"), "今日はiPhone15を買いました ok");
        assert_eq!(language_words("東京USAで ok"), "東京USAで ok");
        assert_eq!(language_words("I use iPhone and A"), "I use iPhone and A");
        assert_eq!(language_words("ZQXRU000Q"), "");
        // Right to left by the first letter: Arabic, Hebrew, an Arabic name after digits; not Latin, CJK or Cyrillic
        for (text, rtl_) in [("ملخص النص", true), ("סכם", true), ("12 ملخص", true), ("PDF ملخص", false), ("要約", false), ("Сводка", false), ("", false)]
        {
            assert_eq!(rtl(text), rtl_, "{text}");
        }
        // Keys held while a note's page loads: Backspace takes a whole emoji back, Enter breaks the line, Ctrl+A types nothing
        let mut held = Vec::new();
        for c in "Hey\u{8}y\rПри".encode_utf16().chain("😀".encode_utf16()).chain([0x08, 0x01, 0x7f]).chain("你好".encode_utf16()) {
            hold_char(&mut held, c);
        }
        assert_eq!(String::from_utf16_lossy(&held), "Hey\nПри你好");
        assert_eq!((fnv1a(b""), fnv1a(b"a")), (0xcbf29ce484222325, 0xaf63dc4c8601ec8c));
    }

    #[test]
    fn welcome_opens_once_on_a_fresh_install() {
        assert!(welcome_opens(false, true, false, false), "a fresh install");
        assert!(!welcome_opens(false, true, false, true), "set up already");
        assert!(!welcome_opens(false, true, true, false), "an unreadable file runs the defaults: not a first run");
        assert!(!welcome_opens(false, false, false, false), "a test build has no settings file: not on every live run");
        assert!(welcome_opens(true, false, false, true), "--welcome opens it on a test build, set up or not");
    }

    #[test]
    fn an_open_welcome_blocks_every_press_but_a_practice_one() {
        assert!(!welcome_blocks(false, false), "no welcome open: a press runs as always");
        assert!(!welcome_blocks(false, true), "no welcome open: never blocks, practice or not");
        assert!(welcome_blocks(true, false), "welcome open: a stray press opens no ring, runs no pill");
        assert!(!welcome_blocks(true, true), "welcome open: Try it's practice press still runs");
    }

    #[test]
    fn builtin_models() {
        assert_eq!(builtin_role(7.8, 0.0, true), "general-light", "8 GB laptop");
        assert_eq!(builtin_role(11.9, 0.5, true), "general-light", "an integrated GPU's few MB don't count");
        assert_eq!(builtin_role(15.7, 0.0, true), "general", "a 16 GB PC as Windows reports it");
        assert_eq!(builtin_role(31.9, 0.0, false), "general-light", "no AVX2: too slow for the 4B on the CPU");
        assert_eq!(builtin_role(8.0, 6.0, false), "general", "a 6 GB GPU runs it");
        assert_eq!(small_role(15.7, 0.0, true), Some(("general-light", 0.41)), "a good PC: the 2B");
        assert_eq!(small_role(7.8, 0.0, true), Some(("minimal", 0.6)), "else the 0.8B");
        assert_eq!(small_role(3.8, 0.0, false), Some(("minimal", 0.6)), "a 4 GB PC as Windows reports it");
        assert_eq!(small_role(1.9, 0.0, true), None);
        assert_eq!((small_other("general-light"), small_other("minimal")), (("minimal", 0.6), ("general-light", 0.41)), "each with its own threshold");
        assert_eq!(content_range_start("bytes 100-199/200"), Some(100));
        assert_eq!(content_range_start("bytes */200"), None);
        assert!(download_name_ok("Qwen3.5-4B-Q4_K_M.gguf", ".gguf") && download_name_ok("llama-b12008-bin-win-vulkan-x64.zip", ".zip"));
        for bad in ["..\\x.gguf", "a/b.gguf", "C:x.gguf", ".gguf", "x.exe", "x y.gguf", "x.zip", ""] {
            assert!(!download_name_ok(bad, ".gguf"), "{bad}");
        }
        // An archive unpacks into a folder of the rest of its name
        let name = "sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11.tar.bz2";
        assert!(download_name_ok(name, ARCHIVE) && download_name_ok("M.TAR.BZ2", ARCHIVE));
        assert_eq!((archive_dir(name), archive_dir("M.TAR.BZ2")), (Some("sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11"), Some("M")));
        for bad in [".tar.bz2", "a..tar.bz2", "..\\a.tar.bz2", "a/b.tar.bz2", "a.tar.gz", "a.bz2", "a.tar"] {
            assert!(archive_dir(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn answer_titles_and_safe_logs() {
        assert_eq!(short_title("  \n What is   the EUR to USD rate?\nmore"), "What is the EUR to USD rate?");
        let long = short_title("Why does Rust need lifetime annotations here when the compiler could just infer them all?");
        assert!(long == "Why does Rust need lifetime annotations here when the…" && long.chars().count() <= 60, "{long}");
        assert_eq!(short_title(""), "");
        // The 30 before a cut at a space counts characters (as the page does), not Cyrillic's two-byte ones
        let cyr = short_title(&format!("{} {}", "д".repeat(20), "ж".repeat(50)));
        assert_eq!(cyr.chars().count(), 60, "{cyr}");
        // A conversation by words: all of them, any case, anywhere
        assert!(has_words("Trip to ROME\nWhat should I pack?", " rome  pack "));
        assert!(has_words("Поездка в Рим", "рим"));
        assert!(!has_words("Trip to Rome", "rome paris") && !has_words("Trip", "  "));
        // Routing a prompt: the most similar conversation from the floor up, the newest of equals; then Enter
        assert_eq!(session_pick(&[0.71, 0.83, 0.79], 0.75), Some(1));
        assert_eq!(session_pick(&[0.80, 0.80], 0.75), Some(0), "of equals the newest");
        assert_eq!(session_pick(&[0.74, 0.70], 0.75), None, "below the floor: new, no model asked");
        assert_eq!(session_pick(&[], 0.75), None);
        assert_eq!(session_pick(&[f32::NAN, 0.9], 0.75), Some(1));
        assert_eq!(session_pick(&[0.9, f32::NAN], 0.75), Some(0), "a conversation without a vector hides none");
        assert_eq!(session_pick(&[f32::INFINITY, 0.8, f32::NAN], 0.75), Some(1));
        assert_eq!(session_pick(&[f32::NAN], 0.75), None);
        // A repeat of a question: case, punctuation and spacing aside, in any script
        assert_eq!(session_words("  Night trains:\tRome to Milan?! "), "night trains rome to milan");
        let questions = ["What's new?", "night trains: rome to milan", "Night trains: Rome to Milan"];
        assert_eq!(session_repeat("Night trains - Rome to Milan", questions), Some(1), "the newest of two");
        assert_eq!(session_repeat("Ночные поезда: «Рим — Милан»", ["ночные поезда рим милан"]), Some(0));
        assert_eq!(session_repeat("夜车·从罗马《到米兰》", ["夜车 从罗马 到米兰"]), Some(0));
        assert_eq!(session_repeat("Night trains Rome", questions), None, "part of a question isn't a repeat");
        assert_eq!(session_repeat("What's new 2?", questions), None);
        assert_eq!(session_repeat("?!", ["…", "?!"]), None, "no words: nothing to repeat");
        assert_eq!(cont_enter(false, false, Some(true)), ContEnter::Show, "a match: the option shows first");
        assert_eq!(cont_enter(true, false, Some(true)), ContEnter::Continue, "Enter again continues");
        assert_eq!(cont_enter(false, false, Some(false)), ContEnter::Send, "no match: as before");
        assert_eq!(cont_enter(false, false, None), ContEnter::Wait, "not checked yet: it waits a moment");
        assert_eq!(cont_enter(false, true, Some(true)), ContEnter::Send, "Escape hid it: new");
        let sent = r#"{"messages":[{"role":"user","content":"Is my suitcase allowed to go in the cabin?"}]}"#;
        assert_eq!(
            log_safe("Invalid value: 'Is my suitcase allowed to go in the cabin?' (field content)", &[sent], 160),
            "Invalid value: '…' (field …)",
            "a word the request holds goes too"
        );
        assert_eq!(log_safe("Overloaded\nsecond line", &[sent], 160), "Overloaded");
        assert_eq!(log_safe("x".repeat(300).as_str(), &[], 160).len(), 160);
        assert_eq!(log_safe("short", &["short"], 160), "…", "under ECHO characters too");
    }

    #[test]
    fn log_safe_masks_short_echoes() {
        assert_eq!(log_safe("bad value '4821' for field", &["4821"], 160), "bad value '…' for field");
        assert_eq!(log_safe("bad value '4821' for field", &["my PIN is 4821 ok?"], 160), "bad value '…' for field");
        assert_eq!(log_safe("Bad value 'HUNTER2!' here", &[" hunter2! "], 160), "Bad value '…' here", "whole text, any case");
        assert_eq!(log_safe("参数无效：密码", &["密码"], 160), "参数无效：…");
        assert_eq!(log_safe("неверное значение: Пароль", &["пароль"], 160), "неверное значение: …");
        assert_eq!(log_safe("bad value 'x' for field", &["  ", "x"], 160), "bad value '…' for field", "a blank text masks nothing");
    }

    #[test]
    fn root_is_next_to_the_exe_or_the_repository() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(root_candidates(&p(r"C:\Apps\Rondell\rondell.exe")), [p(r"C:\Apps\Rondell")]);
        for profile in ["release", "Debug", "fast"] {
            let dir = p(r"C:\src\rondell\target").join(profile);
            assert_eq!(root_candidates(&dir.join("rondell.exe")), [dir, p(r"C:\src\rondell")]);
        }
        // Any other layout: only the exe's own folder, never an ancestor
        assert_eq!(root_candidates(&p(r"C:\x\build\release\rondell.exe")), [p(r"C:\x\build\release")]);
        assert_eq!(root_candidates(&p(r"C:\x\target\other\rondell.exe")), [p(r"C:\x\target\other")]);
        assert_eq!(root_candidates(&p("rondell.exe")), [p("")]);
    }

    #[test]
    fn strict_json_stays_as_it_is() {
        assert_eq!(lenient_json(r#"{"a": [1, 2], "b": "x\"y // not a comment, ]"}"#), None);
    }

    #[test]
    fn lenient_json_fixes_what_serde_refuses() {
        let fixed = lenient_json("{\"a\": \"one\ttwo\", \"b\": \"c:\\x\", // note\n \"c\": [1, 2, /* old */ ], }").unwrap();
        assert_eq!(fixed, "{\"a\": \"one\\u0009two\", \"b\": \"c:x\", \n \"c\": [1, 2  ] }");
        // A comma inside a string isn't trailing
        assert_eq!(lenient_json("{\"a\": \",]\", \"b\": 1,}").unwrap(), "{\"a\": \",]\", \"b\": 1}");
    }

    #[test]
    fn urls() {
        assert_eq!(split_url("https://api.anthropic.com/v1/messages"), Some(Url { secure: true, host: "api.anthropic.com", port: 443, path: "/v1/messages" }));
        assert_eq!(split_url("http://localhost:8080?q=1#frag"), Some(Url { secure: false, host: "localhost", port: 8080, path: "?q=1" }));
        assert_eq!(split_url("https://example.com").map(|u| u.path), Some("/"));
        assert_eq!(split_url("ftp://example.com/"), None);
        assert_eq!(split_url("https://user@example.com/"), None);
        assert_eq!(split_url("https://example.com:0/"), None);
        assert_eq!(split_url("https:///x"), None);
        assert_eq!(split_url("https://example.com/a b"), None);
    }

    // The cases settings/base.js normLocalBase is held to as well (tests/settings-ring.test.js): "input | expected", "-" = refused
    #[test]
    fn local_bases() {
        let cases = include_str!("../tests/fixtures/local-base.txt");
        let mut n = 0;
        for line in cases.lines().filter(|l| !l.trim().is_empty()) {
            let (input, want) = line.split_once(" | ").expect("input | expected");
            let want = Some(want.trim()).filter(|w| *w != "-");
            assert_eq!(local_base(input).as_deref(), want, "{input:?}");
            n += 1;
        }
        assert!(n >= 19, "the whole table: {n}");
    }

    #[test]
    fn retries() {
        assert!(retryable_status(429) && retryable_status(529) && !retryable_status(400) && !retryable_status(200));
        assert_eq!(retry_after(" 12 "), Some(12));
        assert_eq!(retry_after("0"), Some(0));
        assert_eq!(retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
        assert_eq!(retry_after(""), None);
        // retry-after: 0 means now, not "no retry"; the provider's wait is capped at 30 s
        assert_eq!(retry_wait(0, Some(0)), Duration::ZERO);
        assert_eq!(retry_wait(1, Some(90)), Duration::from_secs(30));
        assert_eq!((retry_wait(0, None), retry_wait(1, None)), (Duration::from_secs(2), Duration::from_secs(8)));
    }

    #[test]
    fn sse_events_from_any_split() {
        let body = "event: message_start\r\ndata: {\"a\":\"é\"}\r\n\r\n: ping\n\ndata: one\ndata:two\n\ndata: [DONE]";
        let want = vec![
            SseEvent { event: "message_start".into(), data: "{\"a\":\"é\"}".into() },
            SseEvent { event: "".into(), data: "one\ntwo".into() },
            SseEvent { event: "".into(), data: "[DONE]".into() },
        ];
        for size in [1, 3, 7, 64, 100_000] {
            let mut p = SseParser::default();
            let mut got: Vec<SseEvent> = body.as_bytes().chunks(size).flat_map(|c| p.feed(c)).collect();
            got.extend(p.finish());
            assert_eq!(got, want, "chunks of {size}");
        }
        // An event without data is skipped
        let mut p = SseParser::default();
        assert!(p.feed(b"event: ping\n\ndata:\n\n").is_empty());
    }

    #[test]
    fn ticks_fast_only_while_needed() {
        let now = Instant::now();
        assert_eq!(next_tick(now, true, false, []), Some(FAST));
        assert_eq!(next_tick(now, false, false, []), None);
        let soon = now + Duration::from_millis(300);
        let later = now + Duration::from_secs(2);
        assert_eq!(next_tick(now, false, false, [later, soon]), Some(Duration::from_millis(300)));
        assert_eq!(next_tick(now, false, false, [now]), Some(FAST)); // overdue: as soon as allowed
                                                                     // resting: the nearest deadline, but never later than REST
        assert_eq!(next_tick(now, true, true, []), Some(REST));
        assert_eq!(next_tick(now, true, true, [later, soon]), Some(REST));
        assert_eq!(next_tick(now, true, true, [now + Duration::from_millis(100)]), Some(Duration::from_millis(100)));
        assert_eq!(next_tick(now, true, true, [now]), Some(FAST));
        assert_eq!(next_tick(now, false, true, []), None, "only a fast ticker rests");
    }

    #[test]
    fn rests_after_calm_ticks_in_a_row() {
        let mut c = Calm::default();
        assert!(!c.step(true) && !c.step(true));
        assert!(c.step(true), "the third still tick");
        assert!(c.step(true));
        assert!(!c.step(false), "a move starts it over");
        assert!(!c.step(true) && !c.step(true));
        assert!(c.step(true));
    }

    #[test]
    fn glass_parts_only_in_test_builds() {
        let none = GlassParts::default();
        assert_eq!(GlassParts::parse(None, false), none);
        assert_eq!(GlassParts::parse(Some(""), false), none);
        assert_eq!(GlassParts::parse(Some("glow, Shadow,SHEEN"), false), none); // unknown, case-sensitive
        let t = GlassParts::parse(Some(" shadow, sheen ,bogus,bend"), false);
        assert!(t.off("shadow") && t.off("sheen") && t.off("bend"));
        assert!(!t.off("backdrop") && !t.off("tint") && !t.off("border") && !t.off("bogus"));
        let all = GlassParts::parse(Some("backdrop,tint,sat,sheen,rim,border,shadow,bend"), false);
        assert!(["backdrop", "tint", "sat", "sheen", "rim", "border", "shadow", "bend"].iter().all(|p| all.off(p)));
        assert_eq!(GlassParts::parse(Some("shadow"), true), none); // an install ignores it
        assert!(!none.off("shadow"));
    }

    #[test]
    fn a_resting_pill_shows_its_baked_shadow() {
        use ShadowWay::*;
        // (pill, shadow, bent, sizing, baked)
        assert_eq!(shadow_way(true, true, false, false, true), Baked);
        assert_eq!(shadow_way(true, true, true, false, true), Live); // stretched
        assert_eq!(shadow_way(true, true, false, true, true), Live); // on its way to a size
        assert_eq!(shadow_way(true, true, true, true, true), Live);
        assert_eq!(shadow_way(true, true, false, false, false), Live); // no image (a lost device, a bake that failed)
        assert_eq!(shadow_way(false, true, false, false, true), Live); // a panel
        assert_eq!(shadow_way(false, true, true, true, false), Live);
        for (pill, bent, sizing, baked) in [(true, false, false, true), (true, true, true, true), (false, false, false, false)] {
            assert_eq!(shadow_way(pill, false, bent, sizing, baked), None, "a theme without a shadow");
        }
    }

    #[test]
    fn bar_moves_only_while_needed() {
        let now = Instant::now();
        assert!(!bar_moving(now, false, false, None)); // untouched: its deadlines only
        assert!(!bar_moving(now, false, false, Some(now))); // settled
        assert!(bar_moving(now, false, false, Some(now + Duration::from_millis(1))));
        assert!(bar_moving(now, true, false, None));
        assert!(bar_moving(now, false, true, Some(now)));
    }

    #[test]
    fn counter_wakes_on_whole_seconds() {
        let start = Instant::now();
        assert_eq!(next_second(start, start), start + Duration::from_secs(1));
        assert_eq!(next_second(start, start + Duration::from_millis(1500)), start + Duration::from_secs(2));
        assert_eq!(next_second(start, start + Duration::from_secs(3)), start + Duration::from_secs(4));
    }

    #[test]
    fn clamps_into_work_area() {
        let work = (0, 0, 1920, 1040);
        assert_eq!(clamp_into(100.0, 100.0, 640.0, 56.0, work), (100.0, 100.0));
        assert_eq!(clamp_into(1500.0, -20.0, 640.0, 56.0, work), (1280.0, 0.0));
        assert_eq!(clamp_into(-300.0, 1100.0, 640.0, 56.0, work), (0.0, 984.0));
        // Second monitor to the left
        assert_eq!(clamp_into(-100.0, 10.0, 640.0, 56.0, (-1920, 0, 0, 1080)), (-640.0, 10.0));
        // Too large: the top-left corner stays inside
        assert_eq!(clamp_into(50.0, 50.0, 4000.0, 3000.0, work), (0.0, 0.0));
    }

    #[test]
    fn pie_pick_measures_from_the_ring_centre() {
        // Four pills around (500, 500), 120 px out: right, down, left, up
        let pills = [(620.0, 500.0), (500.0, 620.0), (380.0, 500.0), (500.0, 380.0)];
        let c = (500.0, 500.0);
        assert_eq!(pie_pick(c, (510.0, 505.0), 26.0, &pills), None, "inside the dead zone");
        assert_eq!(pie_pick(c, (540.0, 510.0), 26.0, &pills), Some(0));
        assert_eq!(pie_pick(c, (505.0, 540.0), 26.0, &pills), Some(1));
        assert_eq!(pie_pick(c, (460.0, 490.0), 26.0, &pills), Some(2));
        assert_eq!(pie_pick(c, (495.0, 460.0), 26.0, &pills), Some(3));
        // Across ±π (a little above left): still left
        assert_eq!(pie_pick(c, (440.0, 495.0), 26.0, &pills), Some(2));
        // Opened 150 px below the ring at the screen's bottom edge: measured from where it was opened, the cursor (resting
        // there) already points down. From the ring's centre (where the cursor is moved) it picks nothing until it moves.
        let opened = (500.0, 650.0);
        assert_eq!(pie_pick(c, opened, 26.0, &pills), Some(1));
        assert_eq!(pie_pick(c, c, 26.0, &pills), None);
        assert_eq!(pie_pick(c, (500.0, 460.0), 26.0, &pills), Some(3));
        assert_eq!(pie_pick(c, (500.0, 1.0), 26.0, &[]), None, "no pills");
    }

    #[test]
    fn centered_box_is_physical() {
        assert_eq!(centered_box(1000, 500, 640.0, 56.0, 1.0), (680, 472, 1320, 528));
        assert_eq!(centered_box(1000, 500, 640.0, 56.0, 1.5), (520, 458, 1480, 542));
    }

    fn engaged() -> Outside {
        Outside { enabled: true, open: true, engaged: true, moving: false, since_link: None }
    }

    #[test]
    fn panel_engages_on_a_click_only() {
        let fresh = Outside { engaged: false, ..engaged() };
        assert_eq!(on_foreground(&fresh, Fg::Panel { click: true }), OutsideAct::Engage);
        // Windows activating it by itself (another window closed) isn't the user
        assert_eq!(on_foreground(&fresh, Fg::Panel { click: false }), OutsideAct::Keep);
        assert_eq!(on_foreground(&engaged(), Fg::Panel { click: true }), OutsideAct::Keep);
        // Not clicked yet: working elsewhere leaves it open
        assert_eq!(on_foreground(&fresh, Fg::Other), OutsideAct::Keep);
        assert_eq!(on_foreground(&fresh, Fg::Own), OutsideAct::Keep);
    }

    #[test]
    fn click_outside_closes_once_engaged() {
        assert_eq!(on_foreground(&engaged(), Fg::Other), OutsideAct::Close);
        // Between the panel's own windows (header, page, a dialog it owns) nothing happens
        assert_eq!(on_foreground(&engaged(), Fg::Panel { click: false }), OutsideAct::Keep);
        // Off in Settings
        assert_eq!(on_foreground(&Outside { enabled: false, ..engaged() }, Fg::Other), OutsideAct::Keep);
        // Closed or closing
        assert_eq!(on_foreground(&Outside { open: false, ..engaged() }, Fg::Other), OutsideAct::Keep);
        assert_eq!(on_foreground(&Outside { open: false, engaged: false, ..engaged() }, Fg::Panel { click: true }), OutsideAct::Keep);
    }

    #[test]
    fn moving_the_panel_never_closes_it() {
        assert_eq!(on_foreground(&Outside { moving: true, ..engaged() }, Fg::Other), OutsideAct::Keep);
    }

    #[test]
    fn a_link_opened_outside_is_not_a_click_outside() {
        let link = |ms| Outside { since_link: Some(Duration::from_millis(ms)), ..engaged() };
        assert_eq!(on_foreground(&link(200), Fg::Other), OutsideAct::Disengage);
        assert_eq!(on_foreground(&link(2900), Fg::Other), OutsideAct::Disengage);
        assert_eq!(on_foreground(&link(3000), Fg::Other), OutsideAct::Close);
        assert_eq!(on_foreground(&link(60_000), Fg::Other), OutsideAct::Close);
    }

    #[test]
    fn own_windows_set_it_back() {
        // The prompt bar or Settings: the panel stays, and waits to be clicked again
        assert_eq!(on_foreground(&engaged(), Fg::Own), OutsideAct::Disengage);
    }

    #[test]
    fn font_names_and_attribute_values() {
        for ok in ["Geist", "Segoe UI", "Source Serif 4", "游ゴシック", "a\"b", "x".repeat(100).as_str()] {
            assert!(font_name_ok(ok), "{ok}");
        }
        for bad in ["", "   ", "Segoe\nUI", "a\tb", "x\u{7f}", "x".repeat(101).as_str(), "__QS_FONT__"] {
            assert!(!font_name_ok(bad), "{bad:?}");
        }
        assert_eq!(attr_escape("Source Serif 4"), "Source Serif 4");
        assert_eq!(attr_escape("Noto-Sans"), "Noto-Sans");
        assert_eq!(attr_escape(""), "");
        assert_eq!(attr_escape("a\"b"), "a&#x22;b");
        assert_eq!(attr_escape("x\"><script>"), "x&#x22;&#x3E;&#x3C;script&#x3E;");
        assert_eq!(attr_escape("a\nb"), "a&#xA;b");
        assert_eq!(attr_escape("é"), "&#xE9;");
        // No quote, tag, CSS or template mark survives
        for s in ["Foo; } body { background: url(http://e) }", "__QS_DATA__", "x\"><script>", "a'b", "a&b", "a\r\nb"] {
            let e = attr_escape(s);
            assert!(e.chars().all(|c| c.is_ascii_alphanumeric() || " -&#;".contains(c)), "{e}");
            assert!(!e.contains("__QS_") && !e.contains("&#x;"), "{e}");
        }
    }

    #[test]
    fn the_panels_glass_grows_unless_motion_is_reduced() {
        // (first, jumps): the first show from the header, a resize or move, a later height
        assert_eq!([(true, false), (true, true), (false, true), (false, false)].map(|(f, j)| panel_grow_ms(f, j, false)), [560, 560, 0, 420]);
        for (f, j) in [(true, false), (true, true), (false, true), (false, false)] {
            assert_eq!(panel_grow_ms(f, j, true), 0, "reduced motion: at once ({f}, {j})");
        }
    }

    #[test]
    fn paste_names() {
        assert!(is_paste_name(&brand::named("Rondell paste 1712345678901.png")));
        assert!(!is_paste_name(&brand::named("Rondell paste .png")));
        assert!(!is_paste_name(&brand::named("Rondell paste 12a.png")));
        assert!(!is_paste_name("holiday.png"));
        assert!(!is_paste_name(&brand::named("Rondell paste 123.jpg")));
    }

    #[test]
    fn icons_js_header() {
        let js = "/* Pill icons */\nwindow.ICONS = {\"play\":[\"M 6 3 L 20 12 L 6 21 Z\",\"start\"]};\nwindow.ICON_RENAMES = {\"circle-play\":\"play\"};\n";
        assert_eq!(icons_json(js), Some("{\"play\":[\"M 6 3 L 20 12 L 6 21 Z\",\"start\"]}"));
        assert_eq!(icon_renames_json(js), Some("{\"circle-play\":\"play\"}"));
        assert_eq!(icons_json("window.ICONS = {};\r\n"), Some("{}"));
        assert_eq!(icons_json("/* nothing */"), None);
        assert_eq!(icon_renames_json("window.ICONS = {};\n"), None);
        let lucide = "/* Pill icons: Lucide */\nwindow.ICONS_LUCIDE = {\"house\":[\"M 3 10 L 12 3\",\"home\"]};\n";
        assert_eq!(js_var_json(lucide, "ICONS_LUCIDE"), Some("{\"house\":[\"M 3 10 L 12 3\",\"home\"]}"));
        assert_eq!(icons_json(lucide), None, "another library's line is not Iconoir's");
        // the real file: its first line names the set, the renames come after the icons
        let real = include_str!("../settings/icons.js");
        assert!(real.starts_with("/* Pill icons: Iconoir ") && real.lines().nth(2).is_some_and(|l| l.starts_with("window.ICON_RENAMES = {")));
        assert!(icon_renames_json(real).is_some_and(|j| j.contains("\"x\":\"xmark\"")));
    }

    #[test]
    fn icon_names() {
        assert_eq!(icon_name("my icon.png"), "myiconpng");
        assert_eq!(icon_name("../../evil"), "evil");
        assert_eq!(icon_name("Play_2-x"), "Play_2-x");
        assert_eq!(icon_name("ü…"), "icon");
        assert_eq!(icon_name(""), "icon");
        assert_eq!(icon_name(&"a".repeat(60)).len(), ICON_NAME_MAX);
        assert_eq!(numbered("star", 1), "star");
        assert_eq!(numbered("star", 3), "star-3");
    }

    #[test]
    fn icon_files_stay_in_icons() {
        assert_eq!(icon_file("file:star.png"), Some("star.png"));
        assert_eq!(icon_file("file:My Logo.PNG"), Some("My Logo.PNG"));
        assert_eq!(icon_file("file:../settings.png"), None);
        assert_eq!(icon_file("file:a/b.png"), None);
        assert_eq!(icon_file("file:a\\b.png"), None);
        assert_eq!(icon_file("file:C:x.png"), None);
        assert_eq!(icon_file("file:.png"), None);
        assert_eq!(icon_file("file:star.jpg"), None);
        assert_eq!(icon_file("star.png"), None);
        assert_eq!(icon_file("file:é.png"), Some("é.png"));
    }

    #[test]
    fn png_signature() {
        assert!(is_png(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"));
        assert!(!is_png(b"GIF89a"));
        assert!(!is_png(b""));
    }

    fn w(path: &str, title: &str) -> (String, String) {
        (path.to_string(), title.to_string())
    }

    #[test]
    fn exe_names() {
        assert_eq!(exe_name(r"C:\Program Files\Microsoft Office\root\Office16\OUTLOOK.EXE").as_deref(), Some("outlook.exe"));
        assert_eq!(exe_name("C:/Tools/Code.exe").as_deref(), Some("code.exe"));
        assert_eq!(exe_name("notepad.exe").as_deref(), Some("notepad.exe"));
        assert_eq!(exe_name(r"C:\Ünï\ÄPP.EXE").as_deref(), Some("äpp.exe"));
        assert_eq!(exe_name(r"C:\dir\"), None);
        assert_eq!(exe_name(""), None);
        assert!(is_autohotkey("autohotkey64.exe"));
        assert!(is_autohotkey("autohotkey.exe"));
        assert!(!is_autohotkey("autohotkey64.dll"));
        assert!(!is_autohotkey("myautohotkey.exe"));
    }

    #[test]
    fn window_places() {
        // a work area off the origin (a second screen above a 40 px taskbar), odd sizes so thirds round
        let work = [1920, 0, 3841, 1040];
        let none = [0.0; 4];
        let p = |place| place_rect(work, place, none).unwrap();
        assert_eq!(p("full"), work);
        assert_eq!(p("left-half"), [1920, 0, 2881, 1040]);
        assert_eq!(p("right-half"), [2881, 0, 3841, 1040]);
        // thirds share their edges: no gap, no overlap
        assert_eq!(p("left-third")[2], p("centre-third")[0]);
        assert_eq!(p("centre-third")[2], p("right-third")[0]);
        assert_eq!((p("left-third")[0], p("right-third")[2]), (1920, 3841));
        assert_eq!(p("left-third"), [1920, 0, 2560, 1040]);
        assert_eq!(p("top-left"), [1920, 0, 2881, 520]);
        assert_eq!(p("bottom-right"), [2881, 520, 3841, 1040]);
        assert_eq!(p("top-right")[3], p("bottom-right")[1]);
        assert_eq!(place_rect(work, "middle", none), None);
        // custom: % of the work area; kept inside it, at least 5 % each way
        let c = |v: [f64; 4]| place_rect([0, 0, 1000, 800], "custom", v).unwrap();
        assert_eq!(c([10.0, 10.0, 80.0, 80.0]), [100, 80, 900, 720]);
        assert_eq!(c([90.0, 0.0, 50.0, 100.0]), [500, 0, 1000, 800]);
        assert_eq!(c([-5.0, 0.0, 0.0, 200.0]), [0, 0, 50, 800]);
        assert_eq!(c([f64::NAN, 0.0, f64::NAN, 50.0]), [0, 0, 50, 400]);
        // a screen left of the main one has negative coordinates
        assert_eq!(place_rect([-1280, 0, 0, 1024], "right-half", none), Some([-640, 0, 0, 1024]));
    }

    #[test]
    fn window_borders() {
        // Windows 11: 7 px invisible borders left, right and below; none at the top
        assert_eq!(with_borders([0, 0, 960, 1040], [93, 100, 1007, 700], [100, 100, 1000, 693]), [-7, 0, 967, 1047]);
        // a window without borders (a full-screen app, DWM off) lands as asked; a nonsense reading is cut to 64 px
        assert_eq!(with_borders([10, 20, 30, 40], [5, 5, 50, 50], [5, 5, 50, 50]), [10, 20, 30, 40]);
        assert_eq!(with_borders([0, 0, 100, 100], [-500, 0, 100, 100], [0, 50, 100, 100]), [-64, -50, 100, 100]);
    }

    #[test]
    fn brightness_levels() {
        // DDC/CI's own range (most say 0-100; some 0-255 or a floor above 0); WMI's is 0-100
        assert_eq!((bright_pct(50, 0, 100), bright_pct(128, 0, 255), bright_pct(10, 10, 110), bright_pct(200, 0, 100)), (50, 50, 0, 100));
        assert_eq!((bright_raw(50, 0, 255), bright_raw(0, 10, 110), bright_raw(120, 0, 100), bright_raw(-5, 0, 100)), (128, 10, 100, 0));
        assert_eq!((bright_pct(7, 5, 5), bright_raw(40, 5, 5)), (0, 5), "a screen with no range");
        // a percent and back lands within a percent's width (2.55 raw steps on 0-255)
        for raw in 0..=255 {
            assert!(bright_raw(bright_pct(raw, 0, 255), 0, 255).abs_diff(raw) <= 2, "{raw}");
        }
        assert_eq!(bright_next(40, Bright::To(70)), 70);
        assert_eq!((bright_next(95, Bright::By(10)), bright_next(5, Bright::By(-10)), bright_next(50, Bright::By(-15))), (100, 0, 35));
        assert_eq!(bright_next(50, Bright::To(140)), 100);
        // DDC/CI: dxva2's call, else VCP 0x10 (some screens answer both without a capabilities string Windows can parse)
        assert_eq!(ddc_level(Some((0, 90, 100)), Some((90, 100))), Some((DdcCall::Monitor, 0, 90, 100)));
        assert_eq!(ddc_level(None, Some((90, 100))), Some((DdcCall::Vcp, 0, 90, 100)));
        assert_eq!(ddc_level(Some((0, 0, 0)), Some((128, 255))), Some((DdcCall::Vcp, 0, 128, 255)), "no range: VCP's");
        assert_eq!(ddc_level(Some((20, 50, 80)), None), Some((DdcCall::Monitor, 20, 50, 80)), "a floor above 0");
        assert_eq!((ddc_level(None, None), ddc_level(None, Some((0, 0)))), (None, None));
        // a laptop panel: its monitor's interface name and WMI's instance name meet
        let id = r"\\?\DISPLAY#ABC1234#4&1a2b3c&0&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert_eq!(monitor_instance(id), r"display\abc1234\4&1a2b3c&0&uid8388688");
        assert_eq!(wmi_instance(r"DISPLAY\ABC1234\4&1a2b3c&0&UID8388688_0"), monitor_instance(id));
        assert_eq!(wmi_instance(r"DISPLAY\X\UID_A"), r"display\x\uid_a", "only a number after the last _ goes");
        assert_eq!((ordinal("2"), ordinal("3"), ordinal("4")), ("2nd".to_string(), "3rd".to_string(), "4th".to_string()));
    }

    // The brightness key while Alt + 0 is held: swallowed (Windows never sees Alt + Shift, its language switch), and its
    // up with it; Alt itself (the trigger's) and Shift with no ring held pass
    #[test]
    fn brightness_key_swallowed() {
        let (shift, alt) = ([0xA0, 0xA1], [0xA4, 0xA5]);
        let hold = [0x30, 0xA4, 0xA5]; // !0: its key, then its modifier left and right
        assert!(bright_swallows(true, 0xA0, &shift, &hold) && bright_swallows(true, 0xA1, &shift, &hold));
        assert!(!bright_swallows(false, 0xA0, &shift, &hold), "no ring held: Shift passes");
        assert!(!bright_swallows(true, 0xA4, &alt, &hold), "Alt picked with an Alt trigger: the trigger's own");
        assert!(!bright_swallows(true, 0x41, &shift, &hold) && !bright_swallows(true, 0xA0, &[], &hold), "another key, or the wheel off");
        // N19: the swallowed down puts it on the list, so its up is swallowed too, once
        let mut list = Vec::new();
        swallow_down(&mut list, 0xA0, true, false);
        assert!(swallow_up(&mut list, 0xA0) && !swallow_up(&mut list, 0xA0));
    }

    // A cold clipboard panel's Esc 400 ms in was lost on the keyboard's way to its page: the hook's closes it till the page
    // says it has the keyboard, or the time is up
    #[test]
    fn an_opening_clipboard_panels_esc_is_the_hooks() {
        assert!(clip_opening(10_400, 400) && clip_opening(10_400, 10_399));
        assert!(!clip_opening(0, 400), "not opening (its page has the keyboard, or it closed)");
        assert!(!clip_opening(10_400, 10_400), "time up");
    }

    // Esc 200 ms after the hotkey, Notepad still in front (the press still copying): the panel that would have come 2 s
    // later never does; nor after a click outside or another window came in front before its run started
    #[test]
    fn a_clipboard_panel_called_off_before_it_shows_never_does() {
        let wait = ClipWait { press: 7, front: 100, cancelled: false, run: None };
        let mut w = wait.clone();
        clip_run_started(&mut w, 9, 100);
        assert!(w.run == Some(9) && clip_opens(Some(&w)), "nothing happened meanwhile: it opens");
        assert!(!clip_opens(Some(&ClipWait { cancelled: true, ..wait.clone() })), "Esc or a click outside");
        let mut w = wait.clone();
        clip_run_started(&mut w, 9, 200);
        assert!(!clip_opens(Some(&w)), "another window in front while it copied");
        assert!(clip_opens(None), "a press not waited on (a bar's run)");
    }

    // Esc while the busy pill's × shows stops the runs: only its first down, never over a ring (that closes first) or into
    // our own window
    #[test]
    fn esc_stops_running_pills() {
        assert!(esc_stops_runs(true, false, false, false, false, false));
        assert!(!esc_stops_runs(false, false, false, false, false, false), "no × on screen (none runs, or one waits unseen): Esc is the app's");
        assert!(!esc_stops_runs(true, true, false, false, false, false), "a ring on screen closes first");
        assert!(!esc_stops_runs(true, false, true, false, false, false), "a key-repeat");
        assert!(!esc_stops_runs(true, false, false, true, false, false), "raw input: the bar's or the panel's own Escape");
        // Win+Esc, Alt+Esc, Ctrl+Esc, Ctrl+Shift+Esc are Windows'; a hotkey set to Esc stays a hotkey
        assert!(!esc_stops_runs(true, false, false, false, true, false), "a modifier down");
        assert!(!esc_stops_runs(true, false, false, false, false, true), "a hotkey's Esc");
        // N19: the swallowed down puts it on the list, so its up is swallowed too, once
        let mut list = Vec::new();
        swallow_down(&mut list, 0x1B, true, false);
        assert!(swallow_up(&mut list, 0x1B) && !swallow_up(&mut list, 0x1B));
    }

    // The pointer comes back however a dial's turn ends: it moves, the hover leaves the dial, the ring closes (Esc too)
    #[test]
    fn dial_pointer() {
        let h = (2, (100.0, 50.0));
        assert!(dial_hide_keeps(h, Some(2), (101.0, 51.0)), "a notch's jitter: still hidden");
        assert!(!dial_hide_keeps(h, Some(2), (104.0, 50.0)), "moved: shown");
        assert!(!dial_hide_keeps(h, Some(3), (100.0, 50.0)) && !dial_hide_keeps(h, None, (100.0, 50.0)), "off the dial: shown");
        assert!(cursor_hidden(Some((false, true, true))) && cursor_hidden(Some((true, false, false))), "a turned dial, a held hiding ring");
        assert!(!cursor_hidden(Some((true, true, false))) && !cursor_hidden(Some((false, false, false))), "a tap ring hides only for a dial");
        assert!(!cursor_hidden(None), "no ring: never hidden");
    }

    #[test]
    fn first_numbers() {
        let n = first_number;
        // as typed in the prompt bar: a bare number, with a unit, in a sentence
        assert_eq!((n("20"), n("20 min"), n("about 20"), n("Keep it on for 45 minutes, then 10")), (Some(20.0), Some(20.0), Some(20.0), Some(45.0)));
        // other scripts' digits: Arabic-Indic, Persian, Devanagari, Bengali, Thai, full-width
        assert_eq!((n("٢٠"), n("۲۰ دقیقه"), n("२०"), n("২০"), n("๒๐"), n("２０")), (Some(20.0), Some(20.0), Some(20.0), Some(20.0), Some(20.0), Some(20.0)));
        // the decimal point: a point or a comma (Arabic's ٫, full-width ．), one alone is it
        assert_eq!((n("20.5"), n("20,5"), n("٢٠٫٥"), n("２０．５"), n("1,500")), (Some(20.5), Some(20.5), Some(20.5), Some(20.5), Some(1.5)));
        // several of one kind group thousands; with both, the last kind is the decimal point
        assert_eq!(
            (n("1,234,567"), n("1.234.567"), n("1,234.5"), n("1.234,5"), n("١٬٢٣٤٫٥")),
            (Some(1234567.0), Some(1234567.0), Some(1234.5), Some(1234.5), Some(1234.5))
        );
        // a minus right before it; a point or comma that ends the number is the sentence's
        assert_eq!((n("-5"), n("−5 px"), n("- 5"), n("It's 20."), n("20, then 30")), (Some(-5.0), Some(-5.0), Some(5.0), Some(20.0), Some(20.0)));
        assert_eq!((n(""), n("twenty"), n("about a minute"), n("—")), (None, None, None, None));
        assert_eq!(n("1,2.3.4"), Some(123.4), "both kinds, the last kind repeated: only its last one is the point");
    }

    #[test]
    fn clocks_after() {
        assert_eq!(clock_after(15 * 60 + 10, 30), "15:40");
        assert_eq!(clock_after(23 * 60 + 50, 30), "00:20");
        assert_eq!(clock_after(0, 0), "00:00");
        assert_eq!(clock_after(9 * 60, 1440), "09:00");
    }

    #[test]
    fn screen_orders() {
        assert!(screen_order(&[]).is_empty());
        // the main one first wherever it is, then left to right, then top to bottom
        assert_eq!(screen_order(&[(-1920, 0, false), (0, 0, true), (1920, 0, false)]), vec![1, 0, 2]);
        assert_eq!(screen_order(&[(1920, 0, false), (0, -1080, false), (0, 0, true), (0, 1080, false)]), vec![2, 1, 3, 0]);
    }

    #[test]
    fn media_players() {
        assert_eq!(media_player("spotify"), "spotify.exe", "an older file's value is Spotify's exe");
        assert_eq!(media_player("Spotify"), "spotify.exe");
        assert_eq!(media_player(""), "now-playing");
        assert_eq!(media_player("  "), "now-playing");
        assert_eq!(media_player("now-playing"), "now-playing");
        assert_eq!(media_player("System"), "system");
        assert_eq!(media_player("Musicbee.EXE"), "musicbee.exe");
        assert_eq!(media_player(r"C:\Program Files\VideoLAN\VLC\vlc.exe"), "vlc.exe");
        assert_eq!(media_player("vlc"), "vlc.exe");
        assert_eq!(player_name("musicbee.exe"), "Musicbee");
        assert_eq!(player_name(r"C:\Users\me\AppData\Roaming\Spotify\Spotify.exe"), "Spotify");
        assert_eq!(player_name("chrome.EXE"), "Chrome");
        assert_eq!(player_name("äpp.exe"), "Äpp");
        assert_eq!(player_name(".exe"), ".exe");
        assert_eq!(player_name(""), "");
    }

    #[test]
    fn media_session_ids() {
        let store = "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify";
        assert!(aumid_is(store, r"C:\Program Files\WindowsApps\SpotifyAB.SpotifyMusic_1.2_x64\Spotify.exe", Some(store)), "a Store app by its package id");
        assert!(!aumid_is(store, r"C:\Users\me\AppData\Roaming\Spotify\Spotify.exe", None), "not by its exe");
        assert!(aumid_is("Spotify.exe", r"C:\Users\me\AppData\Roaming\Spotify\Spotify.exe", None), "an unpackaged app by its file name");
        assert!(aumid_is("Chrome", r"C:\Program Files\Google\Chrome\Application\chrome.exe", None), "or its stem");
        assert!(aumid_is(r"C:\Program Files\VideoLAN\VLC\vlc.exe", "vlc.exe", None), "or its path");
        assert!(aumid_is("MSEdge", "msedge.exe", Some("Other!App")) && !aumid_is("MSEdge", "chrome.exe", None));
        assert!(!aumid_is("308046B0AF4A39CB", r"C:\Program Files\Mozilla Firefox\firefox.exe", None), "Firefox's hashed id is nobody's");
        assert!(!aumid_is("", "chrome.exe", Some("")), "no id");
        assert!(!aumid_is("Spotify", "spotlight.exe", None));
    }

    #[test]
    fn the_loudest_session_shows() {
        assert_eq!(loudest(&[]), None);
        assert_eq!(loudest(&[(0.1, false), (0.4, true), (0.2, true)]), Some(1));
        assert_eq!(loudest(&[(0.0, false), (0.0, true), (0.0, true)]), Some(1), "silent: the first active one");
        assert_eq!(loudest(&[(0.0, false), (0.0, false)]), Some(0));
    }

    #[test]
    fn the_song_look_comes_from_the_settings() {
        assert_eq!(SongLook::read(None, None), Some(SongLook::Pill), "an older file: on, the pill");
        assert_eq!(SongLook::read(Some(true), Some("card")), Some(SongLook::Card));
        assert_eq!(SongLook::read(Some(true), Some("tray")), Some(SongLook::Tray));
        assert_eq!(SongLook::read(Some(true), Some("x")), Some(SongLook::Pill));
        assert_eq!(SongLook::read(Some(false), Some("card")), None, "Show song off");
    }

    #[test]
    fn the_song_sits_beside_the_volume() {
        let (round, bar) = ((88.0, 88.0), (40.0, 248.0));
        assert_eq!(
            volume_parts(round, false, None, false),
            VolumeParts { size: round, volume: Some((0.0, 0.0)), song: None },
            "nothing playing: the volume alone"
        );
        // A pill 8 px right of the round, centred on it; on the cursor's left it's on the round's left
        assert_eq!(
            volume_parts(round, false, Some((SongLook::Pill, true)), false),
            VolumeParts { size: (364.0, 88.0), volume: Some((0.0, 0.0)), song: Some([96.0, 16.0, 268.0, 56.0]) }
        );
        assert_eq!(
            volume_parts(round, false, Some((SongLook::Pill, false)), true),
            VolumeParts { size: (364.0, 88.0), volume: Some((276.0, 0.0)), song: Some([0.0, 16.0, 268.0, 56.0]) }
        );
        assert_eq!(volume_parts(bar, true, Some((SongLook::Pill, true)), false).song, Some([48.0, 96.0, 268.0, 56.0]), "centred on the bar");
        // A tray: bottoms aligned with the bar (without art only its text at the foot), centred on the round
        assert_eq!(
            volume_parts(bar, true, Some((SongLook::Tray, true)), false),
            VolumeParts { size: (232.0, 248.0), volume: Some((0.0, 0.0)), song: Some([48.0, 0.0, 184.0, 248.0]) }
        );
        assert_eq!(volume_parts(bar, true, Some((SongLook::Tray, false)), false).song, Some([48.0, 184.0, 184.0, 64.0]));
        assert_eq!(
            volume_parts((138.0, 88.0), false, Some((SongLook::Tray, true)), true),
            VolumeParts { size: (330.0, 248.0), volume: Some((192.0, 80.0)), song: Some([0.0, 0.0, 184.0, 248.0]) }
        );
        // A card in the volume's place, whichever look and side
        for (v, b, left) in [(round, false, false), (bar, true, true)] {
            assert_eq!(
                volume_parts(v, b, Some((SongLook::Card, false)), left),
                VolumeParts { size: (304.0, 88.0), volume: None, song: Some([0.0, 0.0, 304.0, 88.0]) }
            );
        }
    }

    #[test]
    fn play_pause_shows_what_it_did_once_it_took() {
        // Rondell pressed it: nothing until the state isn't the one before, then the new one
        assert_eq!(played_glyph(Some(true), true, true, 40, 600), (None, false), "still playing: not taken yet");
        assert_eq!(played_glyph(Some(true), true, false, 80, 600), (Some(false), true), "paused: the pause glyph");
        assert_eq!(played_glyph(Some(false), false, true, 2000, 600), (Some(true), true));
        assert_eq!(played_glyph(Some(true), true, true, 2000, 600), (None, false), "the player ignored it: never");
        // A media key: known once it moves from the first read; held still since the press, shown as it is but not known
        assert_eq!(played_glyph(None, false, false, 100, 600), (None, false));
        assert_eq!(played_glyph(None, false, true, 120, 600), (Some(true), true));
        assert_eq!(played_glyph(None, true, true, 600, 600), (Some(true), false), "it may have changed before the first read");
        // ... and the first read was from before the player took it: the change still comes, and corrects it
        assert_eq!(played_glyph(None, true, false, 900, 600), (Some(false), true));
    }

    #[test]
    fn the_card_look_is_the_song_card() {
        assert_eq!(media_look(Some("card"), Some(true), Some("tray")), (false, Some(SongLook::Card)), "its own song look");
        assert_eq!(media_look(None, None, None), (false, Some(SongLook::Card)), "the stock look");
        assert_eq!(media_look(Some("card"), Some(false), None), (false, None), "Show song off: the round alone");
        assert_eq!(media_look(Some("round"), Some(true), Some("tray")), (false, Some(SongLook::Tray)));
        assert_eq!(media_look(Some("bar"), None, Some("x")), (true, Some(SongLook::Pill)));
    }

    #[test]
    fn a_track_change_shows_the_song_alone() {
        assert_eq!(
            song_parts(SongLook::Pill, false),
            VolumeParts { size: (268.0, 56.0), volume: None, song: Some([0.0, 0.0, 268.0, 56.0]) },
            "no round or bar beside it"
        );
        assert_eq!(song_parts(SongLook::Tray, true), VolumeParts { size: (184.0, 248.0), volume: None, song: Some([0.0, 0.0, 184.0, 248.0]) });
        assert_eq!(song_parts(SongLook::Tray, false).size, (184.0, 64.0));
        assert_eq!(song_parts(SongLook::Card, true), volume_parts((88.0, 88.0), false, Some((SongLook::Card, true)), false), "a card is alone anyway");
    }

    #[test]
    fn a_track_change_never_shows_the_old_title() {
        assert!(track_title_is_new(None, "Instant Crush", 0, 1000), "play / pause: the song as it is");
        assert!(!track_title_is_new(Some("Instant Crush"), "Instant Crush", 40, 1000), "next: not the old one");
        assert!(track_title_is_new(Some("Instant Crush"), "Группа крови", 40, 1000));
        assert!(track_title_is_new(Some("Instant Crush"), "Instant Crush", 1000, 1000), "still the same after a while: the track's own");
        assert!(track_title_is_new(Some(""), "初恋", 0, 1000), "the old title couldn't be read");
    }

    #[test]
    fn the_song_progress_runs_on_while_it_plays() {
        let s = 10_000_000; // 1 s in 100 ns ticks
        assert_eq!(song_progress(0, 200 * s, 50 * s, 1000 * s, 1000 * s, true), Some(0.25));
        assert_eq!(song_progress(0, 200 * s, 50 * s, 1000 * s, 1050 * s, true), Some(0.5), "50 s since it was reported");
        assert_eq!(song_progress(0, 200 * s, 50 * s, 1000 * s, 1050 * s, false), Some(0.25), "paused: where it was");
        assert_eq!(song_progress(0, 200 * s, 190 * s, 1000 * s, 1100 * s, true), Some(1.0), "never past the end");
        assert_eq!(song_progress(0, 0, 5 * s, 0, 0, true), None, "no length: no line");
    }

    #[test]
    fn album_art_is_cut_round() {
        // 4 x 2 opaque white: its middle 2 x 2, the pill's circle of it
        let (px, w, h) = song_art(&[255; 32], 4, 2, 40, 20.0);
        assert_eq!((w, h), (2, 2), "the middle square, never enlarged");
        assert!(px[3] < 255, "a corner is cut");
        let (px, w, _) = song_art(&[255; 4 * 64 * 64], 64, 64, 32, 8.0);
        assert_eq!(w, 32);
        assert_eq!(px[3], 0, "the corner pixel is gone");
        assert_eq!(px[(16 * 32 + 16) * 4 + 3], 255, "the middle stays");
    }

    #[test]
    fn apps_one_per_exe_sorted_by_title() {
        let apps = app_list([
            w(r"C:\Office\OUTLOOK.EXE", "Inbox - Outlook"),
            w(r"C:\Code\Code.exe", "main.rs - Visual Studio Code"),
            w(r"C:\Office\outlook.exe", "Reminder"), // a second window: the first one's title stays
            w(r"C:\AutoHotkey\v2\AutoHotkey64.exe", "hotkeys.ahk"),
            w(r"C:\Windows\explorer.exe", "  Downloads "),
            w(r"C:\x\blank.exe", "   "),
            w(r"C:\x\", "no exe"),
        ]);
        let want = [("explorer.exe", "Downloads"), ("outlook.exe", "Inbox - Outlook"), ("code.exe", "main.rs - Visual Studio Code")];
        assert_eq!(apps, want.map(|(e, t)| (e.to_string(), t.to_string())));
    }

    #[test]
    fn apps_keep_the_most_recent() {
        let many = (0..100).map(|i| (format!(r"C:\apps\app{i:03}.exe"), format!("Window {}", 99 - i)));
        let apps = app_list(many);
        assert_eq!(apps.len(), APPS_MAX);
        // The frontmost 60 (app000…app059), whose titles run Window 40…99
        assert!(apps.iter().all(|(e, _)| e.as_str() < "app060.exe"));
        assert_eq!(apps[0].1, "Window 40");
        assert_eq!(apps[APPS_MAX - 1].1, "Window 99");
        // Ties on title (any case) go by exe
        let tie = app_list([w("b.exe", "Same"), w("a.exe", "same")]);
        assert_eq!(tie.iter().map(|(e, _)| e.as_str()).collect::<Vec<_>>(), ["a.exe", "b.exe"]);
    }

    #[test]
    fn run_targets() {
        let exe = |n: &str| Some(RunTarget::Exe(n.to_string()));
        let id = |n: &str| Some(RunTarget::AppId(n.to_string()));
        let plain = |program: &str, file: Option<&str>| run_target(program, file, "", "");
        assert_eq!(plain("Notepad.EXE", Some(r"C:\Windows\System32\notepad.exe")), exe("notepad.exe"));
        assert_eq!(plain("chrome", Some(r"C:\Program Files\Google\Chrome\chrome.exe")), exe("chrome.exe"));
        assert_eq!(plain("tool.com", Some(r"C:\t\tool.com")), exe("tool.com"));
        assert_eq!(plain("spotify.exe", None), exe("spotify.exe"), "a bare name Windows may know");
        assert_eq!(plain(r"C:\gone\x.exe", None), None, "a path that isn't there");
        assert_eq!(plain("ms-settings:display", None), None);
        assert_eq!(plain("https://x.test/a.exe", None), None);
        assert_eq!(plain("go", Some(r"C:\t\go.bat")), None, "a batch file");
        assert_eq!(plain(r"C:\a\Отчёт.docx", Some(r"C:\a\Отчёт.docx")), None, "a document");
        assert_eq!(plain(r"C:\a\Tool.lnk", Some(r"C:\a\Tool.lnk")), None, "a shortcut");
        assert_eq!(run_target("notepad.exe", Some(r"C:\n\notepad.exe"), "", "{selection}"), None, "args");
        assert_eq!(run_target("notepad.exe", Some(r"C:\n\notepad.exe"), "-x", ""), None, "arguments in the command");
        assert_eq!(run_target("notepad.exe", Some(r"C:\n\notepad.exe"), " ", "  "), exe("notepad.exe"));
        // as saved by the pickers (a run step's split_command has taken any quotes off); any case
        let calc = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(plain(&format!("{APPS_FOLDER}{calc}"), None), id(calc));
        assert_eq!(plain(&format!(r"SHELL:appsfolder\{calc}"), None), id(calc));
        assert_eq!(plain(r"shell:AppsFolder\Chrome._crx_abc", None), id("Chrome._crx_abc"), "no !: a web app's");
        assert_eq!(plain(r"shell:AppsFolder\Some App!Main", None), id("Some App!Main"), "a quoted id's space");
        assert_eq!(plain(r"shell:AppsFolder\{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\cmd.exe", None), exe("cmd.exe"));
        assert_eq!(plain(r"shell:AppsFolder\{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\My Tool\X.EXE", None), exe("x.exe"));
        assert_eq!(plain(r"shell:AppsFolder\{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\My Tool\help.chm", None), None, "a document");
        assert_eq!(plain(r"shell:AppsFolder\{A77F5D77-2E2B-44C3-A6A2-ABA601054A51}\Tool.lnk", None), None, "a shortcut");
        assert_eq!(plain(r"shell:AppsFolder\https://x.test/", None), None, "a web address");
        assert_eq!(plain(APPS_FOLDER, None), None);
        assert_eq!(run_target(&format!("{APPS_FOLDER}{calc}"), None, "-x", ""), None);
        // a full path is that file; a relative one or a bare name only its name
        let file = |p: &str| Some(RunTarget::File(p.to_string()));
        let blender = r"C:\Program Files\Blender 5.0\blender.exe";
        assert_eq!(plain(blender, Some(blender)), file(blender));
        assert_eq!(plain("D:/t/x.exe", Some("D:/t/x.exe")), file("D:/t/x.exe"));
        assert_eq!(plain(r"\\host\t\x.exe", Some(r"\\host\t\x.exe")), file(r"\\host\t\x.exe"), "a share");
        assert_eq!(plain(r"D:\t\x", Some(r"D:\t\x.exe")), file(r"D:\t\x.exe"), "the file it resolves to");
        assert_eq!(plain("blender.exe", Some(blender)), exe("blender.exe"));
        assert_eq!(plain(r"t\x.exe", Some(r"t\x.exe")), exe("x.exe"));
        assert_eq!(plain(r"D:\a\Отчёт.docx", Some(r"D:\a\Отчёт.docx")), None, "a full path to a document");
        assert_eq!(run_target(blender, Some(blender), "", "-b"), None, "args");
        assert!(same_file(r"C:\PROGRAM FILES\BLENDER 5.0\Blender.EXE", blender));
        assert!(same_file("D:/Ünï/ÄPP.exe", r"d:\ünï\äpp.EXE"));
        assert!(!same_file(r"C:\Program Files\Blender 4.2\blender.exe", blender));
        // a stub by its Store app's id, not its name; only as a bare name, and not with arguments
        let (sys_calc, wt) = (r"C:\Windows\System32\calc.exe", r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe");
        assert_eq!(plain("calc.exe", Some(sys_calc)), id(calc));
        assert_eq!(plain("CALC", Some(sys_calc)), id(calc));
        assert_eq!(plain("wt.exe", Some(wt)), id("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"));
        assert_eq!(plain("wt", Some(wt)), id("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"));
        assert_eq!(plain(r"D:\t\calc.exe", Some(r"D:\t\calc.exe")), file(r"D:\t\calc.exe"));
        assert_eq!(run_target("wt.exe", Some(wt), "-p x", ""), None);
    }

    #[test]
    fn picked_apps_save_what_the_steps_start() {
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        assert_eq!(installed_app_values(r"shell:AppsFolder\Chrome", chrome, ""), (chrome.to_string(), Some(chrome.to_string())), "an exe: its path for both");
        assert_eq!(installed_app_values(r"shell:AppsFolder\Chrome", r"C:\X\APP.EXE", "  "), (r"C:\X\APP.EXE".to_string(), Some(r"C:\X\APP.EXE".to_string())));
        let calc = r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(installed_app_values(calc, "", ""), (calc.to_string(), None), "a Store app: the Start menu's item, no Window");
        assert_eq!(
            installed_app_values(r"shell:AppsFolder\Chrome._crx_x", r"C:\G\chrome_proxy.exe", "--app-id=x"),
            (r"shell:AppsFolder\Chrome._crx_x".to_string(), None),
            "an exe with arguments"
        );
        let chm = r"shell:AppsFolder\{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\My Tool\help.chm";
        assert_eq!(installed_app_values(chm, r"C:\P\My Tool\help.chm", "").0, format!("\"{chm}\""), "a space: quoted");
        assert_eq!(installed_app_values(r"shell:AppsFolder\x", "notepad.exe", "").1, None, "a bare name isn't a target");

        let items = [calc, r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"];
        let tool = r"C:\Tools\launcher.exe";
        assert_eq!(open_app_values(tool, &items), (Some(tool.to_string()), Some(tool.to_string())), "its own path, never another launcher.exe's");
        let terminal = r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.21.3231.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe";
        assert_eq!(package_family(terminal).as_deref(), Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe"));
        assert_eq!(
            open_app_values(terminal, &items),
            (Some(items[1].to_string()), None),
            "a packaged app: its package's Start menu item for Run, nothing Window could start"
        );
        let paint = r"C:\Program Files\WindowsApps\Microsoft.Paint_11.2410.28.0_x64__8wekyb3d8bbwe\PaintApp\mspaint.exe";
        assert_eq!(open_app_values(paint, &items), (None, None), "a packaged app not installed for this user: nothing starts it");
        assert_eq!(package_family(r"C:\Program Files\WindowsApps\odd\x.exe"), None);
        assert_eq!(open_app_values("", &items), (None, None));
    }

    fn no_overlap(pos: &[(f32, f32)], sizes: &[(f32, f32)]) {
        for i in 0..pos.len() {
            for j in i + 1..pos.len() {
                let (a, b) = (pos[i], pos[j]);
                let (wa, ha) = sizes[i];
                let (wb, hb) = sizes[j];
                assert!((a.0 - b.0).abs() >= (wa + wb) / 2.0 - 0.01 || (a.1 - b.1).abs() >= (ha + hb) / 2.0 - 0.01, "{i} and {j} overlap: {a:?} {b:?}");
            }
        }
    }

    #[test]
    fn springs_overshoot_and_settle() {
        assert_eq!(spring(0.0, 380.0, 0.6), 0.0);
        let peak = (1..60).map(|i| spring(i as f32 * 10.0, 380.0, 0.6)).fold(0.0, f32::max);
        assert!(peak > 1.05 && peak < 1.2, "a little overshoot: {peak}");
        assert!((spring(1000.0, 380.0, 0.6) - 1.0).abs() < 0.002);
        assert!((1..60).all(|i| spring(i as f32 * 10.0, 300.0, 1.0) <= 1.0), "critically damped: no overshoot");
        let (len, keys) = spring_keys(380.0, 0.6);
        assert!((500..800).contains(&len), "{len} ms");
        assert_eq!(keys.last(), Some(&(1.0, 1.0)));
        assert!(keys.windows(2).all(|k| k[0].0 < k[1].0));

        let mut s = Spring2 { tx: 10.0, ..Default::default() };
        let mut steps = 0;
        while s.step(0.008, 350.0, 0.65) {
            steps += 1;
            assert!(steps < 500);
        }
        assert_eq!((s.x, s.y), (10.0, 0.0));
    }

    #[test]
    fn the_hovered_pill_leans_and_stretches() {
        let e = ELASTIC;
        let (outline, len) = stadium(150.0, 40.0, 160);
        assert!((len - (4.0 * 55.0 + 2.0 * std::f32::consts::PI * 20.0)).abs() < 0.01);
        assert!(outline.iter().all(|&(x, y, _)| {
            let qx = x.clamp(-55.0, 55.0);
            ((x - qx).hypot(y) - 20.0).abs() < 0.01
        }));
        // On the pill: it leans a little, nothing pulls
        let (lean, pull, anchor) = elastic_aim(&e, &outline, 150.0, 40.0, (10.0, 5.0));
        assert!(lean.0 > 0.0 && lean.0.hypot(lean.1) < 3.0);
        assert_eq!((pull, anchor), ((0.0, 0.0), None));
        // Far to the right: the lean stops at `lean`, the right end's edge stretches right, never past `stretch`
        let (lean, pull, anchor) = elastic_aim(&e, &outline, 150.0, 40.0, (900.0, 0.0));
        assert!((lean.0 - e.lean).abs() < 0.01 && lean.1.abs() < 0.01);
        assert!(pull.0 > 9.0 && pull.0 <= e.stretch && pull.1.abs() < 0.01);
        let a = anchor.unwrap();
        let moved = stretched(&outline, len, pull, a, e.width);
        let at = outline.iter().position(|p| p.2 == a).unwrap();
        assert!((moved[at].0 - outline[at].0 - pull.0).abs() < 1e-4, "the nearest point moves all the way");
        let far = outline.iter().position(|p| p.0 < -70.0).unwrap();
        assert!((moved[far].0 - outline[far].0).abs() < 0.01, "the far end stays");
        // An icon-only pill is a circle
        let (circle, _) = stadium(46.0, 46.0, 64);
        assert!(circle.iter().all(|&(x, y, _)| (x.hypot(y) - 23.0).abs() < 0.01));
        assert_eq!(nearest_at(&outline, (-900.0, 0.0)), outline.iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().2, "the left end");
    }

    #[test]
    fn the_hover_border_is_one_to_four_px_in_halves() {
        // Missing or not a number: the 1 px hairline; out of range: clamped; between halves: the nearest
        let cases = [
            (None, 1.0),
            (Some(f64::NAN), 1.0),
            (Some(1.0), 1.0),
            (Some(3.0), 3.0),
            (Some(2.5), 2.5),
            (Some(2.2), 2.0),
            (Some(2.3), 2.5),
            (Some(0.0), 1.0),
            (Some(-3.0), 1.0),
            (Some(9.0), 4.0),
        ];
        for (v, want) in cases {
            assert_eq!(hover_edge(v), want, "{v:?}");
        }
    }

    #[test]
    fn a_name_tag_sits_on_the_pills_outer_side() {
        // 46 px pills round (500, 500), a 100 x 28 tag 8 px off, on a big screen
        let (tag, gap, area) = ((100.0, 28.0), 8.0, (0.0, 0.0, 2000.0, 1000.0));
        let pill = |cx: f32, cy: f32| (cx - 23.0, cy - 23.0, 46.0, 46.0);
        let at = |cx: f32, cy: f32, line: Option<Line>| name_tag(pill(cx, cy), (500.0, 500.0), line, tag, gap, area, &[]);
        // A circle: right, left, above, below by the pill's angle, its near edge 8 px off, centred on the pill
        assert_eq!(at(600.0, 520.0, None), (631.0, 506.0), "right of a pill right of the centre");
        assert_eq!(at(400.0, 480.0, None), (269.0, 466.0), "left of one on the left");
        assert_eq!(at(510.0, 400.0, None), (460.0, 341.0), "above one above");
        assert_eq!(at(490.0, 600.0, None), (440.0, 631.0), "below one below");
        assert_eq!(at(570.0, 430.0, None), (601.0, 416.0), "a diagonal goes across");
        // A row: above, wherever the pill is; a column: right
        assert_eq!(at(600.0, 500.0, Some(Line::Row)), (550.0, 441.0), "a row's tag is above");
        assert_eq!(at(500.0, 650.0, Some(Line::Row)), (450.0, 591.0));
        assert_eq!(at(500.0, 400.0, Some(Line::Column)), (531.0, 386.0), "a column's tag is right");
        assert_eq!(at(400.0, 500.0, Some(Line::Column)), (431.0, 486.0));
    }

    #[test]
    fn a_name_tag_flips_or_is_clamped_to_stay_on_screen() {
        let (tag, gap, area) = ((100.0, 28.0), 8.0, (12.0, 12.0, 788.0, 588.0));
        let pill = |cx: f32, cy: f32| (cx - 23.0, cy - 23.0, 46.0, 46.0);
        let at = |cx: f32, cy: f32, centre: (f32, f32), line: Option<Line>| name_tag(pill(cx, cy), centre, line, tag, gap, area, &[]);
        // No room right of a pill at the right edge: left of it; none above a row at the top: below
        assert_eq!(at(740.0, 300.0, (640.0, 300.0), None), (609.0, 286.0), "flipped left");
        assert_eq!(at(400.0, 40.0, (400.0, 40.0), Some(Line::Row)), (350.0, 71.0), "flipped below");
        assert_eq!(at(100.0, 300.0, (200.0, 300.0), None), (131.0, 286.0), "flipped right");
        assert_eq!(at(400.0, 560.0, (400.0, 460.0), None), (350.0, 501.0), "flipped above");
        // Centred on a pill near a corner it would leave the screen: kept inside
        assert_eq!(at(40.0, 100.0, (40.0, 200.0), None), (12.0, 41.0), "above, kept off the left edge");
        assert_eq!(at(760.0, 20.0, (660.0, 20.0), None), (629.0, 12.0), "left, kept under the top edge");
        // Room on neither side: above it (across that axis), never over the pill itself
        let narrow = (12.0, 12.0, 190.0, 588.0);
        assert_eq!(name_tag(pill(100.0, 300.0), (60.0, 300.0), None, tag, gap, narrow, &[]), (50.0, 241.0));
    }

    // Beside another pill: the next side whose tag clears it by the gap, else slid along a side to clear it
    #[test]
    fn a_name_tag_never_covers_another_pill() {
        let (tag, gap, area) = ((100.0, 28.0), 8.0, (0.0, 0.0, 2000.0, 1000.0));
        let pill = |cx: f32, cy: f32| (cx - 23.0, cy - 23.0, 46.0, 46.0);
        let at = |cx: f32, cy: f32, others: &[(f32, f32, f32, f32)]| name_tag(pill(cx, cy), (500.0, 500.0), None, tag, gap, area, others);
        assert_eq!(at(600.0, 500.0, &[]), (631.0, 486.0), "right, outward");
        assert_eq!(at(600.0, 500.0, &[pill(660.0, 500.0)]), (469.0, 486.0), "a pill beyond it: left");
        assert_eq!(at(600.0, 500.0, &[pill(660.0, 500.0), pill(540.0, 500.0)]), (550.0, 441.0), "both: above (level with the centre: above first)");
        assert_eq!(at(600.0, 510.0, &[pill(660.0, 510.0), pill(540.0, 510.0)]), (550.0, 541.0), "below the centre: below first");
        // Boxed in on every side but right, where a pill sits a little low: the tag slides up off it, still beside its pill
        let boxed = [pill(600.0, 420.0), pill(600.0, 580.0), pill(520.0, 500.0), pill(660.0, 530.0)];
        assert_eq!(at(600.0, 500.0, &boxed), (631.0, 471.0));
    }

    // A rect new to the region is repainted, the old ones aren't; the same box twice moves, so Slint repaints it again
    #[test]
    fn repaint_box_covers_rects_new_to_the_region() {
        let (a, b, c) = ((10.0, 10.0, 40.0, 20.0), (100.0, 50.0, 30.0, 30.0), (0.0, 0.0, 0.0, 0.0));
        assert_eq!(repaint_box(&[], &[a, b], c), Some((9.0, 9.0, 122.0, 72.0)));
        assert_eq!(repaint_box(&[a], &[a, b], c), Some((99.0, 49.0, 32.0, 32.0)));
        assert_eq!(repaint_box(&[a, b], &[a], c), None, "a region that only shrinks shows nothing new");
        assert_eq!(repaint_box(&[a], &[a, c], c), None, "an empty rect adds nothing");
        let first = repaint_box(&[], &[b], c).unwrap();
        let again = repaint_box(&[], &[b], first).unwrap();
        assert_ne!(again, first);
        assert_eq!(again, (98.0, 48.0, 34.0, 34.0));
        assert_eq!(repaint_box(&[], &[b], again), Some(first));
    }

    // A status message that fits stays one line as wide as its text; a longer one wraps at the cap's width, 4 lines at most
    #[test]
    fn a_long_status_message_wraps() {
        assert_eq!(status_box(80.0, 32.0, 640.0, 17.0, 17.0), (112.0, 0), "fits: one line, its own width");
        assert_eq!(status_box(608.0, 32.0, 640.0, 17.0, 17.0), (640.0, 0), "exactly the cap still fits");
        assert_eq!(status_box(900.0, 32.0, 640.0, 17.0, 34.0), (640.0, 2), "wraps at the cap");
        assert_eq!(status_box(4200.0, 32.0, 640.0, 17.0, 17.0 * 8.0), (640.0, STATUS_LINES), "600 characters: 4 lines, the rest elided");
        assert_eq!(status_box(700.0, 32.0, 640.0, 17.0, 17.0), (640.0, 1), "one word too long: one line, elided");
    }

    // The status pill never stands on an open ring's pills while the screen has room beside them
    #[test]
    fn the_status_pill_stands_clear_of_an_open_ring() {
        let area = (12.0, 12.0, 1908.0, 1028.0);
        let at = |x: f32, y: f32, ring| clear_of((x, y, 200.0, 40.0), ring, 44.0, area);
        let ring = (800.0, 400.0, 300.0, 240.0);
        assert_eq!(at(960.0, 470.0, ring), (850.0, 316.0), "on the pills: over the ring");
        assert_eq!(at(850.0, 330.0, ring), (850.0, 316.0), "closer than the gap: a little higher");
        assert_eq!(at(850.0, 316.0, ring), (850.0, 316.0), "at the gap: it stays");
        assert_eq!(at(100.0, 100.0, ring), (100.0, 100.0), "far from the ring: it stays");
        assert_eq!(at(960.0, 100.0, (800.0, 20.0, 300.0, 240.0)), (850.0, 304.0), "a ring at the top: under it");
        assert_eq!(at(860.0, 500.0, (800.0, 20.0, 160.0, 1000.0)), (1004.0, 500.0), "a column as high as the screen: right of it");
        assert_eq!(at(1700.0, 500.0, (1740.0, 20.0, 160.0, 1000.0)), (1496.0, 500.0), "one at the right edge: left of it");
        assert_eq!(at(960.0, 500.0, (12.0, 12.0, 1896.0, 1016.0)), (860.0, 12.0), "no room on any side: over it, inside the area");
        assert_eq!(at(20.0, 420.0, (12.0, 400.0, 150.0, 240.0)), (12.0, 316.0), "a ring in the corner: still over it, inside the area");
    }

    // The ring's twin (settings/pills.js nameTagAt) places every pill's tag alike: tests/ring-hover-look.test.js reads the
    // same rows (formation, pill count | each pill's tag, top left from the ring's centre: 46 px icon-only pills of the
    // default look, a 100 x 28 tag 8 px off). A circle, row or column has room on its outer side, so the other pills
    // change nothing there; a grid's tags clear every pill but where a first-ring pill is boxed in on all sides
    #[test]
    fn name_tags_match_settings_js() {
        let rows = include_str!("../tests/fixtures/name-tag.txt");
        let (tag, gap, area) = ((100.0, 28.0), 8.0, (-1000.0, -1000.0, 1000.0, 1000.0));
        let num = |s: &str| s.parse::<f32>().unwrap();
        let mut seen = Vec::new();
        for row in rows.lines().filter(|l| !l.trim().is_empty()) {
            let [head, want] = row.split(" | ").collect::<Vec<_>>()[..] else { panic!("{row}") };
            let (form, n) = head.split_once(' ').unwrap();
            let look = RingLook { formation: RingLook::parse(form, None, None, None, None).formation, ..RingLook::default() };
            let widths = vec![look.icon_d(); n.parse().unwrap()];
            let line = ring_line(&widths, &look);
            let rects: Vec<_> = ring_layout(&widths, &look).into_iter().map(|(x, y)| (x - 23.0, y - 23.0, 46.0, 46.0)).collect();
            let want: Vec<(f32, f32)> = want.split(' ').map(|p| p.split_once(',').map(|(x, y)| (num(x), num(y))).unwrap()).collect();
            assert_eq!(rects.len(), want.len(), "{row}");
            for (i, (&r, w)) in rects.iter().zip(&want).enumerate() {
                let others: Vec<_> = rects.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, o)| *o).collect();
                let got = name_tag(r, (0.0, 0.0), line, tag, gap, area, &others);
                assert!((got.0 - w.0).abs() < 0.06 && (got.1 - w.1).abs() < 0.06, "{head}, pill {i}: {got:?}");
                if matches!(form, "circle" | "row" | "column") {
                    assert_eq!(got, name_tag(r, (0.0, 0.0), line, tag, gap, area, &[]), "{head}, pill {i}: as alone");
                }
                let covers = rects
                    .iter()
                    .enumerate()
                    .any(|(j, o)| j != i && (got.0 + 100.0).min(o.0 + 46.0) - got.0.max(o.0) > 0.01 && (got.1 + 28.0).min(o.1 + 46.0) - got.1.max(o.1) > 0.01);
                if covers {
                    seen.push(format!("{head} {i}"));
                }
            }
        }
        assert_eq!(seen, ["hexagon 10 1", "square 9 0", "square 10 0"], "boxed in: the least it can cover");
    }

    #[test]
    fn ring_motion_is_one_of_five_spring_by_default() {
        let names = ["today", "spring", "liquid", "frost", "orbit"];
        let all = [Motion::Today, Motion::Spring, Motion::Liquid, Motion::Frost, Motion::Orbit];
        assert_eq!(names.map(Motion::parse), all);
        assert_eq!(Motion::parse(""), Motion::Spring);
        assert_eq!(Motion::parse("Bounce"), Motion::Spring);
        assert_eq!(Motion::parse("still"), Motion::Spring, "Still is never a setting's");
    }

    // Under reduced motion every ring fades in place whatever its look; a pill only fades, never moves or scales
    #[test]
    fn reduced_motion_rings_only_fade() {
        for name in ["today", "spring", "liquid", "frost", "orbit", ""] {
            assert_eq!(ring_motion(name, false, true), Motion::Still, "{name}");
            assert_eq!(ring_motion(name, true, true), Motion::Still, "{name} sphere");
            assert_eq!(ring_motion(name, false, false), Motion::parse(name));
        }
        assert_eq!(ring_motion("orbit", true, false), Motion::Spring, "a sphere's own open, Spring's close");
        let (place, size) = ((0.0, -90.0), (150.0, 40.0));
        assert_eq!(ring_open_ms(Motion::Still, 1), ring_open_ms(Motion::Still, 10), "all at once");
        for t in [0.0, 30.0, 90.0, 179.0, 400.0] {
            let f = ring_open(Motion::Still, t, 5, place, size);
            assert_eq!((f.dx, f.dy, f.w, f.h, f.scale, f.pull, f.label.0, f.label.1), (0.0, 0.0, 150.0, 40.0, 1.0, 0.0, 0.0, 0.0), "{t}");
        }
        assert_eq!(ring_open(Motion::Still, 0.0, 0, place, size).opacity, 0.0);
        assert!(ring_open(Motion::Still, 90.0, 0, place, size).opacity > 0.5);
        let (len, keys) = ring_open_keys(Motion::Still, 6, 2, place, size);
        assert_eq!((len, keys.last().unwrap().1), (STILL_MS, PillFrame::rest(size)));
        assert_eq!(ring_open(Motion::Still, STILL_MS as f32, 0, place, size).label.2, 1.0, "every label in by the end");
    }

    // The hovered pill leans only with its kind's switch on (Magnetic pills, or Magnetic icons for an icon-only pill) and
    // the Reduce motion switch off (each read as a ring opens: show_ring)
    #[test]
    fn magnetic_hover_and_reduce_motion() {
        for icon_only in [false, true] {
            for (on, setting, lean) in [(true, false, true), (false, false, false), (true, true, false), (false, true, false)] {
                let motion = ring_motion("spring", false, setting);
                // its own switch decides, whatever the other kind's is
                let (magnet, icons) = if icon_only { (!on, on) } else { (on, !on) };
                assert_eq!(leans(magnet, icons, icon_only, motion), lean, "icon-only {icon_only}, its switch {on}, Reduce motion {setting}");
            }
        }
        let all = [Motion::Today, Motion::Spring, Motion::Liquid, Motion::Frost, Motion::Orbit, Motion::Still];
        assert!(all.iter().all(|&m| leans(true, false, false, m) == (m != Motion::Still) && !leans(false, true, false, m)), "every motion but Still leans");
        assert!(all.iter().all(|&m| leans(false, true, true, m) == (m != Motion::Still) && !leans(true, false, true, m)), "an icon-only pill alike");
    }

    #[test]
    fn ring_open_takes_its_ms_whatever_the_motion_and_pill_count() {
        // Spring's own length for 6 pills by default, so a stock ring keeps its timing
        assert_eq!((RING_MS, speed_ms(Motion::Spring, None)), (ring_open_ms(Motion::Spring, 6), 740));
        let spring = ring_open_ms(Motion::Spring, 6);
        assert_eq!([None, Some(740.0), Some(f64::NAN)].map(|ms| ring_speed(ms, spring)), [1.0; 3]);
        assert_eq!([Some(370.0), Some(10.0), Some(9000.0)].map(|ms| ring_speed(ms, spring)), [2.0, 7.4, 740.0 / 1500.0]);
        // Every motion and pill count opens in exactly the ms (a full square's 48 too, however many staggers)
        for m in [Motion::Today, Motion::Spring, Motion::Liquid, Motion::Frost, Motion::Orbit] {
            for n in [1, 6, 12, 36, 48] {
                let natural = ring_open_ms(m, n);
                assert_eq!(at_speed(natural, ring_speed(Some(500.0), natural)), 500, "{m:?} {n}");
            }
        }
        assert_eq!((at_speed(380, 1.0), at_speed(380, 2.0), at_speed(200, 0.5)), (380, 190, 400));
        // An older speed: the motion's 6-pill open at that pace, in 10s (50–200 %, else 100 %)
        assert_eq!([Some(140.0), Some(50.0), Some(10.0), None].map(|s| speed_ms(Motion::Orbit, s)), [530, 1480, 1480, 740]);
        assert_eq!((speed_ms(Motion::Today, Some(200.0)), speed_ms(Motion::Frost, Some(f64::NAN))), (150, 450));
    }

    #[test]
    fn easing_curves_run_from_0_to_1() {
        for c in [EASE, FALL] {
            assert_eq!((bezier(c, -1.0), bezier(c, 0.0), bezier(c, 1.0), bezier(c, 2.0)), (0.0, 0.0, 1.0, 1.0));
            assert!((1..100).all(|i| bezier(c, i as f32 / 100.0) <= bezier(c, (i + 1) as f32 / 100.0)), "it never goes back");
        }
        assert!(bezier(EASE, 0.25) > 0.7, "ease: most of the way early");
        assert!(bezier(FALL, 0.5) < 0.25, "fall: slow, then fast");
    }

    #[test]
    fn every_ring_motion_opens_from_nothing_to_rest() {
        let all = [Motion::Today, Motion::Spring, Motion::Liquid, Motion::Frost, Motion::Orbit];
        let (place, size) = ((127.0, 0.0), (150.0, 40.0));
        for m in all {
            for order in 0..6 {
                let f = ring_open(m, 0.0, order, place, size);
                assert_eq!((f.opacity, f.label.2), (0.0, 0.0), "{m:?} {order}: nothing shows at first");
                let end = ring_open_ms(m, 6) as f32;
                let f = ring_open(m, end, order, place, size);
                let near = |a: f32, b: f32| (a - b).abs() < 0.5;
                assert!(near(f.dx, 0.0) && near(f.dy, 0.0) && near(f.w, 150.0) && near(f.h, 40.0), "{m:?} {order}: in place at the end: {f:?}");
                assert!((f.scale - 1.0).abs() < 0.005 && f.opacity == 1.0 && f.label.2 == 1.0 && f.pull.abs() < 0.5, "{m:?} {order}: {f:?}");
            }
            // Key frames: from 0 to the length, the last one exactly at rest
            let (len, keys) = ring_open_keys(m, 6, 2, place, size);
            assert_eq!((len, keys[0].0, keys.last().map(|k| k.1)), (ring_open_ms(m, 6), 0.0, Some(PillFrame::rest(size))));
            assert!(keys.windows(2).all(|k| k[0].0 < k[1].0) && keys.len() as u32 >= len / 16);
            // Drawn again in place: the rest of the open from where it is, or at rest once it has opened
            assert_eq!(ring_open_keys_from(m, 6, 2, place, size, 0.0), (len, keys.clone()));
            let (rest, from) = ring_open_keys_from(m, 6, 2, place, size, 100.0);
            assert_eq!((rest, from[0], from.last().map(|k| k.1)), (len - 100, (0.0, ring_open(m, 100.0, 2, place, size)), Some(PillFrame::rest(size))));
            assert!(from.windows(2).all(|k| k[0].0 < k[1].0 && k[1].0 <= 1.0));
            assert_eq!(ring_open_keys_from(m, 6, 2, place, size, len as f32 + 5.0), (0, vec![(0.0, PillFrame::rest(size))]));
        }
        // Spring: from the 40 px circle on the cursor at .85, 20 ms apart, the label with the glass; it overshoots
        let f = ring_open(Motion::Spring, 0.0, 0, place, size);
        assert_eq!((f.dx, f.w, f.h, f.scale), (-127.0, SEED, SEED, 0.85));
        assert_eq!(ring_open(Motion::Spring, 120.0, 1, place, size), ring_open(Motion::Spring, 100.0, 0, place, size));
        let f = ring_open(Motion::Spring, 200.0, 0, place, size);
        assert_eq!((f.label.0, f.label.1), (f.dx, f.dy));
        assert!((0..60).any(|i| ring_open(Motion::Spring, i as f32 * 10.0, 0, place, size).dx > 1.0), "past its place a little");
        // Today: straight out, no stagger in the move, its fade 15 ms apart; the label with the glass, in once it's grown
        assert_eq!(ring_open(Motion::Today, 150.0, 0, place, size).dx, ring_open(Motion::Today, 150.0, 5, place, size).dx);
        let f = ring_open(Motion::Today, 150.0, 0, place, size);
        assert!(f.dx < 0.0 && f.dx > -127.0 && f.label.0 == f.dx && f.opacity > ring_open(Motion::Today, 150.0, 5, place, size).opacity);
        assert_eq!(ring_open(Motion::Today, 40.0, 0, place, size).label.2, 0.0);
        assert!(ring_open(Motion::Today, 40.0, 0, place, size).w > 90.0);
        // Liquid: all together; the edge facing the cursor trails as it flies, flips forward on the overshoot, never
        // past the glass's room
        assert_eq!(ring_open(Motion::Liquid, 200.0, 0, place, size), ring_open(Motion::Liquid, 200.0, 5, place, size));
        let pulls: Vec<f32> = (0..80).map(|i| ring_open(Motion::Liquid, i as f32 * 10.0, 0, place, size).pull).collect();
        assert!(pulls.iter().any(|&p| p > 8.0) && pulls.iter().any(|&p| p < -0.5) && pulls.iter().all(|p| p.abs() <= LIQUID_PULL));
        // Frost: in place, frosting in from .96, the label rising 4 px, 25 ms apart
        let f = ring_open(Motion::Frost, 100.0, 0, place, size);
        assert!(f.dx == 0.0 && f.dy == 0.0 && f.w == 150.0 && f.scale > 0.96 && f.scale < 1.0 && f.label.1 > 0.0 && f.label.1 < 4.0);
        assert_eq!(ring_open(Motion::Frost, 125.0, 1, place, size), f);
        // Orbit: from 40° back along the ring and 55 % of the distance, narrower; the label with the glass
        let f = ring_open(Motion::Orbit, 0.0, 0, place, size);
        let (cx, cy) = (127.0 + f.dx, f.dy);
        assert!((cy.atan2(cx) + 40f32.to_radians()).abs() < 1e-4 && (cx.hypot(cy) - 0.55 * 127.0).abs() < 1e-3);
        assert!((f.w - 70.0).abs() < 1e-3 && f.label.0 == f.dx);
        // An icon-only circle stays round as it swings in
        assert_eq!(ring_open(Motion::Orbit, 0.0, 0, place, (46.0, 46.0)).w, 46.0);
    }

    #[test]
    fn orbit_and_liquid_close_as_drawn() {
        let (place, size) = ((0.0, -74.0), (150.0, 40.0));
        // Orbit: from rest it swings on 35° and in to 65 %, narrowing to 90 px, gone at the end
        let (len, keys) = orbit_close(&PillFrame::rest(size), place, size);
        assert_eq!(len, ORBIT_CLOSE);
        assert!(keys[0].0 > 0.0 && keys.windows(2).all(|k| k[0].0 < k[1].0));
        let (at, f) = *keys.last().unwrap();
        let (cx, cy) = (f.dx, -74.0 + f.dy);
        assert!(at == 1.0 && f.opacity == 0.0 && (f.w - 90.0).abs() < 1e-3);
        assert!((cy.atan2(cx) - ((-74f32).atan2(0.0) + 35f32.to_radians())).abs() < 1e-4 && (cx.hypot(cy) - 0.65 * 74.0).abs() < 1e-3);
        // From a pill still swinging in: from where it is
        let from = ring_open(Motion::Orbit, 60.0, 0, place, size);
        let (_, keys) = orbit_close(&from, place, size);
        assert!((keys[0].1.dx - from.dx).abs() < 2.0 && keys[0].1.opacity <= from.opacity);
        // Liquid: the edge reaches for the cursor while the pill waits, then both go in to the circle
        assert_eq!(liquid_reach(0.0, size), (150.0, 40.0, 0.0));
        let (w, _, pull) = liquid_reach(120.0, size);
        assert_eq!((w, pull), (150.0, LIQUID_PULL));
        let (w, h, pull) = liquid_reach(320.0, size);
        assert_eq!((w, h, pull), (SEED, SEED, 0.0));
        // Its glass as key frames: still and whole while the edge reaches; at 280 ms 40 % of the way in and still 3/4
        // there (it fades straight, not eased); at the end the circle on the cursor at .9, gone
        let (len, keys) = liquid_close(&PillFrame::rest(size), place);
        assert!(len == LIQUID_CLOSE && keys[0].0 > 0.0 && keys.windows(2).all(|k| k[0].0 < k[1].0));
        let at = |ms: f32| keys.iter().min_by(|a, b| (a.0 - ms / 340.0).abs().total_cmp(&(b.0 - ms / 340.0).abs())).unwrap().1;
        let f = at(120.0);
        assert!(f.dy.abs() < 0.5 && (f.w - 150.0).abs() < 0.5 && f.opacity == 1.0);
        let f = at(280.0);
        assert!(f.dy > 0.3 * 74.0 && f.dy < 0.5 * 74.0 && f.opacity > 0.7 && f.opacity < 0.8, "{f:?}");
        let (_, f) = *keys.last().unwrap();
        assert!((f.dy - 74.0).abs() < 1e-3 && f.dx == 0.0 && (f.w, f.h, f.opacity) == (SEED, SEED, 0.0) && (f.scale - 0.9).abs() < 1e-6);
        // From a pill still flying out: from where it is, as see-through as it was
        let from = ring_open(Motion::Liquid, 100.0, 0, place, size);
        let (_, keys) = liquid_close(&from, place);
        assert!((keys[0].1.dy - from.dy).abs() < 0.5 && keys[0].1.opacity == from.opacity);
    }

    // A pill as the ring draws it: a stadium, a flat run ±a through its centre grown by r (an icon-only one a circle);
    // how far its edge is from the centre, and two pills' edges from each other
    fn pill_shape(w: f32, look: &RingLook) -> (f32, f32) {
        if w < look.w {
            (0.0, w / 2.0)
        } else {
            ((w - look.h) / 2.0, look.h / 2.0)
        }
    }
    fn edge_out(p: (f32, f32), s: (f32, f32)) -> f32 {
        (p.0.abs() - s.0).max(0.0).hypot(p.1) - s.1
    }
    fn edges_apart(p: (f32, f32), s: (f32, f32), q: (f32, f32), t: (f32, f32)) -> f32 {
        ((p.0 - q.0).abs() - s.0 - t.0).max(0.0).hypot(p.1 - q.1) - s.1 - t.1
    }

    // The circle holds: every pill's edge on one round middle, TAP_R + gap out at least and, from 5 pills, half a pill's
    // width plus half its height (fewer ramp up to it), the look's Middle share of that; neighbours an even gap apart, at
    // least the gap, and no two pills nearer; the middle is at its least or the gap is (as tight as it holds). Distance
    // pushes pills off the middle, so with it only the clearances hold.
    fn circle_holds(pos: &[(f32, f32)], widths: &[f32], look: &RingLook) -> Result<(), String> {
        let n = pos.len();
        let s: Vec<(f32, f32)> = widths.iter().map(|w| pill_shape(*w, look)).collect();
        let out: Vec<f32> = (0..n).map(|i| edge_out(pos[i], s[i])).collect();
        let next: Vec<f32> = (0..n).map(|i| edges_apart(pos[i], s[i], pos[(i + 1) % n], s[(i + 1) % n])).collect();
        let lo = |v: &[f32]| v.iter().fold(f32::INFINITY, |m, x| m.min(*x));
        let hi = |v: &[f32]| v.iter().fold(f32::NEG_INFINITY, |m, x| m.max(*x));
        let (g, clear) = (look.gap, TAP_R + look.gap);
        if lo(&out) < clear - 0.01 {
            return Err(format!("an edge {} from the centre", lo(&out)));
        }
        for i in 0..n {
            for j in i + 1..n {
                if edges_apart(pos[i], s[i], pos[j], s[j]) < g - 0.01 {
                    return Err(format!("{i} and {j} nearer than the gap"));
                }
            }
        }
        if look.distance > 0.0 || n == 1 {
            return Ok(());
        }
        let ramp = (n - 1).min(4) as f32 / 4.0 * look.middle.share() as f32;
        let least = clear.max(ramp * widths.iter().zip(&s).fold(0.0f32, |m, (w, s)| m.max(w / 2.0 + s.1)));
        if hi(&out) - lo(&out) > 0.05 {
            return Err(format!("the middle isn't round: edges {} to {} out", lo(&out), hi(&out)));
        }
        // (round pills among wide ones can't always be even: a wide pill sliding along the flat bottom of the middle's
        // track keeps its gap to one on the side for a while, so the walk leaps; every gap is then at least the even one)
        let same = widths.iter().all(|w| *w == widths[0]);
        if same && n > 2 && hi(&next) - lo(&next) > 0.05 {
            return Err(format!("uneven gaps: {} to {}", lo(&next), hi(&next)));
        }
        if lo(&out) < least - 0.01 || ((lo(&out) - least).abs() > 0.05 && (lo(&next) - g).abs() > 0.05) {
            return Err(format!("the middle {} (least {least}), the gap {} (the look's {g})", lo(&out), lo(&next)));
        }
        Ok(())
    }

    // The ring's order is its pills clockwise by slot: a slot is a rank, the count decides where they sit
    #[test]
    fn ring_slots_rank_clockwise() {
        assert_eq!(SLOTS.map(slot_rank), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!((slot_rank("top-right"), slot_rank("left"), slot_rank("top-left"), slot_rank("tenth"), slot_rank("nowhere")), (1, 6, 7, 9, SLOT_MAX));
        // past 10 by number, written plainly; anything else after them all
        assert_eq!(["11", "12", "48"].map(slot_rank), [10, 11, 47]);
        assert_eq!(["10", "5", "49", "011", "+11", " 11", ""].map(slot_rank), [SLOT_MAX; 7]);
        assert!((0..SLOT_MAX).all(|i| slot_rank(&slot_name(i)) == i));
    }

    // The caps and names Settings uses too (settings/base.js RING_CAPS, CLOCKWISE; tests/fixtures/ring-caps.json)
    #[test]
    fn ring_caps_match_settings_js() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/ring-caps.json")).unwrap();
        let caps = v["caps"].as_object().unwrap();
        assert_eq!(caps.len(), 6);
        for (name, max) in caps {
            let f = RingLook::parse(name, None, None, None, None).formation;
            assert!(name == "circle" || f != Formation::Circle, "{name}");
            assert_eq!(Some(ring_max(f) as u64), max.as_u64(), "{name}");
        }
        let slots: Vec<String> = v["slots"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
        assert_eq!(slots, (0..SLOT_MAX).map(slot_name).collect::<Vec<_>>());
    }

    #[test]
    fn ring_collapses_at_any_pill_count() {
        const W: f32 = 150.0;
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.1 && (a.1 - b.1).abs() < 0.1;
        let circle = RingLook::default();
        // The circle at the defaults: 8 one at the top and at 3, 6 and 9 o'clock, three stacked either side round a round
        // middle 95 out; 5 one at the top (tests/settings-ring.test.js checks the same spots)
        let pos = ring_layout(&[W; 8], &circle);
        assert!(near(pos[0], (0.0, -115.0)) && near(pos[1], (150.2, -64.5)) && near(pos[2], (170.0, 0.0)) && near(pos[7], (-150.2, -64.5)), "{pos:?}");
        let pos = ring_layout(&[W; 5], &circle);
        assert!(near(pos[0], (0.0, -115.0)) && near(pos[1], (168.9, -15.8)) && near(pos[2], (112.7, 99.5)), "{pos:?}");
        let tight = RingLook { w: 140.0, gap: 4.0, ..circle };
        let looks = [
            circle,
            tight,
            RingLook { middle: Middle::Medium, ..tight },
            RingLook { middle: Middle::Snug, ..tight },
            RingLook { middle: Middle::Snug, ..circle },
        ];
        for look in looks {
            for n in 1..=SLOTS.len() {
                let pos = ring_layout(&vec![look.w; n], &look);
                let at = format!("{look:?} {n}: {pos:?}");
                assert_eq!(pos.len(), n, "{at}");
                // Symmetric about the up-down line; 2, 6 and 10: a pair either side of the top, highest; else one pill at the top
                assert!(pos.iter().all(|p| pos.iter().any(|q| near(*q, (-p.0, p.1)))), "{at}");
                let top = pos.iter().fold(f32::INFINITY, |m, p| m.min(p.1));
                if n % 4 == 2 {
                    assert!(pos[0].0 > 0.0 && near(pos[n - 1], (-pos[0].0, pos[0].1)) && (pos[0].1 - top).abs() < 0.1, "{at}");
                } else {
                    assert!(pos[0].0.abs() < 0.01 && (pos[0].1 - top).abs() < 0.01 && pos.iter().filter(|p| p.1 - top < 0.1).count() == 1, "{at}");
                }
                // an even count has a pill at 3 and at 9 o'clock, the widest out
                let wide = pos.iter().fold(0.0f32, |m, p| m.max(p.0.abs()));
                assert!(n % 2 == 1 || pos.iter().filter(|p| p.1.abs() < 0.01 && wide - p.0.abs() < 0.01).count() == 2, "{at}");
                // In ring order: clockwise from the top
                let turn: Vec<f32> = pos.iter().map(|p| p.0.atan2(-p.1).rem_euclid(std::f32::consts::TAU)).collect();
                assert!(turn.windows(2).all(|t| t[0] < t[1]), "{at}");
                // A round middle, even gaps, as tight as it holds
                circle_holds(&pos, &vec![look.w; n], &look).map_err(|e| format!("{at}: {e}")).unwrap();
            }
        }
        // The middle and the gaps hold at the slider extremes (settings/rings.js LOOK_LIMITS), text pills and icon-only
        // ones (circles) alike, and a mix of the two, at any count
        for w in [100.0, 150.0, 220.0] {
            for h in [30.0, 40.0, 56.0] {
                for gap in [4.0, 12.0, 40.0] {
                    for distance in [0.0, 120.0] {
                        let look = RingLook { w, h, gap, distance, ..RingLook::default() };
                        let d = look.icon_d();
                        for n in 1..=SLOTS.len() {
                            let mix: Vec<f32> = (0..n).map(|i| if i % 3 == 0 { d } else { w }).collect();
                            for widths in [vec![w; n], vec![d; n], mix] {
                                let pos = ring_layout(&widths, &look);
                                circle_holds(&pos, &widths, &look).map_err(|e| format!("{look:?} {widths:?}: {e}: {pos:?}")).unwrap();
                            }
                        }
                    }
                }
            }
        }
    }

    // A row (icons only) and a column: one line through the centre, centred on it, the gap apart, in ring order
    #[test]
    fn ring_row_and_column_line_up_through_the_centre() {
        const W: f32 = 150.0;
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        let row = RingLook { formation: Formation::Row, ..RingLook::default() };
        let col = RingLook { formation: Formation::Column, ..RingLook::default() };
        let d = row.icon_d();
        assert_eq!(ring_layout(&[d; 3], &row), [(-58.0, 0.0), (0.0, 0.0), (58.0, 0.0)]);
        assert_eq!(ring_layout(&[d; 2], &row), [(-29.0, 0.0), (29.0, 0.0)]);
        assert_eq!(ring_layout(&[W; 2], &col), [(0.0, -26.0), (0.0, 26.0)]);
        assert_eq!(ring_layout(&[d; 3], &col), [(0.0, -58.0), (0.0, 0.0), (0.0, 58.0)]);
        // A column of text pills and circles: each as tall as it is, the gap apart
        assert_eq!(ring_layout(&[W, d, W], &col), [(0.0, -55.0), (0.0, 0.0), (0.0, 55.0)]);
        for (look, w, h, line) in [(row, d, d, Line::Row), (col, W, 40.0, Line::Column), (col, d, d, Line::Column)] {
            for n in 1..=SLOTS.len() {
                let pos = ring_layout(&vec![w; n], &look);
                let at = format!("{line:?} {w} {n}: {pos:?}");
                assert_eq!(ring_line(&vec![w; n], &look), Some(line), "{at}");
                // On the line, in order, neighbours exactly the gap apart, symmetric about the centre
                let (along, across): (Vec<f32>, Vec<f32>) = pos.iter().map(|p| if line == Line::Row { (p.0, p.1) } else { (p.1, p.0) }).unzip();
                let len = if line == Line::Row { w } else { h };
                assert!(across.iter().all(|a| *a == 0.0), "{at}");
                assert!(along.windows(2).all(|p| near(p[1] - p[0], len + look.gap)), "{at}");
                assert!(near(along[0], -along[n - 1]), "{at}");
                // odd: the middle pill on the cursor; even: the cursor in the middle gap
                if n % 2 == 1 {
                    assert!(near(along[n / 2], 0.0), "{at}");
                } else {
                    assert!(near(along[n / 2], (len + look.gap) / 2.0), "{at}");
                }
                no_overlap(&pos, &vec![(w, h); n]);
            }
        }
        // 10 circles in a row: 568 px from end to end
        let pos = ring_layout(&[d; 10], &row);
        assert!(near(pos[9].0 + d / 2.0 - (pos[0].0 - d / 2.0), 568.0), "{pos:?}");
        // A row with a text pill in it is the circle; the setting stays a row
        let mix = [d, W, d];
        assert_eq!(ring_line(&mix, &row), None);
        assert_eq!(ring_layout(&mix, &row), ring_layout(&mix, &RingLook { formation: Formation::Circle, ..row }));
        assert_eq!(ring_line(&[W; 3], &RingLook::default()), None);
        // A row or a column ignores the distance (Settings hides From the centre there), its fallback circle too; the
        // circle and the sphere keep it
        for (look, widths) in [(row, vec![d; 2]), (col, vec![W; 3]), (col, vec![d; 4]), (row, mix.to_vec())] {
            let far = RingLook { distance: 20.0, ..look };
            assert_eq!(far.spread(), 0.0);
            assert_eq!(ring_layout(&widths, &far), ring_layout(&widths, &look), "{look:?} {widths:?}");
        }
        assert_eq!(ring_layout(&[d; 2], &RingLook { distance: 20.0, ..row }), [(-29.0, 0.0), (29.0, 0.0)]);
        let circle = RingLook::default();
        assert_ne!(ring_layout(&[W; 3], &RingLook { distance: 20.0, ..circle }), ring_layout(&[W; 3], &circle));
        assert_eq!([Formation::Circle, Formation::Sphere].map(|formation| RingLook { formation, distance: 20.0, ..circle }.spread()), [20.0; 2]);
    }

    // A hexagon and a square (icons only): cells round an empty middle cell one icon across, neighbours the gap apart,
    // the first ring (6 / 8) clockwise from the top, then the second (12 / 16), then the third (18 / 24), each from the top
    #[test]
    fn ring_hexagon_and_square_fill_cells_round_an_empty_middle() {
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
        let hex = RingLook { formation: Formation::Hexagon, ..RingLook::default() };
        let square = RingLook { formation: Formation::Square, ..RingLook::default() };
        let d = hex.icon_d();
        let s = d + hex.gap;
        let (x, y) = (s * 3f32.sqrt() / 2.0, s / 2.0);
        let want_hex = [(0.0, -s), (x, -y), (x, y), (0.0, s), (-x, y), (-x, -y), (0.0, -2.0 * s), (x, -3.0 * y), (2.0 * x, -s), (2.0 * x, 0.0)];
        let want_square = [(0.0, -s), (s, -s), (s, 0.0), (s, s), (0.0, s), (-s, s), (-s, 0.0), (-s, -s), (0.0, -2.0 * s), (s, -2.0 * s)];
        for (look, want, first) in [(hex, &want_hex, 6), (square, &want_square, 8)] {
            let pos = ring_layout(&[d; 10], &look);
            assert!(pos.iter().zip(want).all(|(a, b)| near(*a, *b)), "{:?}: {pos:?}", look.formation);
            // the first ring is symmetric about the centre and either side of the top
            let ring = &pos[..first];
            assert!(
                ring.iter().all(|p| ring.iter().any(|q| near(*q, (-p.0, -p.1))) && ring.iter().any(|q| near(*q, (-p.0, p.1)))),
                "{:?}: {ring:?}",
                look.formation
            );
            // a full one ring by ring, clockwise from the top, the top cell first, each next cell a step on (its last one a
            // step from its first)
            let turn = |p: &(f32, f32)| p.0.atan2(-p.1).rem_euclid(std::f32::consts::TAU);
            let full = ring_layout(&vec![d; ring_max(look.formation)], &look);
            assert_eq!(full.len(), first * 6);
            for k in 1..=3 {
                let ring = &full[first * k * (k - 1) / 2..first * k * (k + 1) / 2];
                let at = format!("{:?} ring {k}: {ring:?}", look.formation);
                assert!(near(ring[0], (0.0, -s * k as f32)) && ring.windows(2).all(|p| turn(&p[0]) < turn(&p[1])), "{at}");
                let step = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).hypot(a.1 - b.1) - s).abs() < 0.01;
                assert!(ring.windows(2).all(|p| step(p[0], p[1])) && step(ring[ring.len() - 1], ring[0]), "{at}");
            }
        }
        // At the sliders' extremes, every count: on its grid, no two icons nearer than the gap, the middle cell empty, the
        // distance ignored, the first count's cells kept as more come
        for h in [30.0, 40.0, 56.0] {
            for gap in [4.0, 12.0, 40.0] {
                for formation in [Formation::Hexagon, Formation::Square] {
                    let look = RingLook { formation, h, gap, distance: 120.0, ..RingLook::default() };
                    let d = look.icon_d();
                    let all = ring_layout(&vec![d; ring_max(formation)], &look);
                    for n in 1..=ring_max(formation) {
                        let pos = ring_layout(&vec![d; n], &look);
                        let at = format!("{formation:?} h {h} gap {gap}, {n}: {pos:?}");
                        assert!(ring_grid(&vec![d; n], &look).is_some() && pos[..] == all[..n], "{at}");
                        assert!(pos.iter().all(|p| p.0.hypot(p.1) >= d + gap - 0.01), "the middle is empty: {at}");
                        for i in 0..n {
                            for j in i + 1..n {
                                assert!((pos[i].0 - pos[j].0).hypot(pos[i].1 - pos[j].1) >= d + gap - 0.01, "{i}/{j}: {at}");
                            }
                        }
                    }
                    // a cell's nearest neighbour touches it with the gap between
                    let least = (1..10).map(|j| (all[0].0 - all[j].0).hypot(all[0].1 - all[j].1)).fold(f32::INFINITY, f32::min);
                    assert!((least - d - gap).abs() < 0.01, "{formation:?} h {h} gap {gap}: {least}");
                }
            }
        }
        // A text pill among them: the circle (the setting stays); past 10, more than the circle holds, still the grid, its
        // step the text pill's width and the gap, nothing overlapping
        let mix = [d, hex.w, d];
        assert_eq!((ring_grid(&mix, &hex), ring_layout(&mix, &hex)), (None, ring_layout(&mix, &RingLook { formation: Formation::Circle, ..hex })));
        assert_eq!((ring_line(&[d; 3], &hex), ring_line(&[d; 3], &square)), (None, None));
        for look in [hex, square] {
            let ten: Vec<f32> = (0..10).map(|i| if i == 4 { hex.w } else { d }).collect();
            assert_eq!(ring_grid(&ten, &look), None);
            for n in [11, 12, ring_max(look.formation)] {
                let mix: Vec<f32> = (0..n).map(|i| if i == 4 { hex.w } else { d }).collect();
                let pos = ring_layout(&mix, &look);
                assert!(ring_grid(&mix, &look).is_some() && near(pos[0], (0.0, -(hex.w + hex.gap))), "{:?} {n}: {pos:?}", look.formation);
                no_overlap(&pos, &mix.iter().map(|&w| (w, if w < look.w { w } else { look.h })).collect::<Vec<_>>());
            }
        }
    }

    // A grid's pick: the pill whose centre is nearest the pointer outside the dead zone; dragging past an outer pill picks
    // it, past an inner one with another beyond it doesn't (dragging on reaches that one)
    #[test]
    fn a_grid_picks_the_nearest_pill() {
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let hex = RingLook { formation: Formation::Hexagon, ..RingLook::default() };
        let d = hex.icon_d();
        let pos = ring_layout(&[d; 8], &hex);
        let pills: Vec<PickPill> =
            pos.iter().map(|&(x, y)| PickPill { rect: (500.0 + x - d / 2.0, 500.0 + y - d / 2.0, d, d), folder: false, hover: true, hover_ms: 300 }).collect();
        let pick = RingPick { past: 40.0, ..RingPick::default() };
        let mut p = RingPicker::new(pick, (500.0, 500.0), 26.0, pills, false, None, t0).on_grid(true);
        assert_eq!(p.step((510.0, 505.0), ms(0)).hovered, None, "the dead zone");
        for (i, &(x, y)) in pos.iter().enumerate() {
            assert_eq!(p.step((500.0 + x + 3.0, 500.0 + y - 2.0), ms(10 + i as u64)).hovered, Some(i), "over pill {i}");
        }
        // between the top pill (0, -58) and the outer top one (0, -116): the nearer
        assert_eq!(p.step((500.0, 500.0 - 80.0), ms(100)).hovered, Some(0));
        assert_eq!(p.step((500.0, 500.0 - 95.0), ms(110)).hovered, Some(6));
        // past the outer top pill: picked; past the lower right pill (nothing beyond it): picked
        assert_eq!(p.step((500.0, 500.0 - 116.0 - d / 2.0 - 41.0), ms(120)).act, Some(PickAct::Pick(6)));
        let (x, y) = pos[2];
        let k = (x.hypot(y) + d / 2.0 + 41.0) / x.hypot(y);
        assert_eq!(p.step((500.0 + x * k, 500.0 + y * k), ms(130)).act, Some(PickAct::Pick(2)));
        // with a small past (under half the gap) the top pill still isn't dragged past: the outer one lies beyond it
        let wide = RingLook { gap: 40.0, ..hex };
        let pos = ring_layout(&[d; 7], &wide);
        let pills: Vec<PickPill> =
            pos.iter().map(|&(x, y)| PickPill { rect: (500.0 + x - d / 2.0, 500.0 + y - d / 2.0, d, d), folder: false, hover: true, hover_ms: 300 }).collect();
        let mut p = RingPicker::new(RingPick { past: 10.0, ..RingPick::default() }, (500.0, 500.0), 26.0, pills, false, None, t0).on_grid(true);
        let top = -pos[0].1 + d / 2.0 + 12.0;
        assert_eq!(p.step((500.0, 500.0 - top), ms(0)), PickStep { hovered: Some(0), dwell: None, act: None, back: false });
    }

    // The Settings page's ring is this one: settings/rings.js ringLayout gives the same spots (tests/settings-ring.test.js reads
    // the same rows: formation w h gap distance [middle] | the pills' widths | their centres, to 0.1 px)
    #[test]
    fn ring_layout_matches_settings_js() {
        let rows = include_str!("../tests/fixtures/ring-layout.txt");
        let mut n = 0;
        for row in rows.lines().filter(|l| !l.trim().is_empty()) {
            let [look, widths, want] = row.split(" | ").collect::<Vec<_>>()[..] else { panic!("{row}") };
            let v: Vec<&str> = look.split(' ').collect();
            let num = |s: &str| s.parse::<f32>().unwrap();
            let formation = RingLook::parse(v[0], None, None, None, None).formation;
            let middle = Middle::parse(v.get(5).copied().unwrap_or(""));
            let look = RingLook { formation, w: num(v[1]), h: num(v[2]), gap: num(v[3]), distance: num(v[4]), middle };
            let widths: Vec<f32> = widths.split(',').map(num).collect();
            let want: Vec<(f32, f32)> = want.split(' ').map(|p| p.split_once(',').map(|(x, y)| (num(x), num(y))).unwrap()).collect();
            let got = ring_layout(&widths, &look);
            assert!(got.len() == want.len() && got.iter().zip(&want).all(|(a, b)| (a.0 - b.0).abs() < 0.06 && (a.1 - b.1).abs() < 0.06), "{row}: {got:?}");
            n += 1;
        }
        assert!(n >= 40, "{n} rows");
    }

    #[test]
    fn ring_look_parses_with_limits() {
        assert_eq!(RingLook::parse("", None, None, None, None), RingLook::default());
        let l = RingLook::parse("column", Some(500.0), Some(10.0), Some(f64::NAN), Some(20.0));
        assert_eq!((l.formation, l.w, l.h, l.gap, l.distance), (Formation::Column, 220.0, 30.0, 12.0, 20.0));
        // An unknown formation (rows, diamond): the circle
        assert_eq!(
            (RingLook::parse("rows", None, None, None, None).formation, RingLook::parse("diamond", None, None, None, None).formation),
            (Formation::Circle, Formation::Circle)
        );
        assert_eq!(RingLook::parse("classic", Some(180.0), None, None, None), RingLook { w: 180.0, ..RingLook::default() });
        assert_eq!(
            (RingLook::parse("row", None, None, None, None).formation, RingLook::parse("column", None, None, None, None).formation),
            (Formation::Row, Formation::Column)
        );
        assert_eq!(RingLook::parse("sphere", None, None, None, None).formation, Formation::Sphere);
        assert_eq!(["hexagon", "square"].map(|f| RingLook::parse(f, None, None, None, None).formation), [Formation::Hexagon, Formation::Square]);
        assert_eq!(["roomy", "medium", "snug", "", "tight"].map(Middle::parse), [Middle::Roomy, Middle::Medium, Middle::Snug, Middle::Roomy, Middle::Roomy]);
        // Settings' ring editor keeps drawing a sphere's ring as the circle
        let sphere = RingLook { formation: Formation::Sphere, ..RingLook::default() };
        assert_eq!((ring_line(&[150.0; 5], &sphere), ring_layout(&[150.0; 5], &sphere)), (None, ring_layout(&[150.0; 5], &RingLook::default())));
    }

    // --- Sphere ring ---

    fn angle_at(q: Quat, p: V3) -> f32 {
        q.rotate(p)[2].clamp(-1.0, 1.0).acos().to_degrees()
    }

    // The controller held at `off` for `secs` (8 ms ticks, the ring's)
    fn hold(ctl: &mut SphereCtl, off: (f32, f32), secs: f32) -> Quat {
        for _ in 0..(secs / 0.008) as usize {
            ctl.step(0.008, off);
        }
        ctl.q
    }

    // The offset that turns pill i to the front, solved backwards from the yaw and pitch (before the settle)
    fn offset_to(ctl: &SphereCtl, i: usize) -> (f32, f32) {
        let p = ctl.base.rotate(ctl.pts[i]);
        let yaw = (-p[0]).atan2(p[2]);
        let pitch = p[1].atan2(p[0].hypot(p[2]));
        let (ex, ey) = (-yaw.to_degrees() / YAW_PER_PX, -pitch.to_degrees() / PITCH_PER_PX);
        let m = ex.hypot(ey);
        if m < 1e-3 {
            return (SPHERE_DEAD + 1.0, 0.0);
        }
        (ex / m * (m + SPHERE_DEAD), ey / m * (m + SPHERE_DEAD))
    }

    // Slot i of the ball turned by q, on screen
    fn slot_pose(q: Quat, i: usize, real: bool) -> DiscPose {
        let s = sphere_slots();
        disc_pose(q.rotate(s.c[i]), q.rotate(s.e[i]), q.rotate(s.n[i]), real)
    }

    #[test]
    fn sphere_quaternions() {
        let q = Quat::axis([0.0, 1.0, 0.0], std::f32::consts::FRAC_PI_2);
        let v = q.rotate([0.0, 0.0, 1.0]);
        assert!((v[0] - 1.0).abs() < 1e-6 && v[2].abs() < 1e-6, "a quarter turn about y takes the front to the right: {v:?}");
        let ft = Quat::from_to([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).rotate([1.0, 0.0, 0.0]);
        assert!((ft[2] - 1.0).abs() < 1e-6, "{ft:?}");
        let back = Quat::from_to([0.0, 0.0, 1.0], [0.0, 0.0, -1.0]).rotate([0.0, 0.0, 1.0]);
        assert!((back[2] + 1.0).abs() < 1e-5, "{back:?}");
        let half = Quat::ID.slerp(q, 0.5).rotate([0.0, 0.0, 1.0]);
        assert!((half[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5, "{half:?}");
        // Still a unit after 10 000 ticks of wild pointer moves
        let mut ctl = SphereCtl::new(10);
        for i in 0..10_000 {
            let a = i as f32 * 0.37;
            ctl.step(0.008, (a.sin() * 300.0, (a * 1.7).cos() * 220.0));
        }
        assert!((ctl.q.len() - 1.0).abs() < 1e-4, "{:?}", ctl.q);
    }

    // 32 slots, unit length, spread evenly (every nearest neighbour within 12 % of the closest pair), each a disc that
    // doesn't touch its neighbours, with an upright tangent frame; the same every time
    #[test]
    fn sphere_slots_spread_evenly() {
        let s = sphere_slots();
        let ang = |a: V3, b: V3| dot3(a, b).clamp(-1.0, 1.0).acos();
        let mut nearest = [9.0f32; SPHERE_SLOTS];
        for i in 0..SPHERE_SLOTS {
            assert!((dot3(s.c[i], s.c[i]) - 1.0).abs() < 1e-5, "slot {i} unit length");
            for j in 0..SPHERE_SLOTS {
                if i != j {
                    nearest[i] = nearest[i].min(ang(s.c[i], s.c[j]));
                }
            }
            let (e, n) = (s.e[i], s.n[i]);
            assert!(dot3(e, s.c[i]).abs() < 1e-5 && dot3(n, s.c[i]).abs() < 1e-5 && (dot3(e, e) - 1.0).abs() < 1e-5 && e[1].abs() < 1e-5, "slot {i}: frame");
            assert!(cross3(e, n).iter().zip(s.c[i]).all(|(a, b)| (a - b).abs() < 1e-5), "slot {i}: east × north is out");
        }
        let (lo, hi) = nearest.iter().fold((9.0f32, 0.0f32), |m, &a| (m.0.min(a), m.1.max(a)));
        assert!(lo > 0.6 && hi < lo * 1.12, "nearest neighbours {lo}..{hi} rad");
        assert!((s.radius - 0.46 * lo).abs() < 1e-4 && 2.0 * s.radius < lo, "a disc's radius: {} of {lo}", s.radius);
        let again = make_slots();
        assert!(again.c == s.c && again.base == s.base, "deterministic");
        let k = (SPHERE_CAM - 1.0) / (SPHERE_CAM - SPHERE_RIM);
        assert!(((1.0 - SPHERE_RIM * SPHERE_RIM).sqrt() * k - SPHERE_LIMB).abs() < 1e-6);
    }

    // The ring's pills on the ball at rest are where settings/look.js sphereRest draws them too (the rows
    // tests/settings-ring-layout.test.js reads: pill count | each pill's centre on screen in radii, in ring order)
    #[test]
    fn sphere_rest_matches_page() {
        let rows = include_str!("../tests/fixtures/sphere-rest.txt");
        let mut n = 0;
        for row in rows.lines().filter(|l| !l.trim().is_empty()) {
            let (count, want) = row.split_once(" | ").unwrap();
            let ctl = SphereCtl::new(count.parse().unwrap());
            let want: Vec<(f32, f32)> = want.split(' ').map(|p| p.split_once(',').map(|(x, y)| (x.parse().unwrap(), y.parse().unwrap())).unwrap()).collect();
            let got: Vec<(f32, f32)> = ctl.slots.iter().map(|&i| slot_pose(ctl.base, i, true)).map(|p| (p.x, p.y)).collect();
            assert!(got.len() == want.len() && got.iter().zip(&want).all(|(a, b)| (a.0 - b.0).abs() < 0.002 && (a.1 - b.1).abs() < 0.002), "{row}: {got:?}");
            n += 1;
        }
        assert_eq!(n, 10);
    }

    // At rest the pills take slots in front, all seen, the middle left empty, numbered clockwise from the top; the ring
    // grows by adding slots, never moving the pills already there
    #[test]
    fn sphere_pills_take_the_front() {
        let s = sphere_slots();
        for n in 1..=10 {
            let ctl = SphereCtl::new(n);
            assert_eq!(ctl.slots.len(), n);
            let mut seen = ctl.slots.clone();
            seen.sort();
            seen.dedup();
            assert_eq!(seen.len(), n, "n {n}: one slot each");
            let rest: Vec<DiscPose> = ctl.slots.iter().map(|&i| slot_pose(s.base, i, true)).collect();
            assert!(rest.iter().all(|p| p.opacity > 0.5), "n {n}: every pill seen at rest");
            assert!(s.c.iter().all(|p| angle_at(s.base, *p).to_radians() > s.radius), "the middle is a gap between discs");
            let clock: Vec<f32> = rest.iter().map(|p| p.x.atan2(-p.y).rem_euclid(std::f32::consts::TAU)).collect();
            assert!(clock.windows(2).all(|w| w[0] < w[1]), "n {n}: clockwise from the top {clock:?}");
            let mut fewer = SphereCtl::new(n.saturating_sub(1)).slots;
            fewer.retain(|i| !ctl.slots.contains(i));
            assert!(fewer.is_empty(), "n {n}: the pills of a ring of {} keep their slots", n - 1);
        }
    }

    // The test that catches a flipped sign: moving toward a pill (where it shows on screen at rest) brings it nearer the
    // front, for every pill of every ring size
    #[test]
    fn sphere_aims_toward_the_pill() {
        for n in 1..=10 {
            let ctl = SphereCtl::new(n);
            for (i, &slot) in ctl.slots.iter().enumerate() {
                let pose = slot_pose(ctl.base, slot, true);
                let l = pose.x.hypot(pose.y);
                if l < 0.05 {
                    continue;
                }
                let off = (pose.x / l * (SPHERE_DEAD + 10.0), pose.y / l * (SPHERE_DEAD + 10.0));
                let p = ctl.pts[i];
                let (rest, aimed) = (angle_at(ctl.base, p), angle_at(ctl.target(off), p));
                assert!(aimed < rest - 3.0, "n {n} pill {i}: {rest}° at rest, {aimed}° moved toward it");
            }
        }
    }

    // Every pill can be brought to the front and selected, for 1 to 10 pills; held still there it settles exactly
    #[test]
    fn sphere_reaches_every_pill() {
        for n in 1..=10 {
            for i in 0..n {
                let mut ctl = SphereCtl::new(n);
                let off = offset_to(&ctl, i);
                assert!(angle_at(ctl.target(off), ctl.pts[i]) < 1.0, "n {n} pill {i}: aimed at {off:?}");
                let q = hold(&mut ctl, off, 1.0);
                assert_eq!(sphere_pick(&ctl.pts, q, None, true), Some(i), "n {n} pill {i}");
                assert!(angle_at(q, ctl.pts[i]) < 0.5, "n {n} pill {i}: {}°", angle_at(q, ctl.pts[i]));
            }
        }
    }

    // Wherever the pointer stops near the pills, the ball settles a pill into the front slot
    #[test]
    fn sphere_settles_on_a_pill() {
        let mut settled = 0;
        for n in [3, 6, 7, 10] {
            for k in 0..24 {
                let a = k as f32 * 0.7;
                let r = 20.0 + (k % 4) as f32 * 20.0;
                let mut ctl = SphereCtl::new(n);
                let q = hold(&mut ctl, (a.cos() * r, a.sin() * r), 1.2);
                let (_, ang) = sphere_front(&ctl.pts, q);
                if ang < 0.9 * (4.0 * std::f32::consts::PI / n.max(6) as f32).sqrt() {
                    assert!(ang.to_degrees() < 0.5, "n {n} at {r} px, {a} rad: {}° off", ang.to_degrees());
                    settled += 1;
                }
            }
        }
        assert!(settled >= 48, "{settled} of 96 stops had a pill to settle on");
    }

    // Turned far round (the ball's back is all ghosts), a pill hidden behind the outline is never the selection: the
    // caption would name a pill you can't see and a release would run it
    #[test]
    fn sphere_never_picks_a_hidden_pill() {
        let mut none = 0;
        for n in 1..=10 {
            for k in 0..48 {
                let a = k as f32 * std::f32::consts::TAU / 48.0;
                for r in [150.0, 250.0, 400.0] {
                    let mut ctl = SphereCtl::new(n);
                    let mut sel = None;
                    for _ in 0..150 {
                        let q = ctl.step(0.008, (a.cos() * r, a.sin() * r));
                        sel = ctl.pick(q, sel, true);
                        if let Some(i) = sel {
                            assert!(q.rotate(ctl.pts[i])[2] > SPHERE_RIM, "n {n} at {r} px, {a} rad: pill {i} picked behind the outline");
                        }
                    }
                    none += sel.is_none() as usize;
                }
            }
        }
        assert!(none > 0, "some far turns leave no pill in sight");
        // 4 pills, the pointer 250 px left: turned about 173°
        let mut ctl = SphereCtl::new(4);
        let q = hold(&mut ctl, (-250.0, 0.0), 1.0);
        assert_eq!(sphere_pick(&ctl.pts, q, None, true), None);
    }

    #[test]
    fn sphere_dead_zone_turns_and_selects_nothing() {
        for n in [4, 8] {
            let mut ctl = SphereCtl::new(n);
            let q = hold(&mut ctl, (6.0, -7.0), 1.0);
            assert!((q.w - ctl.base.w).abs() < 1e-5 && (q.y - ctl.base.y).abs() < 1e-5, "{q:?}");
            assert_eq!(sphere_pick(&ctl.pts, q, Some(0), sphere_away((6.0, -7.0), false)), None);
            // and back from far out, it comes back to rest
            hold(&mut ctl, (200.0, 40.0), 0.5);
            let q = hold(&mut ctl, (0.0, 0.0), 1.0);
            assert!(angle_at(q, [0.0, 0.0, 1.0]) - angle_at(ctl.base, [0.0, 0.0, 1.0]) < 0.1);
        }
    }

    // A quick tap whose mouse slipped up to the circle's dead zone selects nothing (the ring stays open for clicking),
    // though the ball already turns past 10 px; once it's a hold, 10 px selects
    #[test]
    fn sphere_tap_slip_selects_nothing() {
        let mut ctl = SphereCtl::new(8);
        for slip in [(12.0, 0.0), (0.0, -18.0), (17.0, 17.0), (-25.0, 0.0)] {
            assert!(!sphere_away(slip, true), "{slip:?}");
            assert!(sphere_away(slip, false), "{slip:?}");
            let q = hold(&mut ctl, slip, 0.2);
            assert!(angle_at(q, [0.0, 0.0, 1.0]) != angle_at(ctl.base, [0.0, 0.0, 1.0]), "it turns");
            assert_eq!(sphere_pick(&ctl.pts, q, None, sphere_away(slip, true)), None);
        }
        assert!(sphere_away((27.0, 0.0), true) && !sphere_away((9.0, 0.0), false));
    }

    #[test]
    fn sphere_selection_has_hysteresis() {
        // Two pills 20° either side of the front; the ball wobbles 1° about the middle
        let a = 20f32.to_radians();
        let pts = [[a.sin(), 0.0, a.cos()], [-a.sin(), 0.0, a.cos()]];
        let wobble = |d: f32| Quat::axis([0.0, 1.0, 0.0], d.to_radians());
        let mut sel = sphere_pick(&pts, wobble(1.0), None, true);
        let first = sel;
        for k in 0..50 {
            sel = sphere_pick(&pts, wobble(if k % 2 == 0 { -1.0 } else { 1.0 }), sel, true);
            assert_eq!(sel, first, "no flicker");
        }
        // Clearly nearer: the other one takes it
        let other = Some(1 - first.unwrap());
        let q = if first == Some(0) { wobble(3.0) } else { wobble(-3.0) };
        assert_eq!(sphere_pick(&pts, q, first, true), other);
    }

    // The selection as app.rs makes it each tick
    fn pick(ctl: &mut SphereCtl, q: Quat, prev: Option<usize>) -> Option<usize> {
        ctl.pick(q, prev, true)
    }

    // Where the ball is between pills a and b: how much nearer the front a is than b (degrees; a in front is the most
    // negative). A turn about the front, the settle's only freedom, doesn't change it.
    fn between(q: Quat, pts: &[V3], a: usize, b: usize) -> f32 {
        // (atan2, not acos: acos is 0.02° coarse in f32 by the front)
        let at = |p: V3| {
            let v = q.rotate(p);
            v[0].hypot(v[1]).atan2(v[2]).to_degrees()
        };
        at(pts[a]) - at(pts[b])
    }

    // A resting hand: the pointer wanders a pixel either way, a new spot every `every` ticks (a fixed sequence; 0: still)
    fn tremor(k: usize, every: usize) -> (f32, f32) {
        if every == 0 {
            return (0.0, 0.0);
        }
        let h = ((k / every) as u32 + 1).wrapping_mul(2_654_435_761).rotate_left(13).wrapping_mul(2_246_822_519);
        ((h % 3) as f32 - 1.0, ((h >> 8) % 3) as f32 - 1.0)
    }

    // Neighbouring pills: (a, b, the offset that fronts a, the one that fronts b, how far along that straight path the
    // pill nearest the front changes from a to b), for paths clear of the dead zone on which only a or b is ever nearest
    fn neighbours(ctl: &SphereCtl) -> Vec<(usize, usize, (f32, f32), (f32, f32), f32)> {
        let mut out = vec![];
        for a in 0..ctl.pts.len() {
            for b in 0..ctl.pts.len() {
                let (oa, ob) = (offset_to(ctl, a), offset_to(ctl, b));
                let at = |t: f32| (oa.0 + (ob.0 - oa.0) * t, oa.1 + (ob.1 - oa.1) * t);
                let front = |t: f32| sphere_front(&ctl.pts, ctl.target(at(t))).0;
                let ts: Vec<f32> = (0..=64).map(|k| k as f32 / 64.0).collect();
                let clear = ts.iter().all(|&t| at(t).0.hypot(at(t).1) > SPHERE_DEAD + 8.0 && (front(t) == a || front(t) == b));
                if a == b || !clear || front(0.0) != a || ts.windows(2).filter(|w| front(w[0]) != front(w[1])).count() != 1 {
                    continue;
                }
                let (mut lo, mut hi) = (0.0f32, 1.0f32);
                for _ in 0..30 {
                    let m = (lo + hi) / 2.0;
                    if front(m) == a {
                        lo = m
                    } else {
                        hi = m
                    }
                }
                out.push((a, b, oa, ob, lo));
            }
        }
        out
    }

    // The pointer comes from pill a and rests at (or a few px round) the point between a and b, perfectly still or with
    // a resting hand's tremor, for 2 s: the ball comes to rest on a or b without swinging back and forth (it turns back
    // by 1° at most once: on toward the point, back onto the pill it settles on), the selection changes at most once,
    // and it ends still with that pill exactly in front, however often the tremor moves the pointer.
    #[test]
    fn sphere_rests_between_two_pills() {
        let (mut cases, mut bad, mut most_changes, mut most_turns, mut worst) = (0, 0, 0, 0, String::new());
        for n in 3..=10 {
            for (a, b, oa, ob, t) in neighbours(&SphereCtl::new(n)) {
                let len = (ob.0 - oa.0).hypot(ob.1 - oa.1);
                let (ux, uy) = ((ob.0 - oa.0) / len, (ob.1 - oa.1) / len);
                let mid = (oa.0 + (ob.0 - oa.0) * t, oa.1 + (ob.1 - oa.1) * t);
                for along in [-3.0, -1.0, -0.3, 0.0, 0.3, 1.0, 3.0] {
                    for across in [-4.0, 0.0, 4.0] {
                        for shake in [0, 3, 12] {
                            let p = (mid.0 + ux * along - uy * across, mid.1 + uy * along + ux * across);
                            let mut ctl = SphereCtl::new(n);
                            let mut sel = None;
                            for _ in 0..60 {
                                let q = ctl.step(0.008, oa);
                                sel = pick(&mut ctl, q, sel);
                            }
                            // there in 0.24 s
                            for k in 1..=30 {
                                let f = k as f32 / 30.0;
                                let q = ctl.step(0.008, (oa.0 + (p.0 - oa.0) * f, oa.1 + (p.1 - oa.1) * f));
                                sel = pick(&mut ctl, q, sel);
                            }
                            let (mut changes, mut turns, mut dir, mut tail) = (0, 0, 0.0f32, 0.0f32);
                            let mut was = between(ctl.q, &ctl.pts, a, b);
                            let mut ext = was; // the farthest it went the way it last went
                            for k in 0..250 {
                                let j = tremor(k, shake);
                                let q = ctl.step(0.008, (p.0 + j.0, p.1 + j.1));
                                let s = pick(&mut ctl, q, sel);
                                changes += (s != sel) as usize;
                                sel = s;
                                let x = between(q, &ctl.pts, a, b);
                                let d = x - was;
                                // A turn is going back 1° (following a tremor's pixel before it settles is less)
                                if dir == 0.0 {
                                    if (x - ext).abs() > 1.0 {
                                        (dir, ext) = ((x - ext).signum(), x);
                                    }
                                } else if (x - ext) * dir >= 0.0 {
                                    ext = x;
                                } else if (x - ext).abs() > 1.0 {
                                    turns += 1;
                                    (dir, ext) = (-dir, x);
                                }
                                if k >= 190 {
                                    tail += d.abs();
                                }
                                was = x;
                            }
                            let (front, ang) = sphere_front(&ctl.pts, ctl.q);
                            cases += 1;
                            most_changes = most_changes.max(changes);
                            most_turns = most_turns.max(turns);
                            let ok = changes <= 1 && turns <= 1 && tail < 0.05 && ang.to_degrees() < 0.5 && (front == a || front == b) && sel == Some(front);
                            if !ok {
                                bad += 1;
                                if worst.is_empty() {
                                    worst = format!("n {n} {a}->{b} along {along} across {across} shake {shake}: {changes} changes, {turns} turns, tail {tail}°, {}° off, front {front}, sel {sel:?}", ang.to_degrees());
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(cases > 500, "{cases} cases");
        assert!(bad == 0, "{bad} of {cases} rests wobble (at most {most_changes} selection changes, {most_turns} turns); first: {worst}");
    }

    // The pointer moves slowly (or not so slowly) from pill a to pill b and stops: the selection is a, then b, once
    // each, and the ball never turns back on the way
    #[test]
    fn sphere_sweeps_between_two_pills() {
        let (mut cases, mut bad, mut worst) = (0, 0, String::new());
        for n in 3..=10 {
            for (a, b, oa, ob, _) in neighbours(&SphereCtl::new(n)) {
                let len = (ob.0 - oa.0).hypot(ob.1 - oa.1);
                for (speed, shake) in [(10.0, 0), (10.0, 3), (10.0, 12), (25.0, 0), (25.0, 12), (60.0, 0), (150.0, 0), (400.0, 0)] {
                    let mut ctl = SphereCtl::new(n);
                    let mut sel = None;
                    for _ in 0..60 {
                        let q = ctl.step(0.008, oa);
                        sel = pick(&mut ctl, q, sel);
                    }
                    let mut seq = vec![sel];
                    let ticks = (len / speed / 0.008).ceil() as usize;
                    let (mut back, mut was) = (0.0f32, between(ctl.q, &ctl.pts, a, b));
                    for k in 1..=ticks + 125 {
                        let f = (k as f32 / ticks as f32).min(1.0);
                        let j = tremor(k, shake);
                        let q = ctl.step(0.008, (oa.0 + (ob.0 - oa.0) * f + j.0, oa.1 + (ob.1 - oa.1) * f + j.1));
                        sel = pick(&mut ctl, q, sel);
                        if seq.last() != Some(&sel) {
                            seq.push(sel);
                        }
                        let x = between(q, &ctl.pts, a, b);
                        back = back.max(was - x);
                        was = x;
                    }
                    cases += 1;
                    if seq != [Some(a), Some(b)] || back > 0.05 {
                        bad += 1;
                        if worst.is_empty() {
                            worst = format!("n {n} {a}->{b} at {speed} px/s shake {shake}: selections {seq:?}, turned back {back}°");
                        }
                    }
                }
            }
        }
        assert!(cases > 100, "{cases} cases");
        assert!(bad == 0, "{bad} of {cases} sweeps flicker or turn back; first: {worst}");
    }

    // A disc lies on the ball: whole and upright at the front, an ellipse along the outline toward the rim (thin across,
    // its icon smaller), culled once its centre is behind the outline; up on the ball is up on the screen
    #[test]
    fn sphere_discs_lie_on_the_ball() {
        let (e, n) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let front = disc_pose([0.0, 0.0, 1.0], e, n, true);
        assert_eq!((front.x, front.y, front.opacity, front.icon, front.facing), (0.0, 0.0, 1.0, 1.0, 1.0));
        assert!(front.m.iter().zip([1.0, 0.0, 0.0, 1.0]).all(|(a, b)| (a - b).abs() < 1e-6), "{:?}", front.m);
        // Round to the right about y: the disc's east turns away (thin across), its north stays upright
        let at = |th: f32, real: bool| {
            let (s, c) = th.sin_cos();
            disc_pose([s, 0.0, c], [c, 0.0, -s], n, real)
        };
        let mut was = front;
        for deg in (10..=74).step_by(8) {
            let p = at((deg as f32).to_radians(), true);
            let (wide, tall) = (p.m[0].hypot(p.m[1]), p.m[2].hypot(p.m[3]));
            assert!(p.x > was.x && wide < tall && wide < was.m[0].hypot(was.m[1]) && p.facing < was.facing && p.facing <= 2.0 * wide + 1e-6, "{deg}°: {p:?}");
            assert!(p.opacity <= was.opacity && p.opacity > 0.0, "{deg}°");
            was = p;
        }
        for deg in [77.0f32, 90.0, 120.0, 180.0] {
            assert_eq!((at(deg.to_radians(), true).opacity, at(deg.to_radians(), false).opacity), (0.0, 0.0), "{deg}° culled");
        }
        // A ghost dims more than a pill toward the rim
        assert!(at(1.0, false).opacity < at(1.0, true).opacity);
        let up = disc_pose([0.0, 0.6, 0.8], e, [0.0, 0.8, -0.6], true);
        assert!(up.y < 0.0 && up.m[3] > 0.0);
        // Every slot of the turned ball is either culled or in front of the outline
        let q = Quat::axis([0.3, 1.0, 0.2], 2.0);
        for i in 0..SPHERE_SLOTS {
            let p = slot_pose(q, i, false);
            assert_eq!(p.opacity > 0.0, p.z > SPHERE_RIM, "slot {i}");
        }
    }

    // Any turn, any moment of the open: every disc (the selected one too) inside SPHERE_EXTENT
    #[test]
    fn sphere_opens_and_stays_in_its_box() {
        assert_eq!(SPHERE_SPRING_MS as u32, spring_keys(SPHERE_SPRING.0, SPHERE_SPRING.1).0);
        assert_eq!((sphere_open(0.0, 0.0), sphere_open(SPHERE_SPRING_MS, 0.0), sphere_open(SPHERE_SPRING_MS + 14.0 * 3.0, 3.0)), (0.0, 1.0, 1.0));
        assert!(sphere_open(SPHERE_SPRING_MS - 1.0, 1.0) != 1.0 && sphere_open(10.0, 1.0) == 0.0);
        assert_eq!(sphere_swing(SPHERE_SPRING_MS), Quat::ID);
        assert_eq!(sphere_open_ms(), 901);
        assert!(sphere_open(sphere_open_ms() as f32, ghost_order(SPHERE_SLOTS - 1)) == 1.0 && sphere_open(sphere_open_ms() as f32, 9.0) == 1.0);
        let r = sphere_slots().radius;
        let peak = (0..120).map(|t| sphere_open(t as f32 * 8.0, 0.0)).fold(0.0f32, f32::max);
        let ls = (0.55 + 0.45 * peak.min(1.15)) * SPHERE_HOT;
        for k in 0..400 {
            let q = Quat::axis([(k as f32 * 0.9).sin(), (k as f32 * 1.3).cos(), (k as f32 * 0.4).sin()], k as f32 * 0.31);
            for i in 0..SPHERE_SLOTS {
                let p = slot_pose(q, i, true);
                if p.opacity <= 0.0 {
                    continue;
                }
                let (hx, hy) = (r * ls * p.m[0].hypot(p.m[2]), r * ls * p.m[1].hypot(p.m[3]));
                assert!(p.x.abs() * peak + hx <= SPHERE_EXTENT && p.y.abs() * peak + hy <= SPHERE_EXTENT, "{q:?} slot {i}");
            }
        }
    }

    #[test]
    fn ring_pick_parses_with_limits() {
        let stock = RingPick { hover: true, hover_ms: 300, past: 0.0, back_swipe: true, back_arrow: false, back_centre: false };
        assert_eq!(RingPick::parse("", None, None, [None; 3]), stock);
        let p = RingPick::parse("release", Some(1530.0), Some(4.0), [Some(false), Some(true), Some(true)]);
        assert_eq!((p.hover, p.hover_ms, p.past, p.back_swipe, p.back_arrow, p.back_centre), (false, 1500, 10.0, false, true, true));
        let p = RingPick::parse("hover", Some(320.0), Some(-5.0), [None; 3]);
        assert_eq!((p.hover_ms, p.past), (300, 0.0), "steps of 50; 0 or below is off");
        let (a, b) = (RingPick::parse("", Some(0.0), Some(400.0), [None; 3]), RingPick::parse("", Some(f64::NAN), Some(400.0), [None; 3]));
        assert_eq!((a.hover_ms, b.past), (100, 150.0));
        assert_eq!(RingPick::parse("", Some(f64::NAN), Some(0.4), [None; 3]).hover_ms, 300);
    }

    // Four pills 120 px around (500, 500), 150 × 40: right (a folder), down, left, up (a folder); the folders' sub rings
    // open as `sub` says
    fn picker_to(pick: RingPick, sub: RingPick, back: bool, held_off: Option<usize>, t0: Instant) -> RingPicker {
        let at = |cx: f32, cy: f32, folder| PickPill { rect: (cx - 75.0, cy - 20.0, 150.0, 40.0), folder, hover: sub.hover, hover_ms: sub.hover_ms };
        let pills = vec![at(620.0, 500.0, true), at(500.0, 620.0, false), at(380.0, 500.0, false), at(500.0, 380.0, true)];
        RingPicker::new(pick, (500.0, 500.0), 26.0, pills, back, held_off, t0)
    }

    // ... as the ring itself does
    fn picker(pick: RingPick, back: bool, held_off: Option<usize>, t0: Instant) -> RingPicker {
        picker_to(pick, pick, back, held_off, t0)
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_folder_opens_its_sub_ring_after_the_hover_rests_on_it() {
        let t0 = Instant::now();
        let mut p = picker(RingPick::default(), false, None, t0);
        let s = p.step((540.0, 505.0), t0);
        assert_eq!((s.hovered, s.dwell, s.act), (Some(0), Some(0.0), None), "the pie pick, its dwell starting");
        assert_eq!(p.step((545.0, 505.0), t0 + ms(299)).act, None, "not before hoverMs");
        let s = p.step((546.0, 505.0), t0 + ms(300));
        assert_eq!(s.act, Some(PickAct::OpenSub(0, (546.0, 505.0))), "centred at the pointer");
        assert_eq!(p.step((546.0, 505.0), t0 + ms(900)).act, None, "once");
        // A plain pill never dwells
        let mut p = picker(RingPick::default(), false, None, t0);
        let s = p.step((505.0, 560.0), t0);
        assert_eq!((s.hovered, s.dwell), (Some(1), None));
        assert_eq!(p.step((505.0, 560.0), t0 + ms(2000)).act, None);
    }

    #[test]
    fn the_hover_follows_the_pointer_however_slowly_it_moves() {
        // Out of the centre onto the right pill, then round to the one below: in half-pixel steps 1 ms apart and 50 ms
        // apart (10 px/s), the same hover changes (each one a hover sound)
        let t0 = Instant::now();
        let path: Vec<(f32, f32)> = (0..240)
            .map(|i| (500.0 + i as f32 * 0.5, 500.0))
            .chain((0..=180).map(|i| {
                let a = i as f32 / 180.0 * std::f32::consts::FRAC_PI_2;
                (500.0 + 120.0 * a.cos(), 500.0 + 120.0 * a.sin())
            }))
            .collect();
        let changes = |gap: u64| {
            let mut p = picker(RingPick { hover: false, ..RingPick::default() }, false, None, t0);
            let mut last = None;
            let mut seen = vec![];
            for (i, &at) in path.iter().enumerate() {
                let s = p.step(at, t0 + ms(i as u64 * gap));
                if s.hovered != last {
                    last = s.hovered;
                    seen.push(s.hovered);
                }
            }
            seen
        };
        assert_eq!(changes(50), [Some(0), Some(1)]);
        assert_eq!(changes(1), changes(50));
    }

    #[test]
    fn leaving_the_pill_starts_its_dwell_again() {
        let t0 = Instant::now();
        let mut p = picker(RingPick::default(), false, None, t0);
        p.step((560.0, 500.0), t0);
        assert_eq!(p.step((505.0, 560.0), t0 + ms(200)).hovered, Some(1), "on to another pill");
        assert_eq!(p.step((560.0, 500.0), t0 + ms(250)).dwell, Some(0.0), "back: from 0");
        assert_eq!(p.step((560.0, 500.0), t0 + ms(549)).act, None);
        assert_eq!(p.step((560.0, 500.0), t0 + ms(550)).act, Some(PickAct::OpenSub(0, (560.0, 500.0))));
        // Into the dead zone and out again resets it too
        let mut p = picker(RingPick::default(), false, None, t0);
        p.step((560.0, 500.0), t0);
        assert_eq!(p.step((505.0, 500.0), t0 + ms(200)).hovered, None);
        assert_eq!(p.step((560.0, 500.0), t0 + ms(400)).act, None);
    }

    #[test]
    fn a_sub_rings_centre_goes_back() {
        let t0 = Instant::now();
        let mut p = picker(RingPick::default(), true, None, t0);
        // Opened under the pointer: resting in the centre does nothing until the pointer has left it
        assert_eq!(p.step((500.0, 500.0), t0).act, None);
        assert_eq!(p.step((502.0, 500.0), t0 + ms(1000)).act, None);
        p.step((505.0, 560.0), t0 + ms(1010));
        let s = p.step((505.0, 505.0), t0 + ms(1020));
        assert_eq!((s.hovered, s.dwell), (None, Some(0.0)));
        assert_eq!(p.step((505.0, 505.0), t0 + ms(1319)).act, None);
        assert_eq!(p.step((505.0, 505.0), t0 + ms(1320)).act, Some(PickAct::Back));
        assert_eq!(p.step((505.0, 505.0), t0 + ms(2000)).act, None, "once");
        // The ring a press opened has nothing to go back to; in release mode neither does a sub ring
        for (pick, back) in [(RingPick::default(), false), (RingPick { hover: false, ..Default::default() }, true)] {
            let mut p = picker(pick, back, None, t0);
            p.step((505.0, 560.0), t0);
            p.step((505.0, 505.0), t0 + ms(10));
            assert_eq!(p.step((505.0, 505.0), t0 + ms(2000)).act, None);
        }
        // Back in the parent, the folder it left through doesn't open again until the hover leaves it
        let mut p = picker(RingPick::default(), false, Some(0), t0);
        assert_eq!(p.step((560.0, 500.0), t0).dwell, None);
        assert_eq!(p.step((560.0, 500.0), t0 + ms(1000)).act, None);
        p.step((505.0, 560.0), t0 + ms(1010));
        p.step((560.0, 500.0), t0 + ms(1020));
        assert_eq!(p.step((560.0, 500.0), t0 + ms(1320)).act, Some(PickAct::OpenSub(0, (560.0, 500.0))));
    }

    // A page turned in place: the pill now under the pointer (lit) neither dwells open nor is dragged past until the
    // hover leaves it; the others act at once
    #[test]
    fn a_turned_page_waits_for_the_hover_to_leave() {
        let t0 = Instant::now();
        let mut p = picker(RingPick { past: 30.0, ..RingPick::default() }, false, None, t0).paged((560.0, 500.0));
        let s = p.step((560.0, 500.0), t0);
        assert_eq!((s.hovered, s.dwell, s.act), (Some(0), None, None), "lit, no dwell");
        assert_eq!(p.step((562.0, 500.0), t0 + ms(1000)).act, None, "resting on it");
        assert_eq!(p.step((740.0, 500.0), t0 + ms(1010)).act, None, "nor dragged past");
        assert_eq!(p.step((505.0, 560.0), t0 + ms(1020)).hovered, Some(1));
        p.step((560.0, 500.0), t0 + ms(1030));
        assert_eq!(p.step((560.0, 500.0), t0 + ms(1330)).act, Some(PickAct::OpenSub(0, (560.0, 500.0))), "after leaving it");
        // Drag past: where the pointer is past a pill the turn left it, that pill waits too
        let mut p = picker(RingPick { past: 30.0, ..RingPick::default() }, false, None, t0).paged((730.0, 500.0));
        assert_eq!(p.step((735.0, 500.0), t0).act, None);
        let mut p = picker(RingPick { past: 30.0, ..RingPick::default() }, false, None, t0).paged((500.0, 500.0));
        assert_eq!(p.step((735.0, 500.0), t0).act, Some(PickAct::OpenSub(0, (725.0, 500.0))), "in the centre: nothing waits");
    }

    #[test]
    fn a_sub_rings_way_back_is_the_slot_toward_its_parent() {
        use std::f32::consts::TAU;
        // Every count, every direction: the slot is centred where a drag toward the parent goes (no pill is), n + 1
        // places from the count, the pills in their order round it
        let wide = RingLook::default();
        for look in [wide, RingLook { w: 140.0, gap: 4.0, ..wide }] {
            for n in 1..=10 {
                for k in 0..16 {
                    let a = k as f32 / 16.0 * TAU + 0.1;
                    let toward = (200.0 * a.cos(), 200.0 * a.sin());
                    let (b, w, pos) = back_slot(&vec![look.w; n], &look, toward);
                    assert_eq!((w, pos.len()), (look.w, n + 1));
                    assert_eq!(pie_pick((0.0, 0.0), toward, 26.0, &pos), Some(b), "{n} pills toward {a}");
                    assert!(wrap_angle(pos[b].1.atan2(pos[b].0) - a).abs() < 1e-3, "{n} pills toward {a}: centred");
                    let turn = |i: usize| wrap_angle(pos[i].1.atan2(pos[i].0) - pos[0].1.atan2(pos[0].0)).rem_euclid(TAU);
                    assert!((1..=n).all(|i| turn(i) > turn(i - 1)), "{n} pills toward {a}: clockwise");
                }
            }
        }
        // Mixed: a labelled pill among icon-only ones (no icon), the slot as wide as the labelled ones
        let mixed = [wide.icon_d(), wide.w, wide.icon_d()];
        let (b, w, pos) = back_slot(&mixed, &wide, (0.0, 150.0));
        assert_eq!(w, wide.w);
        assert_eq!(pie_pick((0.0, 0.0), (0.0, 150.0), 26.0, &pos), Some(b), "straight down");
        // A row (icon-only circles), as the stock Programs (w 140, gap 24): the pills stay where they are without it and
        // it comes past the end on the parent's side as far apart as the pills there, so the row is even
        let row = RingLook { formation: Formation::Row, w: 140.0, gap: 24.0, ..wide };
        let d = row.icon_d();
        let own = ring_layout(&[d; 3], &row);
        let (b, w, pos) = back_slot(&[d; 3], &row, (-90.0, 60.0));
        assert_eq!((b, w, &pos[1..], pos[0]), (0, d, &own[..], (2.0 * own[0].0 - own[1].0, 0.0)), "the left end");
        let (b, _, pos) = back_slot(&[d; 3], &row, (40.0, -120.0));
        assert_eq!((b, &pos[..3]), (3, &own[..]), "the right end");
        let gaps: Vec<f32> = pos.windows(2).map(|p| p[1].0 - p[0].0 - d).collect();
        assert_eq!(gaps, [24.0, 24.0, 24.0], "evenly apart: {pos:?}");
        // one pill: a gap off it; five: as far as the two at that end
        assert_eq!(back_slot(&[d; 1], &row, (-90.0, 0.0)).2[0], (-d - row.gap, 0.0));
        let (_, _, pos) = back_slot(&[d; 5], &row, (90.0, 0.0));
        assert_eq!(pos[5].0 - pos[4].0, pos[4].0 - pos[3].0);
        // A column of labelled pills: a pill's slot a gap past the end
        let column = RingLook { formation: Formation::Column, ..wide };
        let own = ring_layout(&[wide.w; 4], &column);
        let (b, w, pos) = back_slot(&[wide.w; 4], &column, (80.0, -10.0));
        assert_eq!((b, w, pos[0]), (0, wide.w, (0.0, own[0].1 - wide.h - wide.gap)));
        assert_eq!(back_slot(&[wide.w; 4], &column, (-80.0, 10.0)).0, 4);
        // A hexagon's pills stay in their cells; the slot is the free cell nearest the parent's way: of 6, right is the
        // second ring's cell at 3 o'clock; of 3, up and left the first ring's at 10 o'clock
        let hex = RingLook { formation: Formation::Hexagon, ..wide };
        let d = hex.icon_d();
        let all = ring_layout(&[d; 10], &RingLook { formation: Formation::Hexagon, ..wide });
        let (b, w, pos) = back_slot(&[d; 6], &hex, (200.0, 5.0));
        let s = d + hex.gap;
        assert_eq!((b, w, &pos[..6]), (6, d, &all[..6]));
        assert!((pos[6].0 - s * 3f32.sqrt()).abs() < 0.01 && pos[6].1.abs() < 0.01, "{pos:?}");
        let (b, _, pos) = back_slot(&[d; 3], &hex, (-200.0, -110.0));
        assert_eq!((b, &pos[..3], pos[3]), (3, &all[..3], all[5]));
        // a square's: of 8, straight down is the second ring's bottom cell
        let square = RingLook { formation: Formation::Square, ..wide };
        let (b, _, pos) = back_slot(&[d; 8], &square, (0.0, 200.0));
        assert_eq!((b, pos[8]), (8, (0.0, 2.0 * s)));
        // a full one's: the fourth ring's cell that way
        for (look, n) in [(hex, 36), (square, 48)] {
            let (b, _, pos) = back_slot(&vec![d; n], &look, (0.0, 200.0));
            assert_eq!((b, pos.len(), &pos[..n]), (n, n + 1, &ring_layout(&vec![d; n], &look)[..]));
            assert!(pos[n].0.abs() < 0.01 && (pos[n].1 - 4.0 * s).abs() < 0.01, "{:?}: {:?}", look.formation, pos[n]);
        }
        // an empty one's: a cell away whichever way, never on the cursor
        for look in [hex, square] {
            for k in 0..12 {
                let a = k as f32 / 12.0 * TAU;
                let (b, w, pos) = back_slot(&[], &look, (200.0 * a.cos(), 200.0 * a.sin()));
                assert_eq!((b, w, pos.len()), (0, d, 1));
                assert!(pos[0].0.hypot(pos[0].1) >= s - 0.01, "{:?} toward {a}: {pos:?}", look.formation);
            }
        }
    }

    // The pills' boxes (w × h about each centre) on a ring, as App::show_ring sizes them
    fn boxes(widths: &[f32], look: &RingLook, pos: &[(f32, f32)]) -> Vec<(f32, f32, f32, f32)> {
        pos.iter()
            .zip(widths)
            .map(|(&(x, y), &w)| {
                let h = if w < look.w { w } else { look.h };
                (x - w / 2.0, y - h / 2.0, w, h)
            })
            .collect()
    }

    // A circle sub ring's swipe back picker over the editor's ring (ring_layout) of these widths, its parent at angle `a`
    fn swipe_picker(widths: &[f32], look: &RingLook, a: f32, t0: Instant) -> RingPicker {
        let pills = ring_layout(widths, look)
            .iter()
            .zip(widths)
            .map(|(&(x, y), &w)| {
                let h = if w < look.w { w } else { look.h };
                PickPill { rect: (500.0 + x - w / 2.0, 500.0 + y - h / 2.0, w, h), folder: false, hover: true, hover_ms: 300 }
            })
            .collect();
        RingPicker::new(RingPick::default(), (500.0, 500.0), 26.0, pills, false, None, t0).with_swipe(Some(a), 20.0)
    }

    #[test]
    fn swipe_backs_way_runs_between_the_pills() {
        use std::f32::consts::{PI, TAU};
        let t0 = Instant::now();
        // The editor's ring of 1–10 pills, wide and icon-only, its parent any way: the way toward it while that keeps
        // 90° / (n + 1) clear of the pills, else through the gap nearest it; from the dead zone out it runs into no pill
        let wide = RingLook::default();
        let icons = RingLook { w: 140.0, gap: 4.0, distance: 30.0, ..wide };
        for (look, w) in [(wide, wide.w), (wide, wide.icon_d()), (icons, icons.icon_d()), (RingLook { w: 140.0, gap: 4.0, ..wide }, 140.0)] {
            for n in 1..=10 {
                let widths = vec![w; n];
                let pos = ring_layout(&widths, &look);
                let h = if w < look.w { w } else { look.h };
                let b = boxes(&widths, &look, &pos);
                for k in 0..24 {
                    let a = k as f32 / 24.0 * TAU + 0.05;
                    let way = swipe_picker(&widths, &look, a, t0).swipe.map_or(f32::NAN, |s| s.0);
                    if way_clear(pos.iter().map(|&c| (c, w, h)), a) >= PI / (n + 1) as f32 / 2.0 {
                        assert!(wrap_angle(way - a).abs() < 1e-5, "{n} pills of {w} toward {a}: the way {way}");
                    }
                    // (in a pill: within half its short side of its middle run)
                    let hit = (26..400).find(|&r| {
                        let (x, y) = (r as f32 * way.cos(), r as f32 * way.sin());
                        b.iter().any(|&(l, t, bw, bh)| {
                            let (rad, cx, cy) = (bw.min(bh) / 2.0, l + bw / 2.0, t + bh / 2.0);
                            let (qx, qy) = (x.clamp(cx - (bw / 2.0 - rad), cx + (bw / 2.0 - rad)), y.clamp(cy - (bh / 2.0 - rad), cy + (bh / 2.0 - rad)));
                            (x - qx).hypot(y - qy) < rad
                        })
                    });
                    assert!(hit.is_none(), "{n} pills of {w} toward {a}: the way {way} meets a pill {hit:?} px out");
                }
            }
        }
    }

    // A sub ring looks live as the editor shows it (N17): a ring (w 140, gap 4, distance 30), two
    // icon-only pills side by side 182 px apart (ring-layout.txt), never turned. Its parent below: the way straight
    // down; 27° below the left (the left pill in the way): the gap below; 27° above it: the gap above; straight left (a
    // tie): the clockwise gap, above
    #[test]
    fn a_sub_ring_keeps_the_editors_layout_and_its_way_finds_a_gap() {
        use std::f32::consts::FRAC_PI_2;
        let t0 = Instant::now();
        let look = RingLook { w: 140.0, gap: 4.0, distance: 30.0, ..RingLook::default() };
        let two = [look.icon_d(); 2];
        let pos = ring_layout(&two, &look);
        assert!((pos[0].0 - 91.0).abs() < 0.06 && (pos[1].0 + 91.0).abs() < 0.06 && pos.iter().all(|p| p.1.abs() < 0.06), "{pos:?}");
        let way = |deg: f32| swipe_picker(&two, &look, deg.to_radians(), t0).swipe.map_or(f32::NAN, |s| s.0);
        for (deg, want) in [(90.0, FRAC_PI_2), (153.0, FRAC_PI_2), (207.0, -FRAC_PI_2), (180.0, -FRAC_PI_2)] {
            assert!(wrap_angle(way(deg) - want).abs() < 1e-3, "parent at {deg}°: the way at {}°", way(deg).to_degrees());
        }
    }

    // picker()'s ring as a sub ring opened from the left: its left pill gone, the way back in that slot instead
    fn back_picker(pick: RingPick, t0: Instant) -> RingPicker {
        let mut p = picker(pick, true, None, t0);
        let left = p.pills.remove(2).rect;
        p.with_way_back(Some(left))
    }

    #[test]
    fn a_sub_rings_way_back_goes_back_as_the_ring_picks() {
        let t0 = Instant::now();
        // Hover: resting on it hoverMs goes back, once; it is no pill (nothing is hovered)
        let mut p = back_picker(RingPick::default(), t0);
        assert!(!p.step((500.0, 500.0), t0).back);
        let s = p.step((450.0, 505.0), t0 + ms(10));
        assert_eq!((s.hovered, s.back, s.dwell, s.act), (None, true, Some(0.0), None));
        assert_eq!(p.step((420.0, 500.0), t0 + ms(309)).act, None);
        assert_eq!(p.step((420.0, 500.0), t0 + ms(310)).act, Some(PickAct::Back));
        assert_eq!(p.step((400.0, 500.0), t0 + ms(900)).act, None, "once");
        // Moving on to a pill and back starts it again
        p.step((505.0, 560.0), t0 + ms(910));
        p.step((440.0, 500.0), t0 + ms(920));
        assert_eq!(p.step((440.0, 500.0), t0 + ms(1220)).act, Some(PickAct::Back));
        // Past (no swipe back): dragged past its edge (120 + 75 + 20 out) it goes back at once, rested on or not
        let mut p = back_picker(RingPick { hover: false, past: 20.0, back_swipe: false, ..Default::default() }, t0);
        assert_eq!(p.step((300.0, 500.0), t0).act, None);
        assert_eq!(p.step((285.0, 500.0), t0 + ms(8)).act, Some(PickAct::Back));
        // Release mode without past or swipe back: hovered, never acting; left open for clicking: never
        let mut p = back_picker(RingPick { hover: false, back_swipe: false, ..Default::default() }, t0);
        p.step((440.0, 500.0), t0);
        assert_eq!(p.step((300.0, 500.0), t0 + ms(5000)), PickStep { hovered: None, dwell: None, act: None, back: true });
        let mut p = back_picker(RingPick { past: 20.0, ..Default::default() }, t0);
        p.set_free();
        p.step((440.0, 500.0), t0);
        assert_eq!(p.step((200.0, 500.0), t0 + ms(5000)).act, None);
        // The pills around it pick as before, and the centre still goes back
        let mut p = back_picker(RingPick { past: 20.0, ..Default::default() }, t0);
        assert_eq!(p.step((500.0, 660.0), t0).act, Some(PickAct::Pick(1)));
        let mut p = back_picker(RingPick::default(), t0);
        p.step((505.0, 560.0), t0);
        p.step((505.0, 505.0), t0 + ms(10));
        assert_eq!(p.step((505.0, 505.0), t0 + ms(310)).act, Some(PickAct::Back));
    }

    #[test]
    fn swipe_backs_way_is_wide_for_any_count() {
        use std::f32::consts::TAU;
        let t0 = Instant::now();
        // the way (half its width, degrees, at 1x) for 1–10 pills, wide and icon-only, at the default sizes and at
        // smaller ones (w 140, gap 4, distance 30), over 12 directions: never into a pill beside it (the core of the room it
        // keeps clear of them), never over the core of an even n + 1's pie slice (±0.36 × 360° / (n + 1)), always some
        let wide = RingLook::default();
        let small = RingLook { w: 140.0, gap: 4.0, distance: 30.0, ..wide };
        for look in [wide, small] {
            for w in [look.w, look.icon_d()] {
                for n in 1..=10 {
                    let (h, widths) = (if w < look.w { w } else { look.h }, vec![w; n]);
                    let pos = ring_layout(&widths, &look);
                    let ways: Vec<(f32, f32)> = (0..12)
                        .map(|k| {
                            let s = swipe_picker(&widths, &look, k as f32 / 12.0 * TAU + 0.05, t0).swipe.unwrap_or_default();
                            (s.1.to_degrees(), way_clear(pos.iter().map(|&c| (c, w, h)), s.0).to_degrees())
                        })
                        .collect();
                    let core = 0.36 * 360.0 / (n + 1) as f32;
                    assert!(
                        ways.iter().all(|&(h, room)| h <= SWIPE_CORE * room + 0.01 && h <= core + 0.01 && h > 0.0),
                        "{n} pills of {w}: {ways:?}, core ±{core:.1}°"
                    );
                }
            }
        }
    }

    #[test]
    fn swipe_backs_way_stays_when_its_parent_is_on_a_pill() {
        // the parent straight at one of the pills, half between two gaps: a hair either side, the same (clockwise) gap
        let t0 = Instant::now();
        for look in [RingLook::default(), RingLook { w: 140.0, gap: 4.0, ..RingLook::default() }] {
            for widths in [vec![look.w; 3], vec![look.icon_d(); 4], vec![look.w; 6], vec![look.icon_d(); 2]] {
                let own = ring_layout(&widths, &look);
                let a = own[0].1.atan2(own[0].0);
                let at = |e: f32| swipe_picker(&widths, &look, a + e, t0).swipe.map_or(f32::NAN, |s| s.0);
                assert!(wrap_angle(at(-1e-3) - at(1e-3)).abs() < 0.01 && wrap_angle(at(0.0) - at(1e-3)).abs() < 0.01, "{widths:?}");
                assert!(wrap_angle(at(0.0) - a) > 0.0, "{widths:?}: the clockwise gap");
            }
        }
    }

    #[test]
    fn swipe_back_goes_back_out_past_the_pills_toward_the_parent() {
        let t0 = Instant::now();
        // picker()'s ring opened from the up-left (its parent between the up and left pills): nothing is hovered that way,
        // and 20 px past the dead zone (46 px out) it goes back, then not again until the pointer leaves the way or rests
        let sw = |pick: RingPick| picker(pick, false, None, t0).with_swipe(Some(-3.0 * std::f32::consts::FRAC_PI_4), 20.0);
        let mut p = sw(RingPick::default());
        let s = p.step((480.0, 480.0), t0);
        assert_eq!((s.hovered, s.act), (None, None), "toward the parent: no pill");
        assert_eq!(p.step((468.0, 468.0), t0 + ms(8)).act, None, "45 px out");
        assert_eq!(p.step((467.0, 467.0), t0 + ms(16)).act, Some(PickAct::Back));
        assert_eq!(p.step((300.0, 300.0), t0 + ms(24)).act, None, "once");
        assert_eq!(p.step((300.0, 300.0), t0 + ms(400)).act, None, "resting out there doesn't count");
        assert_eq!(p.step((300.0, 300.0), t0 + ms(800)).act, None);
        p.step((480.0, 480.0), t0 + ms(810));
        assert_eq!(p.step((481.0, 480.0), t0 + ms(1110)).act, None, "rested short of it: again");
        assert_eq!(p.step((467.0, 467.0), t0 + ms(1118)).act, Some(PickAct::Back));
        p.step((560.0, 500.0), t0 + ms(1126));
        assert_eq!(p.step((460.0, 460.0), t0 + ms(1134)).act, Some(PickAct::Back), "again after leaving the way");
        // aiming at either pill next to the way never goes back
        for &(x, y) in &[(500.0f32, 380.0f32), (380.0, 500.0)] {
            let mut p = sw(RingPick::default());
            assert!(
                (1..=10).all(|k| p.step((500.0 + (x - 500.0) * k as f32 / 10.0, 500.0 + (y - 500.0) * k as f32 / 10.0), t0).act.is_none()),
                "toward {x}, {y}"
            );
        }
        // the pills next to the way pick as before: a pill under the pointer is its hover, its drag past picks it
        let mut p = sw(RingPick { past: 20.0, ..Default::default() });
        assert_eq!(p.step((560.0, 500.0), t0).hovered, Some(0));
        assert_eq!(p.step((285.0, 495.0), t0).act, Some(PickAct::Pick(2)), "left, past its edge");
        assert!(matches!(p.step((505.0, 285.0), t0 + ms(8)).act, Some(PickAct::OpenSub(3, _))), "up (a folder), past its edge");
        // just off the way (out of reach of the pills beside it), the pie as before
        let mut p = sw(RingPick::default());
        assert_eq!(p.step((500.0 - 100.0, 500.0 - 30.0), t0).hovered, Some(2));
        // left open for clicking, nothing; without swipe back, the pie and no back
        let mut p = sw(RingPick::default());
        p.set_free();
        assert_eq!(p.step((300.0, 300.0), t0).act, None);
        let mut p = picker(RingPick::default(), false, None, t0);
        assert!(p.step((440.0, 440.0), t0).hovered.is_some() && p.step((300.0, 300.0), t0).act.is_none());
    }

    #[test]
    fn swipe_back_on_a_line() {
        let t0 = Instant::now();
        // line_picker's row moved right of the centre, its first pill 10 px in (a parent on its left): its empty side
        // hovers nothing and goes back 46 px out along it (20 past the dead zone)
        let shifted = |pick: RingPick| {
            let mut p = line_picker(pick, Line::Row, t0);
            for q in &mut p.pills {
                q.rect.0 += 149.0;
            }
            p.with_swipe(Some(std::f32::consts::PI), 20.0)
        };
        let mut p = shifted(RingPick::default());
        let s = p.step((460.0, 510.0), t0);
        assert_eq!((s.hovered, s.act), (None, None));
        assert_eq!(p.step((455.0, 520.0), t0 + ms(8)).act, None, "45 px out");
        assert_eq!(p.step((453.0, 520.0), t0 + ms(16)).act, Some(PickAct::Back));
        assert_eq!(p.step((540.0, 500.0), t0 + ms(24)).hovered, Some(0), "the far side picks as before");
        // a parent above a row as it is: 46 px up out of it, not sideways
        let up = || line_picker(RingPick::default(), Line::Row, t0).with_swipe(Some(-std::f32::consts::FRAC_PI_2), 20.0);
        let mut p = up();
        assert_eq!(p.step((510.0, 473.0), t0).act, None);
        assert_eq!(p.step((510.0, 452.0), t0 + ms(8)).act, Some(PickAct::Back));
        let mut p = up();
        assert_eq!(p.step((620.0, 470.0), t0).act, None, "toward the row's end: no back");
        assert_eq!(p.step((620.0, 470.0), t0).hovered, Some(4));
        // the row centred on the cursor, its parent on the left: pills both ways along it, so the way is up across it
        let mut p = line_picker(RingPick::default(), Line::Row, t0).with_swipe(Some(std::f32::consts::PI), 20.0);
        assert!(p.swipe.is_some_and(|s| (s.0 + std::f32::consts::FRAC_PI_2).abs() < 1e-4), "{:?}", p.swipe);
        assert_eq!(p.step((510.0, 473.0), t0).act, None);
        assert_eq!(p.step((510.0, 452.0), t0 + ms(8)).act, Some(PickAct::Back));
        // a column's parent below it: right across it
        let mut p = line_picker(RingPick::default(), Line::Column, t0).with_swipe(Some(std::f32::consts::FRAC_PI_2), 20.0);
        assert!(p.swipe.is_some_and(|s| s.0.abs() < 1e-4), "{:?}", p.swipe);
        assert_eq!(p.step((527.0, 510.0), t0).act, None);
        assert_eq!(p.step((548.0, 505.0), t0 + ms(8)).act, Some(PickAct::Back));
    }

    // Each pill's w × h, as App::show_ring sizes them
    fn sizes(widths: &[f32], look: &RingLook) -> Vec<(f32, f32)> {
        widths.iter().map(|&w| (w, if w < look.w { w } else { look.h })).collect()
    }

    // A ring of these widths laid out round (1000, 1000) by its look: its pills' boxes
    fn ring_at(widths: &[f32], look: &RingLook) -> Vec<(f32, f32, f32, f32)> {
        boxes(widths, look, &ring_layout(widths, look)).into_iter().map(|(x, y, w, h)| (x + 1000.0, y + 1000.0, w, h)).collect()
    }

    // A sub ring beside its parent: its pills' boxes
    fn beside_boxes(b: &Beside, sizes: &[(f32, f32)]) -> Vec<(f32, f32, f32, f32)> {
        b.centres.iter().zip(sizes).map(|(&(x, y), &(w, h))| (b.origin.0 + x - w / 2.0, b.origin.1 + y - h / 2.0, w, h)).collect()
    }

    // How far apart two boxes are (0: touching or overlapping)
    fn apart(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
        let dx = (b.0 - a.0 - a.2).max(a.0 - b.0 - b.2).max(0.0);
        let dy = (b.1 - a.1 - a.3).max(a.1 - b.1 - b.3).max(0.0);
        dx.hypot(dy)
    }

    const AREA: (f32, f32, f32, f32) = (0.0, 0.0, 2000.0, 2000.0);

    // Every sub ring box the gap or more from every obstacle, and inside the area
    fn clears(b: &Beside, sizes: &[(f32, f32)], obstacles: &[(f32, f32, f32, f32)], gap: f32, area: (f32, f32, f32, f32)) -> bool {
        beside_boxes(b, sizes).iter().all(|&s| {
            obstacles.iter().all(|&o| apart(s, o) >= gap - 1e-3)
                && s.0 >= area.0 - 1e-3
                && s.1 >= area.1 - 1e-3
                && s.0 + s.2 <= area.2 + 1e-3
                && s.1 + s.3 <= area.3 + 1e-3
        })
    }

    #[test]
    fn a_half_circle_faces_away_evenly() {
        use std::f32::consts::TAU;
        // 1–10 pills, wide and icon-only, toward 8 ways: every pill that way of its centre (none behind it), its stadium
        // the gap or more from the next one's, none in the cursor's TAP_R; round ones mirrored about the way (a wide
        // pill lies level, so only the circle's gap rule holds for it)
        let wide = RingLook::default();
        for look in [wide, RingLook { w: 140.0, gap: 4.0, ..wide }] {
            for w in [look.w, look.icon_d()] {
                for n in 1..=10 {
                    let widths = vec![w; n];
                    let (run, rad) = if w < look.w { (0.0, w / 2.0) } else { ((w - look.h) / 2.0, look.h / 2.0) };
                    for k in 0..8 {
                        let phi = k as f32 / 8.0 * TAU - 1.0;
                        let pos = half_circle(&widths, &look, phi);
                        let (ux, uy) = (phi.cos(), phi.sin());
                        assert_eq!(pos.len(), n);
                        assert!(pos.iter().all(|p| p.0 * ux + p.1 * uy > 0.0), "{n} of {w} toward {phi}: {pos:?}");
                        for i in 0..n {
                            let (a, b) = (pos[i], pos[n - 1 - i]);
                            let (along, across) = (|p: (f32, f32)| p.0 * ux + p.1 * uy, |p: (f32, f32)| p.1 * ux - p.0 * uy);
                            let mirrored = (along(a) - along(b)).abs() < 0.05 && (across(a) + across(b)).abs() < 0.05;
                            assert!(mirrored || w >= look.w, "{n} of {w} toward {phi}: mirrored {i}");
                            assert!((a.0.abs() - run).max(0.0).hypot(a.1) - rad >= TAP_R - 0.01, "{n} of {w} toward {phi}: {a:?}");
                        }
                        for p in pos.windows(2) {
                            let (dx, dy) = (((p[0].0 - p[1].0).abs() - 2.0 * run).max(0.0), p[0].1 - p[1].1);
                            assert!(dx.hypot(dy) - 2.0 * rad >= look.gap - 0.05, "{n} of {w} toward {phi}: {pos:?}");
                        }
                    }
                }
            }
        }
        // one pill: straight that way
        let p = half_circle(&[wide.icon_d()], &wide, 0.0)[0];
        assert!(p.0 > 0.0 && p.1.abs() < 1e-3);
    }

    #[test]
    fn a_sub_ring_opens_beside_a_circle() {
        // A ring of 8 and of 3, wide and icon-only: from every folder a half circle of 5 icon-only or 4 wide pills clears
        // every parent pill by the gap; the icons' middle one on the way out from the parent's centre through the folder
        let look = RingLook::default();
        let d = look.icon_d();
        for widths in [vec![look.w; 8], vec![d; 8], vec![look.w; 3], vec![d; 3]] {
            let parent = ring_at(&widths, &look);
            for sub in [vec![d; 5], vec![look.w; 4]] {
                let s = sizes(&sub, &look);
                for &folder in &parent {
                    let b = beside(&parent, (Placed::Circle, (1000.0, 1000.0)), folder, None, &s, &look, AREA).expect("room");
                    assert_eq!(b.kind, Placed::Circle);
                    assert!(clears(&b, &s, &parent, look.gap, AREA), "{widths:?} from {folder:?}: {b:?}");
                    if sub[0] >= look.w {
                        continue;
                    }
                    let (fx, fy) = (folder.0 + folder.2 / 2.0 - 1000.0, folder.1 + folder.3 / 2.0 - 1000.0);
                    let mid = b.centres[2];
                    let (mx, my) = (b.origin.0 + mid.0 - 1000.0, b.origin.1 + mid.1 - 1000.0);
                    assert!((fx * my - fy * mx).abs() / fx.hypot(fy) < 0.05 && fx * mx + fy * my > 0.0, "{widths:?} from {folder:?}: the middle {mid:?}");
                }
            }
        }
    }

    #[test]
    fn a_sub_ring_beside_a_grid_comes_out_past_its_cells() {
        // A hexagon and a square of 10 (inner and outer cells): from each, a half circle of 4 clears every cell
        let look = RingLook::default();
        let d = look.icon_d();
        let s = sizes(&[d; 4], &look);
        for formation in [Formation::Hexagon, Formation::Square] {
            let grid = RingLook { formation, ..look };
            let parent = ring_at(&[d; 10], &grid);
            for &folder in &parent {
                let b = beside(&parent, (Placed::Circle, (1000.0, 1000.0)), folder, None, &s, &grid, AREA).expect("room");
                assert!(clears(&b, &s, &parent, look.gap, AREA), "{formation:?} from {folder:?}");
            }
        }
    }

    #[test]
    fn a_sub_ring_opens_beside_but_by_a_sphere() {
        // its own pick.beside, else on; by a sphere never, a saved true too: it takes the sphere's place
        use Formation::*;
        for parent in [Circle, Row, Column, Hexagon, Square] {
            assert!(opens_beside(None, parent), "{parent:?}");
            assert!(opens_beside(Some(true), parent), "{parent:?}");
            assert!(!opens_beside(Some(false), parent), "{parent:?}");
        }
        for own in [None, Some(true), Some(false)] {
            assert!(!opens_beside(own, Sphere), "{own:?}");
        }
    }

    #[test]
    fn a_sub_ring_opens_beside_a_row_or_a_column() {
        let look = RingLook::default();
        let d = look.icon_d();
        let row = RingLook { formation: Formation::Row, ..look };
        let parent = ring_at(&[d; 5], &row);
        let s = sizes(&[d; 3], &look);
        // a row of icons a gap below the folder, centred on it
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        let folder = parent[1];
        let b = beside(&parent, (Placed::Row, (1000.0, 1000.0)), folder, None, &s, &look, AREA).unwrap();
        let (fx, fy) = (folder.0 + folder.2 / 2.0, folder.1 + folder.3 / 2.0);
        assert_eq!((b.kind, b.away), (Placed::Row, (0.0, 1.0)));
        assert!(near(b.origin, (fx, fy + d + look.gap)), "{b:?}");
        assert_eq!(b.centres, line_layout(&[d; 3], look.gap, Line::Row));
        assert!(clears(&b, &s, &parent, look.gap, AREA));
        // no room below: above
        let low = (0.0, 0.0, 2000.0, fy + d / 2.0 + 30.0);
        let b = beside(&parent, (Placed::Row, (1000.0, 1000.0)), folder, None, &s, &look, low).unwrap();
        assert!(b.away == (0.0, -1.0) && near(b.origin, (fx, fy - d - look.gap)), "{b:?}");
        // at the side: slid along into the area
        let left = (folder.0 - 10.0, 0.0, 2000.0, 2000.0);
        let b = beside(&parent, (Placed::Row, (1000.0, 1000.0)), folder, None, &s, &look, left).unwrap();
        assert!((b.origin.0 - (left.0 + 1.5 * d + look.gap)).abs() < 1e-3 && clears(&b, &s, &[], 0.0, left), "{b:?}");
        // wide pills beside a row: a row of them, a gap below the icons
        let wide = sizes(&[look.w; 3], &look);
        let b = beside(&parent, (Placed::Row, (1000.0, 1000.0)), folder, None, &wide, &look, AREA).unwrap();
        assert!(near(b.origin, (fx, fy + (d + look.h) / 2.0 + look.gap)), "{b:?}");
        assert!(clears(&b, &wide, &parent, look.gap, AREA));
        // a column: right of it, else left
        let column = RingLook { formation: Formation::Column, ..look };
        let parent = ring_at(&[look.w; 4], &column);
        let folder = parent[2];
        let (fx, fy) = (folder.0 + folder.2 / 2.0, folder.1 + folder.3 / 2.0);
        let b = beside(&parent, (Placed::Column, (1000.0, 1000.0)), folder, None, &wide, &look, AREA).unwrap();
        assert_eq!((b.kind, b.away), (Placed::Column, (1.0, 0.0)));
        assert!(near(b.origin, (fx + look.w + look.gap, fy)), "{b:?}");
        assert!(clears(&b, &wide, &parent, look.gap, AREA));
        let narrow = (0.0, 0.0, fx + look.w, 2000.0);
        let b = beside(&parent, (Placed::Column, (1000.0, 1000.0)), folder, None, &wide, &look, narrow).unwrap();
        assert!(b.away == (-1.0, 0.0) && near(b.origin, (fx - look.w - look.gap, fy)), "{b:?}");
        assert!(clears(&b, &wide, &parent, look.gap, narrow));
        // no room either side: none (the sub ring takes the parent's place)
        let tight = (folder.0 - 20.0, 0.0, folder.0 + folder.2 + 20.0, 2000.0);
        assert_eq!(beside(&parent, (Placed::Column, (1000.0, 1000.0)), folder, None, &wide, &look, tight), None);
    }

    // Programs' look: five 46 px icons, gap 24, in a row or a column round (1000, 1000)
    fn programs_line(formation: Formation) -> (RingLook, Vec<(f32, f32, f32, f32)>, Vec<(f32, f32)>) {
        let look = RingLook { gap: 24.0, ..RingLook::default() };
        let d = look.icon_d();
        (look, ring_at(&[d; 5], &RingLook { formation, ..look }), sizes(&[d; 5], &look))
    }

    #[test]
    fn a_sub_row_or_column_opens_on_the_pointers_side() {
        // from every folder: above the row's centre line (left of the column's) the sub line goes above (left), below
        // (right) or on it below (right); no room that side, the other
        for (formation, kind, row) in [(Formation::Row, Placed::Row, true), (Formation::Column, Placed::Column, false)] {
            let (look, parent, s) = programs_line(formation);
            let d = look.icon_d();
            for &folder in &parent {
                let (fx, fy) = (folder.0 + folder.2 / 2.0, folder.1 + folder.3 / 2.0);
                let at = |lean: f32| Some(if row { (fx + 5.0, fy + lean) } else { (fx + lean, fy + 5.0) });
                let side = |b: &Beside| if row { b.away.1 } else { b.away.0 };
                for (lean, want) in [(-30.0, -1.0), (-1.0, -1.0), (0.0, 1.0), (1.0, 1.0), (30.0, 1.0)] {
                    let b = beside(&parent, (kind, (1000.0, 1000.0)), folder, at(lean), &s, &look, AREA).unwrap();
                    let off = if row { b.origin.1 - fy } else { b.origin.0 - fx };
                    assert!(side(&b) == want && (off - want * (d + look.gap)).abs() < 1e-3, "{kind:?} {folder:?} from {lean}: {b:?}");
                    assert!(clears(&b, &s, &parent, look.gap, AREA));
                }
                let edge = if row { (0.0, fy - d / 2.0 - 30.0, 2000.0, 2000.0) } else { (fx - d / 2.0 - 30.0, 0.0, 2000.0, 2000.0) };
                let b = beside(&parent, (kind, (1000.0, 1000.0)), folder, at(-30.0), &s, &look, edge).unwrap();
                assert_eq!(side(&b), 1.0, "{kind:?} {folder:?} by the edge");
            }
        }
    }

    #[test]
    fn a_sub_line_on_the_pointers_side_goes_back_only_toward_its_parent() {
        // Programs' pick (hover, past 0, Swipe back): resting off the line's centre (30 px out or on the folder), the way
        // to each sub pill goes no Back (it crosses no parent pill and leads away from the parent); 60 px onto the
        // parent's far side, or onto a neighbour, does. The middle pill's too (no way of its own to the parent's centre).
        let t0 = Instant::now();
        for (formation, kind, line) in [(Formation::Row, Placed::Row, Line::Row), (Formation::Column, Placed::Column, Line::Column)] {
            let (look, parent, s) = programs_line(formation);
            for (k, &folder) in parent.iter().enumerate() {
                let (fx, fy) = (folder.0 + folder.2 / 2.0, folder.1 + folder.3 / 2.0);
                let pt = |along: f32, across: f32| if line == Line::Row { (fx + along, fy + across) } else { (fx + across, fy + along) };
                for across in [-30.0f32, -8.0, 8.0, 30.0] {
                    let a = pt(5.0, across);
                    let b = beside(&parent, (kind, (1000.0, 1000.0)), folder, Some(a), &s, &look, AREA).unwrap();
                    let picker = || {
                        let pills = beside_boxes(&b, &s).into_iter().map(|rect| PickPill { rect, folder: false, hover: true, hover_ms: 300 }).collect();
                        let back = BesideBack { parent: parent.clone(), folder: Some(k), toward: (-b.away.0, -b.away.1) };
                        RingPicker::new(RingPick::default(), a, 26.0, pills, false, None, t0).on_line(Some(line)).with_beside(Some(back), 20.0)
                    };
                    let walk = |to: (f32, f32)| {
                        let mut p = picker();
                        (0..=40u64)
                            .map(|j| (a.0 + (to.0 - a.0) * j as f32 / 40.0, a.1 + (to.1 - a.1) * j as f32 / 40.0))
                            .enumerate()
                            .any(|(j, q)| p.step(q, t0 + ms(8 * j as u64)).act == Some(PickAct::Back))
                    };
                    for c in &b.centres {
                        assert!(!walk((b.origin.0 + c.0, b.origin.1 + c.1)), "{kind:?} {k} from {across}: to {c:?}");
                    }
                    assert!(walk(pt(5.0, -across.signum() * 60.0)), "{kind:?} {k} from {across}: the far side");
                    let next = [pt(70.0, 0.0), pt(-70.0, 0.0)].into_iter().find(|&q| parent.iter().any(|&r| in_pill(r, q))).unwrap();
                    assert!(walk(next), "{kind:?} {k} from {across}: a neighbour");
                }
            }
        }
    }

    // A held sub ring `b`'s picker beside pill `k` of `parent` (round (1000, 1000)), opened at `at`, as App::show_ring
    // makes it
    fn beside_from(at: (f32, f32), parent: &[(f32, f32, f32, f32)], k: usize, b: &Beside, sizes: &[(f32, f32)], line: Option<Line>, t0: Instant) -> RingPicker {
        let pills = beside_boxes(b, sizes).into_iter().map(|rect| PickPill { rect, folder: false, hover: true, hover_ms: 300 }).collect();
        let back = BesideBack { parent: parent.to_vec(), folder: Some(k), toward: (-b.away.0, -b.away.1) };
        let f = parent[k];
        let from = beside_pick_at(at, (f.0 + f.2 / 2.0, f.1 + f.3 / 2.0), (1000.0, 1000.0), b);
        RingPicker::new(RingPick::default(), from, 26.0, pills, false, None, t0).on_line(line).with_beside(Some(back), 20.0)
    }

    // The pointer from `a` to `to` in 40 samples: whether any goes back, and the hover at `to`
    fn walk_beside(p: &mut RingPicker, a: (f32, f32), to: (f32, f32), t0: Instant) -> (bool, Option<usize>) {
        let mut back = false;
        let mut hovered = None;
        for j in 0..=40u64 {
            let s = p.step((a.0 + (to.0 - a.0) * j as f32 / 40.0, a.1 + (to.1 - a.1) * j as f32 / 40.0), t0 + ms(8 * j));
            back |= s.act == Some(PickAct::Back);
            hovered = s.hovered;
        }
        (back, hovered)
    }

    #[test]
    fn a_sub_ring_beside_its_parent_picks_from_its_folder_however_it_opened() {
        // A ring of 8, wide and icon-only, and from each folder a half circle of 5 icons, opened by a hover on the folder's
        // inner end or 40 px short of it, or by a drag far past (60 px out past the half circle): nothing hovered where a
        // hover opened it, a pointer 300 px out toward a pill from the folder's centre (from where a hover opened it)
        // hovers that pill, the way from where it opened to each pill's centre ends on it and goes back only over another
        // parent pill, and 80 px toward the parent goes back. Also on a screen 70 px round the ring, where the half
        // circle turns (or has no room): the drag went straight out all the same.
        let t0 = Instant::now();
        let look = RingLook::default();
        let d = look.icon_d();
        let s = sizes(&[d; 5], &look);
        let mut turned = 0;
        for (widths, tight) in [(vec![look.w; 8], false), (vec![d; 8], false), (vec![look.w; 8], true), (vec![d; 8], true)] {
            let parent = ring_at(&widths, &look);
            let bbox =
                parent.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |m, r| (m.0.min(r.0), m.1.min(r.1), m.2.max(r.0 + r.2), m.3.max(r.1 + r.3)));
            let area = if tight { (bbox.0 - 70.0, bbox.1 - 70.0, bbox.2 + 70.0, bbox.3 + 70.0) } else { AREA };
            for (k, &folder) in parent.iter().enumerate() {
                let Some(b) = beside(&parent, (Placed::Circle, (1000.0, 1000.0)), folder, None, &s, &look, area) else {
                    assert!(tight, "{widths:?} {k}: room");
                    continue;
                };
                let centres: Vec<(f32, f32)> = b.centres.iter().map(|c| (b.origin.0 + c.0, b.origin.1 + c.1)).collect();
                let f = (folder.0 + folder.2 / 2.0, folder.1 + folder.3 / 2.0);
                let l = (f.0 - 1000.0).hypot(f.1 - 1000.0);
                let out = ((f.0 - 1000.0) / l, (f.1 - 1000.0) / l);
                let inner = (0..200).map(|t| t as f32).take_while(|&t| in_pill(folder, (f.0 - out.0 * t, f.1 - out.1 * t))).last().unwrap() - 4.0;
                let hover = (f.0 - out.0 * inner, f.1 - out.1 * inner);
                let short = (f.0 - out.0 * (inner + 44.0), f.1 - out.1 * (inner + 44.0));
                let reach = centres.iter().map(|c| (c.0 - f.0) * out.0 + (c.1 - f.1) * out.1).fold(0.0f32, f32::max) + 60.0;
                let far = (f.0 + out.0 * reach, f.1 + out.1 * reach);
                turned += (b.away.0 * out.0 + b.away.1 * out.1 < 0.99) as usize;
                for (how, at, from) in [("hover", hover, hover), ("short", short, short), ("far", far, f)] {
                    let new = || beside_from(at, &parent, k, &b, &s, None, t0);
                    if how != "far" {
                        assert_eq!(
                            new().step(at, t0),
                            PickStep { hovered: None, dwell: None, act: None, back: false },
                            "{widths:?} {k} {how}: where it opened"
                        );
                    }
                    for (i, &c) in centres.iter().enumerate() {
                        let m = (c.0 - from.0).hypot(c.1 - from.1);
                        let aim = (from.0 + (c.0 - from.0) / m * 300.0, from.1 + (c.1 - from.1) / m * 300.0);
                        assert_eq!(new().step(aim, t0).hovered, Some(i), "{widths:?} {k} {how}: aimed at {i}");
                        let over = (0..=40)
                            .map(|j| j as f32 / 40.0)
                            .any(|t| parent.iter().enumerate().any(|(n, &r)| n != k && in_pill(r, (at.0 + (c.0 - at.0) * t, at.1 + (c.1 - at.1) * t))));
                        assert_eq!(walk_beside(&mut new(), at, c, t0), (over, Some(i)), "{widths:?} {k} {how}: to {i}");
                    }
                    assert!(walk_beside(&mut new(), at, (from.0 - b.away.0 * 80.0, from.1 - b.away.1 * 80.0), t0).0, "{widths:?} {k} {how}: back");
                }
            }
        }
        assert!(turned >= 2, "{turned} turned");
    }

    #[test]
    fn a_sub_row_beside_a_row_picks_from_its_folder_however_it_opened() {
        // Programs' row, from each folder a row of 5 below it, opened on the folder (a hover) or 120 px below it, past the
        // sub row (a drag far past): the way from where it opened to each sub pill's centre never goes back and ends on
        // it, and the way up past the parent goes back
        let t0 = Instant::now();
        let (look, parent, s) = programs_line(Formation::Row);
        for (k, &folder) in parent.iter().enumerate() {
            let (fx, fy) = (folder.0 + folder.2 / 2.0, folder.1 + folder.3 / 2.0);
            for (how, at) in [("hover", (fx + 5.0, fy + 8.0)), ("far", (fx + 5.0, fy + 120.0))] {
                let b = beside(&parent, (Placed::Row, (1000.0, 1000.0)), folder, Some(at), &s, &look, AREA).unwrap();
                assert_eq!(b.away, (0.0, 1.0));
                let new = || beside_from(at, &parent, k, &b, &s, Some(Line::Row), t0);
                for (i, c) in b.centres.iter().enumerate() {
                    let c = (b.origin.0 + c.0, b.origin.1 + c.1);
                    assert_eq!(walk_beside(&mut new(), at, c, t0), (false, Some(i)), "{k} {how}: to {i}");
                }
                assert!(walk_beside(&mut new(), at, (fx + 5.0, fy - 60.0), t0).0, "{k} {how}: back");
            }
        }
    }

    #[test]
    fn a_sub_ring_turns_where_the_screen_ends() {
        let look = RingLook::default();
        let d = look.icon_d();
        let s = sizes(&[d; 5], &look);
        // a ring near the top of the screen: its top folder's half circle of 3 has no room up, so it turns
        let three = sizes(&[d; 3], &look);
        let parent: Vec<_> = ring_at(&[d; 8], &look).into_iter().map(|(x, y, w, h)| (x, y - 700.0, w, h)).collect();
        let top = parent.iter().copied().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        let area = (0.0, top.1 - 68.0, 2000.0, 2000.0);
        let b = beside(&parent, (Placed::Circle, (1000.0, 300.0)), top, None, &three, &look, area).expect("turned");
        assert!(b.away.1 > -0.99 && clears(&b, &three, &parent, look.gap, area), "{b:?}");
        // a screen hardly bigger than the ring: none
        let bbox = parent.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |m, r| (m.0.min(r.0), m.1.min(r.1), m.2.max(r.0 + r.2), m.3.max(r.1 + r.3)));
        assert_eq!(beside(&parent, (Placed::Circle, (1000.0, 300.0)), top, None, &s, &look, (bbox.0 - 5.0, bbox.1 - 5.0, bbox.2 + 5.0, bbox.3 + 5.0)), None);
        // a grandparent in the way: clear of it too
        let ring = ring_at(&[d; 8], &look);
        let right = ring.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        let grand = [(right.0 + right.2 + 20.0, 900.0, 200.0, 200.0)];
        let all: Vec<_> = ring.iter().copied().chain(grand).collect();
        let b = beside(&all, (Placed::Circle, (1000.0, 1000.0)), right, None, &s, &look, AREA).unwrap();
        assert!(clears(&b, &s, &all, look.gap, AREA), "{b:?}");
    }

    #[test]
    fn rings_lie_as_their_look_lays_them_out() {
        let look = RingLook::default();
        let d = look.icon_d();
        let f = |formation, w: f32| placed_of(&[w; 4], &RingLook { formation, ..look });
        assert_eq!(f(Formation::Row, d), Some(Placed::Row));
        assert_eq!(f(Formation::Row, look.w), Some(Placed::Circle), "a row of labels is a circle");
        assert_eq!(f(Formation::Column, look.w), Some(Placed::Column));
        assert_eq!(
            (f(Formation::Hexagon, d), f(Formation::Square, d), f(Formation::Circle, d)),
            (Some(Placed::Circle), Some(Placed::Circle), Some(Placed::Circle))
        );
        assert_eq!(f(Formation::Sphere, d), None);
    }

    // picker()'s ring as a parent, its right pill (a folder) opened at (650, 500): three icons beside it on the right
    fn beside_picker(back: bool, t0: Instant) -> RingPicker {
        let parent: Vec<_> = picker(RingPick::default(), false, None, t0).pills.iter().map(|p| p.rect).collect();
        let icon = |cx: f32, cy: f32| PickPill { rect: (cx - 23.0, cy - 23.0, 46.0, 46.0), folder: false, hover: true, hover_ms: 300 };
        let pills = vec![icon(760.0, 440.0), icon(790.0, 500.0), icon(760.0, 560.0)];
        RingPicker::new(RingPick::default(), (650.0, 500.0), 26.0, pills, back, None, t0)
            .with_beside(Some(BesideBack { parent, folder: Some(0), toward: (-1.0, 0.0) }), 20.0)
    }

    #[test]
    fn a_sub_ring_beside_its_parent_goes_back_by_pointing_at_it() {
        let t0 = Instant::now();
        // toward its pills: the pie from where it opened, never back
        let mut p = beside_picker(false, t0);
        for (i, x) in [660.0, 680.0, 700.0, 740.0, 790.0].into_iter().enumerate() {
            let s = p.step((x, 500.0), t0 + ms(8 * i as u64));
            assert_eq!(s.act, None, "at {x}");
            assert_eq!(s.hovered, (x >= 680.0).then_some(1), "at {x}");
        }
        // back over the folder: 20 px past the dead zone the parent's way, nothing hovered on the way
        let mut p = beside_picker(false, t0);
        let s = p.step((622.0, 500.0), t0);
        assert_eq!((s.hovered, s.act), (None, None), "28 px back, on the folder");
        assert_eq!(p.step((605.0, 500.0), t0 + ms(8)).act, None, "45 px");
        assert_eq!(p.step((603.0, 500.0), t0 + ms(16)).act, Some(PickAct::Back));
        assert_eq!(p.step((560.0, 500.0), t0 + ms(24)).act, None, "once");
        // re-armed out of the dead zone some other way, then again
        p.step((660.0, 530.0), t0 + ms(32));
        assert_eq!(p.step((600.0, 500.0), t0 + ms(40)).act, Some(PickAct::Back));
        // over a parent pill (not the folder): back at once, nothing hovered
        let mut p = beside_picker(false, t0);
        p.step((660.0, 470.0), t0);
        let s = p.step((560.0, 395.0), t0 + ms(8));
        assert_eq!((s.hovered, s.act), (None, Some(PickAct::Back)), "the up pill's end");
        assert_eq!(p.step((520.0, 385.0), t0 + ms(16)).act, None, "once");
        // the folder alone, off the parent's way (up its length), isn't
        let mut p = beside_picker(false, t0);
        assert_eq!(p.step((660.0, 485.0), t0).act, None);
        assert_eq!(p.step((690.0, 498.0), t0 + ms(8)).act, None);
        // its centre still goes back, round where it opened
        let mut p = beside_picker(true, t0);
        p.step((700.0, 500.0), t0);
        p.step((655.0, 505.0), t0 + ms(10));
        assert_eq!(p.step((655.0, 505.0), t0 + ms(310)).act, Some(PickAct::Back));
        // left open for clicking: never
        let mut p = beside_picker(false, t0);
        p.set_free();
        assert_eq!(p.step((560.0, 395.0), t0).act, None);
    }

    #[test]
    fn a_parent_gone_back_to_lights_the_pill_under_the_pointer() {
        let t0 = Instant::now();
        // picker()'s ring, its right folder opened, the sub ring beside it gone back: the folder quiet and inert until
        // left, the pill the pointer points at lit at once
        let mut p = picker(RingPick::default(), false, None, t0);
        p.step((640.0, 500.0), t0);
        p.back_again(Some(0), t0 + ms(400));
        let s = p.step((640.0, 500.0), t0 + ms(408));
        assert_eq!((s.hovered, s.dwell), (None, None));
        assert_eq!(p.step((640.0, 500.0), t0 + ms(1400)).act, None);
        assert_eq!(p.step((505.0, 390.0), t0 + ms(1408)).hovered, Some(3));
        let mut p = picker(RingPick::default(), false, None, t0);
        p.back_again(Some(0), t0);
        assert_eq!(p.step((500.0, 640.0), t0 + ms(8)).hovered, Some(1), "another pill at once");
    }

    #[test]
    fn a_sphere_gone_back_to_keeps_its_front_folder_quiet() {
        // A sphere's hover is its front pill (App::hover_tick, step_on): its folder still in front is unlit and opens
        // nothing, until another pill comes to the front
        let t0 = Instant::now();
        let mut p = picker(RingPick::default(), false, None, t0);
        p.back_again(Some(0), t0);
        let s = p.step_on((520.0, 500.0), Some(0), t0 + ms(8));
        assert_eq!((s.hovered, s.dwell, s.act), (None, None, None));
        assert_eq!(p.step_on((520.0, 500.0), Some(0), t0 + ms(1400)).act, None);
        assert_eq!(p.step_on((520.0, 500.0), Some(2), t0 + ms(1408)).hovered, Some(2));
    }

    #[test]
    fn a_ring_gone_back_to_is_quiet_until_the_pointer_moves_on() {
        let t0 = Instant::now();
        let up_left = Some(-3.0 * std::f32::consts::FRAC_PI_4);
        // Back on its folder (the right pill): not lit, no dwell, no pick past, until the hover leaves it
        let mut p = picker(RingPick { past: 20.0, ..Default::default() }, false, Some(0), t0).with_swipe(up_left, 20.0);
        let s = p.step((600.0, 500.0), t0);
        assert_eq!((s.hovered, s.dwell), (None, None));
        assert_eq!(p.step((640.0, 500.0), t0 + ms(1000)).act, None);
        assert_eq!(p.step((800.0, 500.0), t0 + ms(1010)).act, None, "no pick past");
        p.step((505.0, 600.0), t0 + ms(1020));
        assert_eq!(p.step((600.0, 500.0), t0 + ms(1030)).hovered, Some(0), "lit again once it was left");
        // and its own swipe back waits: the pointer already out that way (a nested ring's one flick) goes back no further
        let mut p = picker(RingPick::default(), false, Some(0), t0).with_swipe(up_left, 20.0).came_back(Some(0));
        assert_eq!(p.step((430.0, 430.0), t0).act, None);
        assert_eq!(p.step((400.0, 400.0), t0 + ms(8)).act, None, "moving on out that way");
        p.step((505.0, 600.0), t0 + ms(16));
        assert_eq!(p.step((440.0, 440.0), t0 + ms(24)).act, Some(PickAct::Back), "after leaving the way");
    }

    #[test]
    fn one_flick_goes_back_one_ring_even_through_the_centre() {
        let t0 = Instant::now();
        // picker()'s ring without its down pill, gone back to, its own parent below: a flick that comes in from above
        // goes through the centre and on down, past where it would go back, and doesn't
        let down = || {
            let mut p = picker(RingPick::default(), false, Some(0), t0);
            p.pills.remove(1);
            p.with_swipe(Some(std::f32::consts::FRAC_PI_2), 20.0).came_back(None)
        };
        let mut p = down();
        for (i, y) in [491.0, 500.0, 515.0, 540.0, 560.0, 620.0].into_iter().enumerate() {
            assert_eq!(p.step((500.0, y), t0 + ms(8 * i as u64)).act, None, "at {y}");
        }
        // out of the dead zone some other way, then down again: back
        p.step((560.0, 500.0), t0 + ms(60));
        assert_eq!(p.step((500.0, 560.0), t0 + ms(68)).act, Some(PickAct::Back));
        // or after a rest short of where it goes back (one past it doesn't count)
        // (waiting: only the pause short of it can change anything with the pointer still, so the ticker may rest)
        let mut p = down();
        assert!(p.waiting(t0));
        p.step((500.0, 560.0), t0);
        assert_eq!(p.step((501.0, 560.0), t0 + ms(400)).act, None);
        assert_eq!(p.step((501.0, 560.0), t0 + ms(408)).act, None, "rested out there: still off");
        assert!(!p.waiting(t0 + ms(408)), "out there time alone arms nothing");
        p.step((500.0, 530.0), t0 + ms(416));
        assert!(p.waiting(t0 + ms(500)), "the pause is running");
        assert_eq!(p.step((501.0, 530.0), t0 + ms(716)).act, None, "rested short of it: armed");
        assert!(!p.waiting(t0 + ms(716)));
        assert_eq!(p.step((501.0, 562.0), t0 + ms(724)).act, Some(PickAct::Back));
    }

    #[test]
    fn a_nested_flick_replayed_goes_back_one_ring() {
        use std::f32::consts::FRAC_PI_2;
        let t0 = Instant::now();
        // The real sequence: sub2 (three pills, a gap toward sub1 below it) opened 55 px above sub1's centre; one
        // flick down at about 1 px/ms. sub2 goes back once at 46 px; sub1, shown by that Back as App::show_ring makes it
        // (a fresh picker, came_back, whatever folder it left through), first sees the pointer some ticks later, already
        // deep in its own way down to the root, and the flick goes on through it: nothing more
        let look = RingLook::default();
        let ring = |c: (f32, f32), toward: f32| {
            let pills = ring_layout(&[look.w; 3], &look)
                .iter()
                .map(|&(x, y)| PickPill { rect: (c.0 + x - 75.0, c.1 + y - 20.0, 150.0, 40.0), folder: false, hover: true, hover_ms: 300 })
                .collect();
            RingPicker::new(RingPick::default(), c, 26.0, pills, false, None, t0).with_swipe(Some(toward), 20.0)
        };
        let (sub1, sub2) = ((500.0, 500.0), (500.0, 445.0));
        let mut p = ring(sub2, FRAC_PI_2);
        let mut back = None;
        for k in 0..=50 {
            if p.step((500.0, 445.0 + k as f32), t0 + ms(k)).act == Some(PickAct::Back) {
                back = Some(k);
                break;
            }
        }
        assert_eq!(back, Some(46), "sub2 goes back 46 px down");
        // the core's ring 30 ms later: the pointer 30 px on, past sub1's centre and its trigger on the way down
        for first in [521.0f32, 560.0, 600.0] {
            let mut p = ring(sub1, FRAC_PI_2).came_back(None);
            let flick = (0..60).map(|k| first + 2.0 * k as f32);
            assert!(flick.enumerate().all(|(k, y)| p.step((500.0 + 0.1 * k as f32, y), t0 + ms(76 + 2 * k as u64)).act.is_none()), "first seen at {first}");
        }
    }

    #[test]
    fn a_nested_flick_from_above_the_parent_goes_back_one_ring() {
        use std::f32::consts::FRAC_PI_2;
        let t0 = Instant::now();
        // sub1's three pills and their gap toward the root below, its folder Deeper on
        // top; sub2 opened 91 px above sub1's centre, on Deeper. One motion down, a 4 px step every 15 ms (about 270
        // px/s) or 200 px in 187 ms: sub2 goes back 46 px down, so sub1 first sees the pointer 45 px above its centre (in
        // Deeper's slice), and the motion runs on down through the centre into sub1's way: nothing more
        let look = RingLook::default();
        let ring = |c: (f32, f32), n: usize| {
            let pills = ring_layout(&vec![look.w; n], &look)
                .iter()
                .map(|&(x, y)| PickPill { rect: (c.0 + x - 75.0, c.1 + y - 20.0, 150.0, 40.0), folder: false, hover: true, hover_ms: 300 })
                .collect();
            RingPicker::new(RingPick::default(), c, 26.0, pills, false, None, t0).with_swipe(Some(FRAC_PI_2), 20.0)
        };
        let up = ring_layout(&[look.w; 3], &look).iter().position(|q| q.0.abs() < 1.0 && q.1 < 0.0);
        assert!(up.is_some(), "Deeper on top");
        for (step, every) in [(4.0f32, 15u64), (200.0 / 187.0 * 8.0, 8)] {
            let at = |k: u64| (500.0, 409.0 + step * k as f32);
            let mut sub2 = ring((500.0, 409.0), 3);
            let k = (0..100).find(|&k| sub2.step(at(k), t0 + ms(every * k)).act == Some(PickAct::Back)).expect("sub2 goes back");
            assert!((at(k).1 - 455.0).abs() <= step, "at {:?}", at(k));
            let mut sub1 = ring((500.0, 500.0), 3).came_back(up);
            let fired = (k + 1..k + 80).find(|&j| at(j).1 < 640.0 && sub1.step(at(j), t0 + ms(every * j)).act == Some(PickAct::Back));
            assert_eq!(fired.map(at), None, "{step} px every {every} ms: one Back");
        }
        // a pause short of the trigger, or out some other way (not Deeper's way), and it goes back
        let mut p = ring((500.0, 500.0), 3).came_back(up);
        p.step((500.0, 520.0), t0);
        assert_eq!(p.step((502.0, 520.0), t0 + ms(150)).act, None, "paused: armed");
        assert_eq!(p.step((500.0, 560.0), t0 + ms(158)).act, Some(PickAct::Back));
        let mut p = ring((500.0, 500.0), 3).came_back(up);
        p.step((500.0, 440.0), t0);
        p.step((500.0, 520.0), t0 + ms(8));
        assert_eq!(p.step((500.0, 560.0), t0 + ms(16)).act, None, "out Deeper's way: still off");
        p.step((440.0, 500.0), t0 + ms(24));
        assert_eq!(p.step((500.0, 560.0), t0 + ms(32)).act, Some(PickAct::Back), "out another pill's way: armed");
    }

    #[test]
    fn the_folder_gone_back_to_wakes_off_it() {
        let t0 = Instant::now();
        // Back with the pointer in the centre: moving onto the folder lights it and it opens after its hover time
        let mut p = picker(RingPick::default(), false, Some(0), t0);
        p.step((505.0, 505.0), t0);
        let s = p.step((600.0, 500.0), t0 + ms(10));
        assert_eq!((s.hovered, s.dwell), (Some(0), Some(0.0)));
        assert_eq!(p.step((600.0, 500.0), t0 + ms(310)).act, Some(PickAct::OpenSub(0, (600.0, 500.0))));
        // Back onto it: unlit, until the pointer goes into the centre; back on it, it opens
        let mut p = picker(RingPick::default(), false, Some(0), t0);
        assert_eq!(p.step((600.0, 500.0), t0).hovered, None);
        p.step((505.0, 505.0), t0 + ms(10));
        p.step((600.0, 500.0), t0 + ms(20));
        assert_eq!(p.step((600.0, 500.0), t0 + ms(320)).act, Some(PickAct::OpenSub(0, (600.0, 500.0))));
    }

    #[test]
    fn aiming_at_a_pill_beside_the_way_never_goes_back() {
        use std::f32::consts::PI;
        let t0 = Instant::now();
        // The editor's ring of 1–10 pills, wide and icon-only, its parent up-left: straight at either pill beside the way
        // (toward it or the gap nearest it), a degree into either, or a slice (180° / (n + 1)) or more off it, never goes
        // back; within its way it does
        let look = RingLook::default();
        let parent = -3.0 * PI / 4.0;
        for w in [look.w, look.icon_d()] {
            for n in 1..=10 {
                let h = if w < look.w { w } else { look.h };
                let pos = ring_layout(&vec![w; n], &look);
                let sw = || swipe_picker(&vec![w; n], &look, parent, t0);
                let a = sw().swipe.map_or(parent, |s| s.0);
                let path = |to: f32| {
                    let mut p = sw();
                    (1..=30).any(|k| p.step((500.0 + 10.0 * k as f32 * to.cos(), 500.0 + 10.0 * k as f32 * to.sin()), t0).act == Some(PickAct::Back))
                };
                let slice = PI / (n + 1) as f32;
                let near: Vec<f32> = pos.iter().map(|q| q.1.atan2(q.0)).filter(|t| wrap_angle(t - a).abs() < 2.5 * slice).collect();
                assert!(!near.is_empty(), "{n} pills of {w}: pills beside it");
                // (and a degree into each pill beside it, past the edge nearest the way)
                let edges = pos.iter().filter_map(|&q| angle_span(q, w, h)).filter(|s| wrap_angle(s.0 - a).abs() < 2.5 * slice).map(|(t, lo, hi)| {
                    if wrap_angle(t + lo - a).abs() < wrap_angle(t + hi - a).abs() {
                        t + lo + 1f32.to_radians()
                    } else {
                        t + hi - 1f32.to_radians()
                    }
                });
                for to in near.iter().copied().chain(edges).chain([1.0, 1.5, 2.0].into_iter().flat_map(|s| [a - s * slice, a + s * slice])) {
                    assert!(!path(to), "{n} pills of {w}: toward {to}");
                }
                let half = sw().swipe.map_or(0.0, |s| s.1);
                assert!(path(a) && path(a + 0.9 * half) && path(a - 0.9 * half), "{n} pills of {w}: its core goes back");
            }
        }
    }

    #[test]
    fn the_centres_rest_starts_again_at_the_dead_zone() {
        let t0 = Instant::now();
        // With backCentre and swipe back, nothing is hovered on the way or in the centre: crossing into the centre
        // starts its rest anew, so time on the way doesn't count
        let mut p = picker(RingPick::default(), true, None, t0).with_swipe(Some(-3.0 * std::f32::consts::FRAC_PI_4), 20.0);
        p.step((505.0, 560.0), t0);
        p.step((475.0, 475.0), t0 + ms(10));
        assert_eq!(p.step((475.0, 475.0), t0 + ms(260)).act, None, "on the way, under the margin");
        p.step((505.0, 505.0), t0 + ms(270));
        assert_eq!(p.step((505.0, 505.0), t0 + ms(569)).act, None);
        assert_eq!(p.step((505.0, 505.0), t0 + ms(570)).act, Some(PickAct::Back));
    }

    #[test]
    fn the_back_arrow_and_the_centre_go_back_only_when_on() {
        let t0 = Instant::now();
        // With swipe back on too, out past the arrow's outer edge (120 + 75) goes back at once, without past or a rest
        let mut p = back_picker(RingPick { hover: false, ..Default::default() }, t0);
        p.step((440.0, 500.0), t0);
        assert_eq!(p.step((306.0, 500.0), t0 + ms(8)).act, None);
        assert_eq!(p.step((304.0, 500.0), t0 + ms(16)).act, Some(PickAct::Back));
        let mut p = back_picker(RingPick { hover: false, back_swipe: false, ..Default::default() }, t0);
        p.step((440.0, 500.0), t0);
        assert_eq!(p.step((200.0, 500.0), t0 + ms(16)).act, None, "swipe off: only a rest or a drag past");
        // No arrow: nothing is hovered as the way back, however long it rests
        let mut p = picker(RingPick::default(), false, None, t0);
        assert!((0..5).all(|i| !p.step((420.0, 500.0), t0 + ms(i * 200)).back));
        // The centre goes back only for a sub ring with backCentre (show_ring passes `back`)
        let mut p = picker(RingPick::default(), false, None, t0);
        p.step((505.0, 560.0), t0);
        p.step((505.0, 505.0), t0 + ms(10));
        assert_eq!(p.step((505.0, 505.0), t0 + ms(2000)).act, None);
    }

    #[test]
    fn dragging_past_a_pill_picks_it() {
        let t0 = Instant::now();
        let past = RingPick { past: 20.0, ..Default::default() };
        // Down: its edge is 120 + 20 (half its height) from the centre; picked 20 px past that, not before
        let mut p = picker(past, false, None, t0);
        assert_eq!(p.step((500.0, 659.0), t0).act, None);
        assert_eq!(p.step((500.0, 660.0), t0 + ms(8)).act, Some(PickAct::Pick(1)));
        assert_eq!(p.step((500.0, 700.0), t0 + ms(16)).act, None, "once");
        // Left, by its direction: its edge is 120 + 75 (half its width) out
        let mut p = picker(past, false, None, t0);
        assert_eq!(p.step((286.0, 495.0), t0).act, None);
        assert_eq!(p.step((280.0, 495.0), t0).act, Some(PickAct::Pick(2)));
        // Off: never, however far
        let mut p = picker(RingPick::default(), false, None, t0);
        assert_eq!(p.step((500.0, 1000.0), t0).act, None);
    }

    #[test]
    fn a_folder_dragged_past_opens_where_the_pointer_crossed() {
        let t0 = Instant::now();
        // Release mode: dragging past opens it all the same, on the circle 215 px out (120 + 75 + 20)
        let mut p = picker(RingPick { hover: false, past: 20.0, ..Default::default() }, false, None, t0);
        let Some(PickAct::OpenSub(0, (x, y))) = p.step((750.0, 530.0), t0).act else { panic!("opens the folder") };
        let k = 215.0 / 250.0f32.hypot(30.0);
        assert!((x - (500.0 + 250.0 * k)).abs() < 0.01 && (y - (500.0 + 30.0 * k)).abs() < 0.01, "at {x}, {y}");
        assert!((x - 500.0).hypot(y - 500.0) - 215.0 < 0.01);
    }

    #[test]
    fn left_open_for_clicking_only_dragging_past_acts() {
        let t0 = Instant::now();
        let mut p = picker(RingPick { past: 20.0, ..Default::default() }, true, None, t0);
        p.set_free();
        // No dwell on the folder, no way back from the centre
        p.step((560.0, 500.0), t0);
        assert_eq!(p.step((560.0, 500.0), t0 + ms(2000)), PickStep { hovered: Some(0), dwell: None, act: None, back: false });
        p.step((505.0, 505.0), t0 + ms(2010));
        assert_eq!(p.step((505.0, 505.0), t0 + ms(4000)).act, None);
        // Dragged past: a pill is picked, and a folder too (its sub ring opens for clicking, as a click would)
        assert_eq!(p.step((500.0, 660.0), t0 + ms(4010)).act, Some(PickAct::Pick(1)));
        assert_eq!(p.step((750.0, 530.0), t0 + ms(4020)).act, Some(PickAct::Pick(0)));
    }

    // Five 46 px circles in a row through (500, 500), 58 apart (ring_layout's row), the last a folder; or a column
    fn line_picker(pick: RingPick, line: Line, t0: Instant) -> RingPicker {
        let pills = (0..5)
            .map(|k| {
                let c = 500.0 + (k as f32 - 2.0) * 58.0;
                let (cx, cy) = if line == Line::Row { (c, 500.0) } else { (500.0, c) };
                PickPill { rect: (cx - 23.0, cy - 23.0, 46.0, 46.0), folder: k == 4, hover: pick.hover, hover_ms: pick.hover_ms }
            })
            .collect();
        RingPicker::new(pick, (500.0, 500.0), 26.0, pills, false, None, t0).on_line(Some(line))
    }

    #[test]
    fn a_line_picks_the_pill_nearest_along_it() {
        let t0 = Instant::now();
        let mut p = line_picker(RingPick::default(), Line::Row, t0);
        // Opened on the middle pill: the dead zone keeps it from being hovered until the pointer moves
        assert_eq!(p.step((500.0, 500.0), t0).hovered, None);
        assert_eq!(p.step((520.0, 505.0), t0).hovered, None);
        // Then the pill nearest along the row, however far across it or past its end
        assert_eq!(p.step((530.0, 500.0), t0).hovered, Some(3));
        assert_eq!(p.step((505.0, 540.0), t0).hovered, Some(2), "straight down: the middle one");
        assert_eq!(p.step((450.0, 380.0), t0).hovered, Some(1));
        assert_eq!(p.step((900.0, 520.0), t0).hovered, Some(4));
        assert_eq!(p.step((-300.0, 500.0), t0).hovered, Some(0));
        // A column: along y
        let mut p = line_picker(RingPick::default(), Line::Column, t0);
        assert_eq!(p.step((500.0, 520.0), t0).hovered, None);
        assert_eq!(p.step((560.0, 505.0), t0).hovered, Some(2), "sideways: the middle one");
        assert_eq!(p.step((480.0, 440.0), t0).hovered, Some(1));
        assert_eq!(p.step((520.0, 700.0), t0).hovered, Some(4));
        // The folder at the end dwells and opens its sub ring where the pointer rests
        let mut p = line_picker(RingPick::default(), Line::Row, t0);
        assert_eq!(p.step((640.0, 510.0), t0).dwell, Some(0.0));
        assert_eq!(p.step((640.0, 510.0), t0 + ms(300)).act, Some(PickAct::OpenSub(4, (640.0, 510.0))));
    }

    #[test]
    fn a_line_is_dragged_past_across_it_or_beyond_its_end() {
        let t0 = Instant::now();
        let past = RingPick { past: 20.0, ..Default::default() };
        // Across the row: 20 px out of the pill's box (23 + 20 from the line)
        let mut p = line_picker(past, Line::Row, t0);
        assert_eq!(p.step((442.0, 542.0), t0).act, None);
        assert_eq!(p.step((442.0, 543.0), t0 + ms(8)).act, Some(PickAct::Pick(1)));
        let mut p = line_picker(past, Line::Row, t0);
        assert_eq!(p.step((500.0, 457.0), t0).act, Some(PickAct::Pick(2)), "the middle one, up");
        // Along it only past the end away from the centre (toward the centre the next pill takes the hover first)
        let mut p = line_picker(past, Line::Row, t0);
        assert_eq!(p.step((342.0, 500.0), t0).act, None);
        assert_eq!(p.step((341.0, 500.0), t0).act, Some(PickAct::Pick(0)));
        let mut p = line_picker(past, Line::Row, t0);
        assert_eq!((p.step((530.0, 500.0), t0).hovered, p.step((530.0, 500.0), t0).act), (Some(3), None));
        // The folder at the end opens on its box grown by past, where the pointer crossed it
        let mut p = line_picker(RingPick { hover: false, ..past }, Line::Row, t0);
        assert_eq!(p.step((700.0, 530.0), t0).act, Some(PickAct::OpenSub(4, (659.0, 530.0))));
        // A column: across is sideways
        let mut p = line_picker(past, Line::Column, t0);
        assert_eq!(p.step((457.0, 558.0), t0).act, Some(PickAct::Pick(3)));
    }

    // A fixed ring picks only the pill under the pointer: none far along its row, no dragging past, a folder still dwells
    #[test]
    fn a_fixed_ring_picks_the_pill_under_the_pointer() {
        let t0 = Instant::now();
        let past = RingPick { past: 20.0, ..Default::default() };
        let mut p = line_picker(past, Line::Row, t0).pointed((0.0, 0.0));
        assert_eq!(p.step((900.0, 520.0), t0).hovered, None, "far along the row");
        assert_eq!(p.step((450.0, 380.0), t0).hovered, None);
        assert_eq!(p.step((558.0, 500.0), t0).hovered, Some(3), "on a pill");
        assert_eq!(p.step((500.0, 500.0), t0).hovered, Some(2), "the middle one at once: no dead zone");
        assert_eq!(p.step((442.0, 543.0), t0 + ms(8)).act, None, "no dragging past");
        let mut p = line_picker(RingPick::default(), Line::Row, t0).pointed((0.0, 0.0));
        assert_eq!(p.step((616.0, 500.0), t0).dwell, Some(0.0));
        assert_eq!(p.step((616.0, 500.0), t0 + ms(300)).act, Some(PickAct::OpenSub(4, (616.0, 500.0))), "dwell on the folder");
        // Opened with the folder under the resting pointer, it stays shut until the pointer leaves it and comes back
        let mut p = line_picker(RingPick::default(), Line::Row, t0).pointed((616.0, 500.0));
        assert_eq!(p.step((616.0, 500.0), t0).act, None);
        assert_eq!(p.step((616.0, 500.0), t0 + ms(900)).act, None, "no dwell where it opened");
        assert_eq!(p.step((558.0, 500.0), t0 + ms(950)).hovered, Some(3));
        assert_eq!(p.step((616.0, 500.0), t0 + ms(1000)).dwell, Some(0.0));
        assert_eq!(p.step((616.0, 500.0), t0 + ms(1300)).act, Some(PickAct::OpenSub(4, (616.0, 500.0))), "moved onto it: it dwells");
    }

    // Only a row, a column or a square opens at a fixed spot (settings/look.js FIXED_LAYOUTS), and only when its position
    // is exactly "fixed"; a missing or bad spot is the middle, an out of range one clamped
    #[test]
    fn fixed_spots() {
        let at = Some((0.25, 0.75));
        for f in [Formation::Row, Formation::Column, Formation::Square] {
            assert_eq!(fixed_spot(f, Some("fixed"), at), Some((0.25, 0.75)), "{f:?}");
        }
        for f in [Formation::Circle, Formation::Hexagon, Formation::Sphere] {
            assert_eq!(fixed_spot(f, Some("fixed"), at), None, "{f:?}");
        }
        assert_eq!((fixed_spot(Formation::Row, Some("cursor"), at), fixed_spot(Formation::Row, None, at)), (None, None));
        assert_eq!(fixed_spot(Formation::Square, Some("fixed"), Some((f64::NAN, 0.2))), Some((0.5, 0.2)));
        assert_eq!(fixed_spot(Formation::Column, Some("fixed"), None), Some((0.5, 0.5)));
        assert_eq!(fixed_spot(Formation::Row, Some("fixed"), Some((-1.0, 2.0))), Some((0.0, 1.0)));
        // Its box centred there, kept MARGIN inside the area as App::clamp keeps a ring
        let bbox = (40.0, 60.0, 200.0, 100.0);
        assert_eq!(spot_box(bbox, (0.5, 0.5), (1000.0, 800.0), 12.0), (400.0, 350.0));
        assert_eq!(spot_box(bbox, (0.0, 0.0), (1000.0, 800.0), 12.0), (12.0, 12.0));
        assert_eq!(spot_box(bbox, (1.0, 1.0), (1000.0, 800.0), 12.0), (788.0, 688.0));
        // and back: a box's centre is its spot, to 4 decimals, each 0–1
        let (x, y) = spot_box(bbox, (0.25, 0.75), (1000.0, 800.0), 12.0);
        assert_eq!(spot_of((x + 100.0, y + 50.0), (1000.0, 800.0)), (0.25, 0.75));
        assert_eq!(spot_of((123.456, -5.0), (1000.0, 800.0)), (0.1235, 0.0));
        assert_eq!(spot_of((1200.0, 400.0), (1000.0, 800.0)), (1.0, 0.5));
    }

    // A release with nothing chosen: a tap keeps the ring unless its tap pill runs (as it always did); a hold keeps only a
    // fixed ring
    #[test]
    fn a_release_keeps_a_tap_or_a_fixed_ring() {
        for (tapped, tap_pill, fixed, keep) in [
            (true, false, false, true),
            (true, true, false, false),
            (false, false, false, false),
            (false, true, false, false),
            (true, false, true, true),
            (true, true, true, false),
            (false, false, true, true),
            (false, true, true, true),
        ] {
            assert_eq!(release_keeps(tapped, tap_pill, fixed), keep, "tapped {tapped}, tap pill {tap_pill}, fixed {fixed}");
            if !fixed {
                assert_eq!(keep, tapped && !tap_pill, "as before for a ring at the cursor");
            }
        }
    }

    #[test]
    fn a_folder_opens_as_its_sub_ring_says() {
        let t0 = Instant::now();
        let release = RingPick { hover: false, ..Default::default() };
        // A ring in hover mode, its folder's sub ring in release mode: no dwell, however long
        let mut p = picker_to(RingPick::default(), release, false, None, t0);
        assert_eq!(p.step((560.0, 500.0), t0).dwell, None);
        assert_eq!(p.step((560.0, 500.0), t0 + ms(5000)).act, None);
        // The reverse: it dwells, for the sub ring's hover time
        let sub = RingPick { hover_ms: 600, ..Default::default() };
        let mut p = picker_to(release, sub, false, None, t0);
        assert_eq!(p.dwell_ms(Some(0)), 600);
        assert_eq!(p.step((560.0, 500.0), t0).dwell, Some(0.0));
        assert_eq!(p.step((560.0, 500.0), t0 + ms(599)).act, None);
        assert_eq!(p.step((560.0, 500.0), t0 + ms(600)).act, Some(PickAct::OpenSub(0, (560.0, 500.0))));
        // Its centre's way back is the ring's own: release, so none
        let mut p = picker_to(release, sub, true, None, t0);
        p.step((505.0, 560.0), t0);
        p.step((505.0, 505.0), t0 + ms(10));
        assert_eq!(p.step((505.0, 505.0), t0 + ms(2000)).act, None);
        // Dragging past opens a release-mode folder all the same
        let mut p = picker_to(RingPick { past: 20.0, ..Default::default() }, release, false, None, t0);
        assert!(matches!(p.step((750.0, 500.0), t0).act, Some(PickAct::OpenSub(0, _))));
    }

    #[test]
    fn release_mode_is_the_hover_it_always_was() {
        let t0 = Instant::now();
        let mut p = picker(RingPick { hover: false, ..Default::default() }, false, None, t0);
        let centres = [(620.0, 500.0), (500.0, 620.0), (380.0, 500.0), (500.0, 380.0)];
        for (i, at) in [(560.0, 500.0), (505.0, 505.0), (440.0, 495.0), (499.0, 330.0), (690.0, 470.0), (600.0, 600.0)].into_iter().enumerate() {
            let s = p.step(at, t0 + ms(400 * i as u64));
            let inside = [(620.0, 500.0), (500.0, 380.0)].iter().any(|c: &(f32, f32)| (at.0 - c.0).abs() < 75.0 && (at.1 - c.1).abs() < 20.0);
            let want = if inside { s.hovered } else { pie_pick((500.0, 500.0), at, 26.0, &centres) };
            assert_eq!((s.hovered, s.dwell, s.act), (want, None, None), "at {at:?}");
        }
        assert_eq!(p.step((560.0, 500.0), t0 + ms(9000)).act, None, "a folder opens only on release");
        // Over a pill's rect it's that pill, whatever the direction
        assert_eq!(p.step((690.0, 485.0), t0).hovered, Some(0));
    }

    #[test]
    fn ring_sound_scales_to_16_bit() {
        // A 24-bit stereo WAV, as the files in assets/sounds/ are, here with a chunk before fmt and one after data
        let wav = |tag: u16, bits: u16, samples: &[u8]| {
            let mut w = b"RIFF\0\0\0\0WAVEJUNK\x02\0\0\0xxfmt \x10\0\0\0".to_vec();
            for v in [tag, 2] {
                w.extend_from_slice(&v.to_le_bytes());
            }
            w.extend_from_slice(&44100u32.to_le_bytes());
            w.extend_from_slice(&(44100 * 2 * bits as u32 / 8).to_le_bytes());
            for v in [2 * bits / 8, bits] {
                w.extend_from_slice(&v.to_le_bytes());
            }
            w.extend_from_slice(b"data");
            w.extend_from_slice(&(samples.len() as u32).to_le_bytes());
            w.extend_from_slice(samples);
            w.extend_from_slice(b"smpl\x01\0\0\0z\0");
            w
        };
        // 0x7FFF00 (full scale), -0x800000 (lowest), 0x000100 (1 in 16 bits), 0
        let w24 = wav(1, 24, &[0x00, 0xFF, 0x7F, 0x00, 0x00, 0x80, 0x00, 0x01, 0x00, 0, 0, 0]);
        let pcm = |w: &[u8]| -> Vec<i16> { w[44..].chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]])).collect() };
        let full = wav_at(&w24, 100).unwrap();
        assert_eq!((&full[..4], &full[8..16], u16::from_le_bytes([full[34], full[35]])), (&b"RIFF"[..], &b"WAVEfmt "[..], 16));
        assert_eq!(u32::from_le_bytes(full[4..8].try_into().unwrap()) as usize, full.len() - 8);
        assert_eq!(u32::from_le_bytes(full[40..44].try_into().unwrap()), 8);
        assert_eq!(pcm(&full), [32767, -32768, 1, 0]);
        // 50 %: a quarter of the amplitude; 0 %: silence; over 100 %: 100 %
        assert_eq!(pcm(&wav_at(&w24, 50).unwrap()), [8192, -8192, 0, 0]);
        assert_eq!(pcm(&wav_at(&w24, 0).unwrap()), [0, 0, 0, 0]);
        assert_eq!(wav_at(&w24, 300), Some(full));
        assert_eq!(pcm(&wav_at(&wav(1, 16, &[0x00, 0x40, 0x00, 0xC0]), 50).unwrap()), [4096, -4096]);
        // Not PCM it reads: float, 8-bit, cut short, not a WAV
        assert_eq!(wav_at(&wav(3, 32, &[0; 8]), 50), None);
        assert_eq!(wav_at(&wav(1, 8, &[0; 2]), 50), None);
        assert_eq!(wav_at(&w24[..w24.len() - 14], 50), None);
        assert_eq!(wav_at(b"RIFX", 50), None);
        // The warm-up's silence: as long as asked, all zeros, a WAV wav_at reads
        let s = silence_wav(2000);
        assert_eq!((s.len(), u32::from_le_bytes(s[28..32].try_into().unwrap())), (44 + 32000, 16000));
        assert!(s[44..].iter().all(|&b| b == 0));
        assert_eq!(wav_at(&s, 100), Some(s));
    }

    #[test]
    fn a_ring_keeps_the_audio_device_running_however_slowly_its_hovers_come() {
        // The device as a loopback capture saw it: it runs while a sound plays and 0.4 s after; a sound that starts it
        // again loses its start, so only one asked for while it runs is heard (the hover sounds play 375 ms)
        let (t0, longest, grace) = (Instant::now(), ms(400), ms(400));
        let mut plan = SoundPlan::default();
        let mut runs_until: Option<Instant> = None;
        let mut heard = vec![];
        let mut apply = |d: Option<SoundDo<u64>>, t: Instant, runs_until: &mut Option<Instant>| match d {
            Some(SoundDo::Play(at)) => {
                heard.push((at, runs_until.is_some_and(|u| t < u)));
                *runs_until = Some(t + ms(375) + grace);
            }
            Some(SoundDo::Silence) => *runs_until = Some(t + ms(3_600_000)),
            Some(SoundDo::Stop) => *runs_until = Some(t + grace),
            None => {}
        };
        // A ring opens; its first hover 3 s on, the next ones over a second apart, then two fast ones; then it closes
        let asks = [
            (0, SoundAsk::Warm),
            (3000, SoundAsk::Play(3000)),
            (4500, SoundAsk::Play(4500)),
            (6000, SoundAsk::Play(6000)),
            (9000, SoundAsk::Play(9000)),
            (9100, SoundAsk::Play(9100)),
            (9200, SoundAsk::Play(9200)),
            (12000, SoundAsk::Cool),
        ];
        for (at, ask) in asks {
            let t = t0 + ms(at);
            while let Some(due) = plan.due().filter(|&d| d <= t) {
                let d = plan.idle(due);
                assert_eq!(d, Some(SoundDo::Silence), "the silence once a sound is over");
                apply(d, due, &mut runs_until);
            }
            let d = plan.ask(ask, t, longest);
            apply(d, t, &mut runs_until);
        }
        assert_eq!(heard, [3000, 4500, 6000, 9000, 9100, 9200].map(|at| (at, true)));
        assert_eq!((plan.due(), runs_until), (None, Some(t0 + ms(12000) + grace)), "gone: the silence stops");
        // A warm-up never cuts off a sound playing: the silence waits for its end, and none once the ring is gone
        let mut plan = SoundPlan::default();
        assert_eq!(plan.ask(SoundAsk::Play(1), t0, longest), Some(SoundDo::Play(1)));
        assert_eq!(plan.ask(SoundAsk::<u64>::Warm, t0 + ms(100), longest), None);
        assert_eq!(plan.due(), Some(t0 + longest));
        assert_eq!(plan.ask(SoundAsk::<u64>::Cool, t0 + ms(200), longest), None, "the sound plays out");
        assert_eq!((plan.due(), plan.idle::<u64>(t0 + ms(500))), (None, None));
    }

    #[test]
    fn a_tap_never_moves_the_cursor() {
        let t0 = Instant::now();
        // Held already (or a folder ring): at once; a press that may still be a tap: once the hold is sure
        assert_eq!(ring_jump((-40.0, 0.0), None, ms(0), false, t0), Jump::Now);
        assert_eq!(ring_jump((-40.0, 0.0), None, ms(180), false, t0), Jump::Later((-40.0, 0.0), t0 + ms(180)));
        // The late text's pills in a ring left open by a tap: never at once, whatever is left of the hold
        assert!(matches!(ring_jump((0.0, -25.0), None, ms(0), true, t0), Jump::Later(..)));
        // ... in a ring still waiting: by both moves, at the first one's time
        assert_eq!(ring_jump((0.0, -25.0), Some(((-40.0, 0.0), t0 + ms(180))), ms(0), false, t0), Jump::Later((-40.0, -25.0), t0 + ms(180)));
    }

    #[test]
    fn the_first_hover_after_a_ring_opens_is_a_change() {
        // App plays the hover sound when the picker's hover differs from the ring's last one, which starts as None: a new
        // picker counts nothing as hovered, so the first pill reached after the ring opens is a change (the sound plays)
        let t0 = Instant::now();
        let mut p = picker(RingPick::default(), false, None, t0);
        assert_eq!(p.step((500.0, 500.0), t0).hovered, None, "opened at the cursor: the dead zone");
        assert_eq!(p.step((505.0, 560.0), t0 + ms(80)).hovered, Some(1));
        // A sub ring's picker too, even for the pill a Back returns to (held_off only keeps it from acting)
        let mut p = picker(RingPick::default(), true, Some(2), t0);
        assert_eq!(p.step((500.0, 500.0), t0).hovered, None);
        assert_eq!(p.step((440.0, 505.0), t0 + ms(80)).hovered, Some(2));
    }

    #[test]
    fn theme_parses_with_limits() {
        // Clear at its defaults; an unknown theme is Clear
        let d = Theme::default();
        assert_eq!((d.name, d.get("tint"), d.get("pillTint"), d.get("blur"), d.get("sat"), d.get("border")), (ThemeName::Clear, 20.0, 55.0, 30.0, 0.0, 0.0));
        assert_eq!(Theme::parse("chrome", |_| Some(50.0)), Theme::parse("clear", |_| Some(50.0)));
        let a = Theme::parse("acrylic", |_| None);
        assert_eq!(
            (a.name, a.get("tint"), a.get("pillTint"), a.get("blur"), a.get("sat"), a.get("border")),
            (ThemeName::Acrylic, 70.0, 35.0, 30.0, 110.0, 0.0)
        );
        // Out of range, not a number, missing: clamped or the default; a value the theme doesn't have is 0
        let v = |k: &str| match k {
            "blur" => Some(99.0),
            "rim" => Some(-3.0),
            "sat" => Some(f64::NAN),
            _ => None,
        };
        let l = Theme::parse("liquid", v);
        assert_eq!((l.name, l.get("blur"), l.get("rim"), l.get("sat"), l.get("shadow"), l.get("light")), (ThemeName::Liquid, 60.0, 0.0, 171.0, 25.0, 0.0));
        // A blur from before it started at the system's (a lighter one faded the sharp desktop in): the system's
        assert_eq!(Theme::parse("liquid", |k| (k == "blur").then_some(4.0)).get("blur"), 30.0);
        assert_eq!(Theme::parse("flat", |_| None).get("pillLight"), 15.0);
    }

    #[test]
    fn theme_glass() {
        // Clear, the default: panels black at 20 % and pills at 55 % over the host backdrop (its blur the system's),
        // no border, saturation, rim, sheen or shadow; its light panel at CLEAR_LIGHT
        let c = Theme::default();
        let (cp, cl) = (c.glass(Surface::Pill, 1.5), c.glass(Surface::Panel, 1.5));
        assert_eq!((cp.tint, cp.frost, cp.border[0], cp.sat, cp.rim, cp.highlight, cp.shadow), ([140, 0, 0, 0], (1.0, 0.0), 0, 1.0, 0.0, 0.0, 0.0));
        assert_eq!((cl.tint, cl.frost, cl.border[0], cl.sat, cl.rim, cl.highlight, cl.shadow), ([51, 0, 0, 0], cp.frost, 0, 1.0, 0.0, 0.0, 0.0));
        assert_eq!(c.glass(Surface::LightPanel, 1.0).tint, [204, 0xF5, 0xF3, 0xEE]);
        let tinted = Theme::parse("clear", |k| [("tint", 60.0), ("pillTint", 10.0), ("blur", 50.0)].iter().find(|r| r.0 == k).map(|r| r.1));
        assert_eq!(
            (tinted.glass(Surface::Panel, 1.0).tint[0], tinted.glass(Surface::Pill, 1.0).tint[0], tinted.glass(Surface::Pill, 1.5).frost),
            (153, 26, (1.0, 60.0))
        );
        assert_eq!(tinted.glass(Surface::LightPanel, 1.0).tint[0], 204);
        // Acrylic: its dark base colour at the pill / panel tint over the host backdrop
        let a = Theme::parse("acrylic", |_| None);
        let pill = a.glass(Surface::Pill, 1.0);
        assert_eq!((pill.tint, pill.border, pill.sat, pill.rim, pill.highlight, pill.shadow), ([89, 0x1E, 0x1D, 0x1C], [0, 255, 255, 255], 1.1, 0.0, 0.0, 0.0));
        assert_eq!(pill.frost, (1.0, 0.0));
        assert_eq!(a.glass(Surface::Panel, 1.0).tint, [179, 0x1E, 0x1D, 0x1C]);
        // The light panel: its own light colour, a dark border
        let lt = Theme::parse("acrylic", |k| (k == "border").then_some(12.0)).glass(Surface::LightPanel, 1.0);
        assert_eq!((lt.tint, lt.border), ([179, 0xF5, 0xF3, 0xEE], [31, 0, 0, 0]));
        // Never under the system's blur (the sharp desktop never shows through); more adds a blur on top (in device px)
        let blur = |b: f64, scale: f32| Theme::parse("acrylic", |k| (k == "blur").then_some(b)).glass(Surface::Pill, scale).frost;
        assert_eq!((blur(0.0, 1.0), blur(15.0, 1.0), blur(30.0, 1.0), blur(50.0, 1.5)), ((1.0, 0.0), (1.0, 0.0), (1.0, 0.0), (1.0, 60.0)));
        // Liquid: the rim, the sheen and the shadow
        let l = Theme::parse("liquid", |_| None).glass(Surface::Panel, 1.0);
        assert_eq!((l.tint[0], l.border[0], l.rim, l.highlight, l.shadow), (89, 13, 0.45, 0.18, 0.25));
        // Flat: opaque hsl(30 3% L), the pill lighter; no desktop
        let f = Theme::parse("flat", |_| None);
        assert_eq!((f.glass(Surface::Panel, 1.0).tint, f.glass(Surface::Pill, 1.0).tint), ([255, 26, 26, 25], [255, 39, 38, 37]));
        assert_eq!((f.glass(Surface::Pill, 1.0).frost, f.glass(Surface::Panel, 1.0).shadow), ((0.0, 0.0), 0.3));
        assert_eq!(f.glass(Surface::LightPanel, 1.0).tint, [255, 250, 249, 247]);
        // Pills that inherit wear the panel's glass (its tint, Flat's light); off (anything but 1): their own
        let inherit = |name: &str, on: f64| Theme::parse(name, move |k| (k == "pillsInherit").then_some(on));
        for name in ["clear", "acrylic", "liquid", "flat"] {
            let (on, off) = (inherit(name, 1.0), inherit(name, 0.0));
            assert!(on.pills_inherit && !off.pills_inherit && !Theme::parse(name, |_| None).pills_inherit, "{name}");
            assert_eq!(on.glass(Surface::Pill, 1.5), on.glass(Surface::Panel, 1.5), "{name}");
            assert_eq!(off.glass(Surface::Pill, 1.5), Theme::parse(name, |_| None).glass(Surface::Pill, 1.5), "{name}");
            assert_eq!(on.glass(Surface::LightPanel, 1.5), off.glass(Surface::LightPanel, 1.5), "{name}");
        }
        assert_eq!(
            (inherit("acrylic", 1.0).glass(Surface::Pill, 1.0).tint, inherit("flat", 1.0).glass(Surface::Pill, 1.0).tint),
            ([179, 0x1E, 0x1D, 0x1C], [255, 26, 26, 25])
        );
        assert_eq!(a.glass(Surface::LightPanel, 1.5).tint, [179, 0xF5, 0xF3, 0xEE]);
    }

    // The theme's pill colour (settings theme.pillColor): the pills' tint colour at their tint, inheriting or not; Flat
    // its hue and saturation at the pills' light; no other surface
    #[test]
    fn theme_pill_color() {
        let rgb = [0x3a, 0x5f, 0x8a];
        let blue = Some(rgb);
        let theme = |name: &str, inherit: bool| Theme { pill_color: blue, ..Theme::parse(name, move |k| (k == "pillsInherit" && inherit).then_some(1.0)) };
        let pct = |v: f32| (v / 100.0 * 255.0).round() as u8;
        assert_eq!(theme("acrylic", false).glass(Surface::Pill, 1.0).tint, [pct(35.0), 0x3a, 0x5f, 0x8a]);
        assert_eq!(theme("acrylic", true).glass(Surface::Pill, 1.0).tint, [pct(70.0), 0x3a, 0x5f, 0x8a]);
        assert_eq!(theme("clear", false).glass(Surface::Pill, 1.0).tint, [pct(55.0), 0x3a, 0x5f, 0x8a]);
        assert_eq!(theme("clear", true).glass(Surface::Pill, 1.0).tint, [pct(20.0), 0x3a, 0x5f, 0x8a]);
        assert_eq!(theme("liquid", false).glass(Surface::Pill, 1.0).tint[1..], [0x3a, 0x5f, 0x8a]);
        // Flat: hsl(212.25 40.82% 15%) (pillLight 15), inheriting at the panel's light (10)
        let (h, s) = hue_sat(rgb);
        assert!((h - 212.25).abs() < 1e-3 && (s - 4000.0 / 98.0).abs() < 1e-3, "{h} {s}");
        let [r, g, b] = hsl(h, s, 10.0);
        assert_eq!(
            (theme("flat", false).glass(Surface::Pill, 1.0).tint, theme("flat", true).glass(Surface::Pill, 1.0).tint),
            ([255, 23, 37, 54], [255, r, g, b])
        );
        assert_eq!((hue_sat([255, 0, 0]), hue_sat([0, 0, 255]), hue_sat([60, 60, 60])), ((0.0, 100.0), (240.0, 100.0), (0.0, 0.0)));
        // The other surfaces as without it; none by default (theme_glass: the stock colours)
        for name in ["clear", "acrylic", "liquid", "flat"] {
            let on = theme(name, true);
            assert_eq!(Theme::parse(name, |_| None).pill_color, None);
            for surface in [Surface::Panel, Surface::LightPanel, Surface::Note] {
                assert_eq!(on.glass(surface, 1.5), Theme { pill_color: None, ..on }.glass(surface, 1.5), "{name}");
            }
        }
    }

    #[test]
    fn settings_mode_follows_appearance() {
        for (appearance, windows_light, mode) in [
            ("system", true, "light"),
            ("system", false, "dark"),
            ("light", false, "light"),
            ("light", true, "light"),
            ("dark", true, "dark"),
            ("dark", false, "dark"),
            ("", true, "light"),
            ("junk", false, "dark"),
        ] {
            assert_eq!(settings_mode(appearance, windows_light), mode, "{appearance} {windows_light}");
        }
    }

    #[test]
    fn as_flat_where_blur_is_off() {
        // Where the desktop can't be blurred a theme wears Flat in the same settings object's Flat values (theme.flat);
        // the theme picked and its own values stay
        let flat = |k: &str| match k {
            "light" => Some(20.0),
            "pillLight" => Some(25.0),
            "border" => Some(12.0),
            "shadow" => Some(40.0),
            "pillsInherit" => Some(1.0),
            _ => None,
        };
        let own = Theme::parse("flat", flat);
        for (n, name) in ["clear", "acrylic", "liquid"].into_iter().enumerate() {
            let saved = Theme::parse(name, |k| (k == "tint").then_some(55.0)).with_flat(flat);
            let worn = saved.as_flat();
            assert_eq!(worn, own, "{name}");
            assert_eq!(["border", "shadow", "light", "pillLight"].map(|k| worn.get(k)), [12.0, 40.0, 20.0, 25.0], "{name}");
            assert!(worn.pills_inherit, "{name}");
            for kind in [Surface::Pill, Surface::Panel, Surface::LightPanel, Surface::Note] {
                let g = worn.glass(kind, 1.5);
                assert_eq!((g, g.frost, g.tint[0]), (own.glass(kind, 1.5), (0.0, 0.0), 255), "{name} {kind:?}: opaque, no desktop");
            }
            assert_eq!((saved.name, saved.get("tint")), ([ThemeName::Clear, ThemeName::Acrylic, ThemeName::Liquid][n], 55.0), "{name}: still picked");
            // Without them: stock Flat
            assert_eq!(Theme::parse(name, |_| None).as_flat(), Theme::parse("flat", |_| None), "{name}");
        }
        assert_eq!(own.as_flat(), own);
    }

    #[test]
    fn note_glass() {
        // The note: the panel's glass with the tint raised to the floor, Liquid's sheen held to NOTE_SHEEN
        let acrylic = |k: &'static str, v: f64| Theme::parse("acrylic", move |key| (key == k).then_some(v));
        let a = Theme::parse("acrylic", |_| None);
        let (panel, note) = (a.glass(Surface::Panel, 1.5), a.glass(Surface::Note, 1.5));
        assert_eq!((note.tint, Glass { tint: panel.tint, ..note }), ([217, 0x1E, 0x1D, 0x1C], panel));
        assert_eq!((acrylic("tint", 0.0).glass(Surface::Note, 1.0).tint[0], acrylic("tint", 95.0).glass(Surface::Note, 1.0).tint[0]), (217, 242));
        let l = Theme::parse("liquid", |_| None);
        let (lp, ln) = (l.glass(Surface::Panel, 1.0), l.glass(Surface::Note, 1.0));
        assert_eq!(
            (ln.tint[0], ln.highlight, ln.rim, ln.border, ln.shadow, ln.frost, ln.sat),
            (231, NOTE_SHEEN, lp.rim, lp.border, lp.shadow, lp.frost, lp.sat)
        );
        assert_eq!(Theme::parse("liquid", |k| (k == "highlight").then_some(0.0)).glass(Surface::Note, 1.0).tint[0], 217);
        // Clear's black at 20 % is raised to 75 %
        assert_eq!(Theme::default().glass(Surface::Note, 1.0).tint, [192, 0, 0, 0]);
        // Flat is opaque: as the panel, whatever its light
        for f in [Theme::parse("flat", |_| None), Theme::parse("flat", |_| Some(30.0))] {
            assert_eq!(f.glass(Surface::Note, 1.0), f.glass(Surface::Panel, 1.0));
        }
        // Over white, sheen included, never lighter than NOTE_LEVEL, for any tint or sheen
        for name in ["clear", "acrylic", "liquid"] {
            for v in [0.0, 20.0, 35.0, 60.0, 100.0] {
                let g = Theme::parse(name, |_| Some(v)).glass(Surface::Note, 1.0);
                let (a, t) = (g.tint[0] as f32 / 255.0, g.tint[1] as f32 / 255.0);
                let white = (1.0 - g.highlight) * (1.0 - a * (1.0 - t)) + g.highlight;
                assert!(white <= NOTE_LEVEL && g.highlight <= NOTE_SHEEN, "{name} {v}: {white}");
            }
        }
    }

    // The look a pill wears: its own, else its ring's, else Global; an id with no look is unset (settings/rings.js lookOf
    // reads the same file)
    #[test]
    fn look_resolves() {
        let file: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/look-resolve.json")).unwrap();
        let looks: Vec<&str> = file["looks"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        let cases = file["cases"].as_array().unwrap();
        assert!(cases.len() >= 10);
        for c in cases {
            let got = look_id(c["pill"].as_str(), c["ring"].as_str(), |id| looks.contains(&id));
            assert_eq!(got, c["want"].as_str(), "{c}");
        }
    }

    // A recorded drawing as the Settings page saves it: 64 points, the larger side 0–1000, centred in that square
    fn recorded(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
        let s = gesture_shape(points).unwrap();
        gesture_shape(&s.iter().map(|&(x, y)| ((x * 1000.0 + 500.0).round(), (y * 1000.0 + 500.0).round())).collect::<Vec<_>>()).unwrap()
    }

    // An arc around (cx, cy) with radii rx, ry from angle a by `turn` radians, in `n` uneven steps, with noise up to
    // `noise` px (a fixed sequence)
    fn arc(c: (f32, f32), r: (f32, f32), a: f32, turn: f32, n: usize, noise: f32) -> Vec<(f32, f32)> {
        let mut seed = 12345u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as f32 / 32768.0 - 1.0
        };
        (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                let t = t + 0.08 * (t * 6.0).sin() * t * (1.0 - t); // faster and slower along the way
                let th = a + turn * t;
                (c.0 + r.0 * th.cos() + noise * rnd(), c.1 + r.1 * th.sin() + noise * rnd())
            })
            .collect()
    }

    fn matches(drawing: &[(f32, f32)], moves: &[(f32, f32)]) -> bool {
        let d = recorded(drawing);
        gesture_size(moves) >= GESTURE_MIN_PX && gesture_match(&d, &gesture_shape(moves).unwrap(), 0.2, gesture_closed(&d))
    }

    #[test]
    fn gesture_resample_and_shape() {
        let p = gesture_resample(&[(0.0, 0.0), (10.0, 0.0), (10.0, 0.0), (10.0, 20.0)], 4).unwrap();
        assert_eq!(p, vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (10.0, 20.0)]);
        assert!(gesture_resample(&[(5.0, 5.0)], 4).is_none() && gesture_resample(&[(5.0, 5.0), (5.0, 5.0)], 4).is_none());
        // Centred on its box, the larger side 1, the other in proportion
        let s = gesture_shape(&[(100.0, 100.0), (300.0, 100.0), (300.0, 150.0)]).unwrap();
        assert_eq!((s.len(), s[0], s[63]), (GESTURE_POINTS, (-0.5, -0.125), (0.5, 0.125)));
        assert!((gesture_size(&s) - 1.0).abs() < 1e-6);
        // Closed: ends nearer than a quarter of its size
        let circle = gesture_shape(&arc((0.0, 0.0), (100.0, 100.0), 0.0, 6.0, 60, 0.0)).unwrap();
        assert!(gesture_closed(&circle));
        assert!(!gesture_closed(&gesture_shape(&arc((0.0, 0.0), (100.0, 100.0), 0.0, 4.5, 60, 0.0)).unwrap()));
    }

    #[test]
    fn gestures_match_their_drawing() {
        let circle = arc((500.0, 500.0), (400.0, 400.0), 0.0, std::f32::consts::TAU, 200, 0.0);
        // A hand circle: an ellipse 1.3:1, started elsewhere, uneven, noisy, somewhere else on the screen
        let hand = arc((900.0, 300.0), (130.0, 100.0), 2.0, std::f32::consts::TAU, 150, 6.0);
        assert!(matches(&circle, &hand));
        let back: Vec<_> = hand.iter().rev().copied().collect();
        assert!(!matches(&circle, &back), "the other way round");
        let line: Vec<_> = (0..40).map(|i| (100.0 + i as f32 * 5.0, 200.0)).collect();
        assert!(!matches(&circle, &line));
        let zigzag = [(0.0, 0.0), (60.0, 120.0), (120.0, 0.0), (180.0, 120.0), (240.0, 0.0)];
        assert!(!matches(&circle, &zigzag));
        let half = arc((500.0, 500.0), (130.0, 130.0), 0.0, std::f32::consts::PI, 80, 2.0);
        assert!(!matches(&circle, &half));
        // An L: smaller, elsewhere, a little shaky; not the other way, nor a circle as an L
        let l = [(0.0, 0.0), (0.0, 1000.0), (600.0, 1000.0)];
        let small: Vec<_> = [(300.0, 200.0), (302.0, 260.0), (299.0, 330.0), (303.0, 400.0), (360.0, 398.0), (420.0, 402.0)].to_vec();
        assert!(matches(&l, &small));
        assert!(!matches(&l, &small.iter().rev().copied().collect::<Vec<_>>()));
        assert!(!matches(&l, &hand));
        assert!(matches(&zigzag, &zigzag.map(|(x, y)| (x * 0.8 + 50.0, y * 0.8 + 400.0))));
        // A tiny circle has the shape, but the size rule turns it down
        let tiny = arc((50.0, 50.0), (20.0, 20.0), 0.0, std::f32::consts::TAU, 40, 0.0);
        assert!(gesture_match(&recorded(&circle), &gesture_shape(&tiny).unwrap(), 0.2, true));
        assert!(gesture_size(&tiny) < GESTURE_MIN_PX && !matches(&circle, &tiny));
    }

    // The Text step's changes (docs/steps.md)
    #[test]
    fn text_changes() {
        assert_eq!(title_case("hello WORLD (and) o'neil 3rd-ROW\télan"), "Hello World (And) O'neil 3rd-row\tÉlan");
        assert_eq!(
            sentence_case("HELLO there. how ARE you?  fine!\"\nok \"quoted.\" next e.g. this"),
            "Hello there. How are you?  Fine!\"\nOk \"quoted.\" Next e.g. This"
        );
        assert_eq!(sentence_case("1. первый ПУНКТ"), "1. Первый пункт", "a digit first, any script");
        assert_eq!(sort_lines("b\nA\na\nc\n"), "A\na\nb\nc\n");
        assert_eq!(sort_lines("b\r\nä\r\na"), "a\r\nb\r\nä", "CRLF kept");
        assert_eq!(dedupe_lines("x\ny\nx\nY\ny\n"), "x\ny\nY\n");
        assert_eq!((pick_line("\n a \n\n b\n", 0), pick_line("\n a \n\n b\n", 3), pick_line(" \n", 1)), (Some(" a "), Some(" b"), None));
        assert_eq!(url_decode("a%20b%C3%A9+c%2"), "a bé+c%2");
        assert_eq!(url_decode("%FF%41"), "\u{FFFD}A");
        let json = "{ \"b\" : [1, 2.50 ,{}], \"a\":{\"s\": \"x, {y}: \\\"z\\\" \"}, \"e\": [ ] }";
        assert_eq!(json_layout(json, false), "{\"b\":[1,2.50,{}],\"a\":{\"s\":\"x, {y}: \\\"z\\\" \"},\"e\":[]}");
        assert_eq!(
            json_layout(json, true),
            "{\n  \"b\": [\n    1,\n    2.50,\n    {}\n  ],\n  \"a\": {\n    \"s\": \"x, {y}: \\\"z\\\" \"\n  },\n  \"e\": []\n}"
        );
        assert_eq!(json_layout(" 12 ", true), "12");
    }

    #[test]
    fn calculations() {
        let c = |s: &str| calc(s).map(calc_text);
        assert_eq!(c("1 + 2 * 3"), Ok("7".into()));
        assert_eq!(c("(1 + 2) * 3 ="), Ok("9".into()));
        assert_eq!(c("2 ^ 3 ^ 2"), Ok("512".into()), "right-associative");
        assert_eq!(c("-2^2"), Ok("-4".into()));
        assert_eq!(c("2^-1 + .5"), Ok("1".into()));
        assert_eq!(c("10 % 4 - −3"), Ok("5".into()));
        assert_eq!(c("7 ÷ 2 × 3"), Ok("10.5".into()));
        assert_eq!(c("0.1 + 0.2"), Ok("0.3".into()));
        assert_eq!(c("1/3"), Ok("0.3333333333".into()));
        assert_eq!(c("1e3"), Err("not a calculation"));
        for bad in ["", "1 +", "2(3)", "(1", "1)", "a", "1,5 + 1", "1..2"] {
            assert_eq!(c(bad), Err("not a calculation"), "{bad}");
        }
        assert_eq!(c("1 / (2 - 2)"), Err("can't divide by zero"));
        assert_eq!(c("5 % 0"), Err("can't divide by zero"));
        assert_eq!(c("10 ^ 400"), Err("too big a number"));
        assert_eq!(c("10 ^ 400 - 10 ^ 400"), Err("too big a number"), "infinity minus infinity is NaN");
        assert_eq!(c("(-8) ^ 0.5"), Err("not a real number"));
        assert_eq!(c("-8 ^ 0.5"), Ok("-2.8284271247".into()), "-(8 ^ 0.5)");
        assert_eq!(c("(-2) ^ 3"), Ok("-8".into()));
        assert_eq!(c(&"(".repeat(5000)), Err("not a calculation"), "deep nesting is refused, not a stack overflow");
        assert_eq!(c(&format!("{}1", "-".repeat(5000))), Err("not a calculation"));
        assert_eq!(calc_text(-0.0), "0");
    }

    #[test]
    fn if_numbers_and_times() {
        assert_eq!(loose_number(" 0.85 "), Some(0.85));
        assert_eq!(loose_number("1 234,5 %"), Some(1234.5));
        assert_eq!(loose_number("−3"), Some(-3.0));
        assert_eq!(loose_number("1,234.5"), None, "two separators: not a number");
        assert_eq!((loose_number("12a"), loose_number(""), loose_number("NaN"), loose_number("inf")), (None, None, None, None));
        assert_eq!((day_minute("08:05"), day_minute("8:05"), day_minute("23:59")), (Some(485), Some(485), Some(1439)));
        for bad in ["24:00", "8:5", "08-05", "", "x:00", "123:00", "08:60"] {
            assert_eq!(day_minute(bad), None, "{bad}");
        }
        assert!(in_day_window(480, 480, 1050) && !in_day_window(1050, 480, 1050), "from in, to out");
        assert!(in_day_window(1380, 1320, 360) && in_day_window(60, 1320, 360) && !in_day_window(720, 1320, 360), "over midnight");
        assert!(!in_day_window(600, 600, 600));
    }

    #[test]
    fn text_files_decode() {
        let ansi = |b: &[u8]| b.iter().map(|&c| c as char).collect::<String>();
        assert_eq!(decode_text(b"\xEF\xBB\xBFcaf\xC3\xA9s", ansi).as_deref(), Some("cafés"));
        assert_eq!(decode_text(b"\xFF\xFEh\0\xE9\0", ansi).as_deref(), Some("hé"));
        assert_eq!(decode_text(b"\xFE\xFF\0h\0\xE9", ansi).as_deref(), Some("hé"));
        assert_eq!(decode_text("plain é".as_bytes(), ansi).as_deref(), Some("plain é"));
        assert_eq!(decode_text(b"caf\xE9", ansi).as_deref(), Some("café"), "not UTF-8: the code page");
        assert_eq!(decode_text(b"MZ\x90\0\x03", ansi), None, "binary");
    }

    #[test]
    fn free_names() {
        let have = ["Note.txt", "Note (2).txt", "x", "a (converted).png", ".env"];
        let taken = |n: &str| have.contains(&n);
        assert_eq!(free_name("Other.txt", taken), "Other.txt");
        assert_eq!(free_name("Note.txt", taken), "Note (3).txt");
        assert_eq!(free_name("x", taken), "x (2)", "no extension");
        assert_eq!(free_name("a (converted).png", taken), "a (converted) (2).png");
        assert_eq!(free_name(".env", taken), ".env (2)", "a leading dot is no extension");
    }

    #[test]
    fn convert_sizes() {
        assert_eq!(resized(4000, 3000, Resize::Keep), (4000, 3000));
        assert_eq!(resized(4000, 3000, Resize::Long(1920)), (1920, 1440));
        assert_eq!(resized(3000, 4000, Resize::Long(1920)), (1440, 1920), "portrait: its height");
        assert_eq!(resized(800, 600, Resize::Long(1920)), (800, 600), "never larger");
        assert_eq!(resized(1920, 1080, Resize::Long(1920)), (1920, 1080));
        assert_eq!(resized(10000, 3, Resize::Long(16)), (16, 1), "at least 1");
        assert_eq!(resized(101, 33, Resize::Pct(50)), (51, 17), "rounded, half up");
        assert_eq!(resized(100, 50, Resize::Pct(400)), (400, 200), "a percent may enlarge");
        assert_eq!(resized(3, 1, Resize::Pct(1)), (1, 1));
        assert_eq!(resized(3, 1, Resize::Cover(440, 320)), (440, 320), "the size asked for, whatever it was");
    }

    #[test]
    fn cover_crops() {
        assert_eq!(cover_crop(400, 100, 100, 100), [150, 0, 100, 100], "wider than the target: its sides go");
        assert_eq!(cover_crop(100, 400, 100, 100), [0, 150, 100, 100], "taller: its top and bottom go");
        assert_eq!(cover_crop(880, 640, 440, 320), [0, 0, 880, 640], "the same shape: nothing goes");
        assert_eq!(cover_crop(440, 320, 440, 320), [0, 0, 440, 320]);
        assert_eq!(cover_crop(100, 100, 1000, 2000), [25, 0, 50, 100], "enlarging crops the same way");
        // 1467 x 1072 for a 440 x 320 drag keeps 1066.9 rows, rounded; the 5 cut go 2 above, 3 below
        assert_eq!(cover_crop(1467, 1072, 440, 320), [0, 2, 1467, 1067]);
        // An odd cut: 7 x 6 to 3:2 keeps 4.67 rows of 7 wide, rounded to 5, and the one row cut goes at the bottom
        assert_eq!(cover_crop(7, 6, 3, 2), [0, 0, 7, 5]);
        assert_eq!(cover_crop(101, 50, 2, 1), [0, 0, 100, 50], "the one column cut goes at the right");
        assert_eq!(cover_crop(3, 1000, 1000, 1), [0, 499, 3, 1], "never a part of nothing");
        assert_eq!(cover_crop(1000, 3, 1, 1000), [499, 0, 1, 3]);
    }

    fn text_note(id: &str, updated: u64, text: &str) -> Note {
        Note { id: id.into(), created: 1, updated, blocks: vec![NoteBlock::Text(text.into())], files: Vec::new() }
    }

    #[test]
    fn note_titles_and_emptiness() {
        let mut n = text_note("0123456789abcdef", 1, " \n\t  first line  \nsecond");
        assert_eq!(n.title(), "first line");
        assert!(!n.is_empty());
        n.blocks = vec![NoteBlock::Text("  \n ".into()), NoteBlock::Quote { text: "\n Кто там? \n".into(), src: "ru.wikipedia.org".into() }];
        assert_eq!(n.title(), "Кто там?", "a quote's line counts");
        assert!(!n.is_empty());
        n.blocks = vec![NoteBlock::Quote { text: String::new(), src: String::new() }];
        assert!(!n.is_empty(), "a quote, even an empty one, is content");
        n.blocks = vec![NoteBlock::Text(" \r\n ".into()), NoteBlock::Text(String::new())];
        assert!(n.is_empty() && n.title().is_empty());
        n.blocks.clear();
        assert!(n.is_empty());
        assert_eq!(text_note("0123456789abcdef", 1, &"字".repeat(300)).title().chars().count(), 200);
        assert!(note_id_ok("0123456789abcdef") && !note_id_ok("0123456789ABCDEF") && !note_id_ok("0123456789abcde") && !note_id_ok("0123456789abcdeg"));
    }

    #[test]
    fn notes_order_save_and_leave() {
        let (a, b, c) = ("aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc");
        let mut s = Notes { current: a.into(), notes: vec![text_note(b, 20, "B"), text_note(a, 10, "A")], ..Default::default() };
        assert_eq!(s.list(), [(b.to_string(), "B".to_string()), (a.to_string(), "A".to_string())]);
        // A save makes it the newest; the same blocks again change nothing
        assert_eq!(s.save(a, vec![NoteBlock::Text("A2".into())], 30), Some(true));
        assert_eq!(s.list()[0], (a.to_string(), "A2".to_string()));
        assert_eq!(s.save(a, vec![NoteBlock::Text("A2".into())], 40), None);
        assert_eq!(s.notes[0].updated, 30);
        assert_eq!(s.save("not an id", vec![NoteBlock::Text("x".into())], 50), None);
        // Editing a line that isn't the title moves nothing in the list
        assert_eq!(s.save(a, vec![NoteBlock::Text("A2\nmore".into())], 60), Some(false));
        assert_eq!(s.notes[0].updated, 60);

        // New: an empty note becomes current; leaving it empty removes it
        s.new_note(c.into(), 70);
        assert_eq!((s.current.as_str(), s.notes[0].id.as_str(), s.notes.len()), (c, c, 3));
        assert!(s.select(b));
        assert_eq!((s.current.as_str(), s.notes.len()), (b, 2), "the empty note went on select");
        assert!(!s.select("dddddddddddddddd"));
        assert_eq!(s.current, b);
        s.new_note(c.into(), 80);
        s.new_note("eeeeeeeeeeeeeeee".into(), 90);
        assert!(!s.notes.iter().any(|n| n.id == c), "and on new");
        assert!(s.leave() && s.current.is_empty(), "and on close");
        assert_eq!(s.notes.len(), 2);
        // A note with content stays current when it's left
        assert!(s.select(a) && !s.leave());
        assert_eq!(s.current, a);

        // Opening with no current note (or a removed one) makes a new one
        let mut s = Notes { current: "ffffffffffffffff".into(), notes: vec![text_note(a, 10, "A")], ..Default::default() };
        s.open(c.into(), 100);
        assert_eq!((s.current.as_str(), s.notes.len()), (c, 2));
        s.open("eeeeeeeeeeeeeeee".into(), 110);
        assert_eq!(s.current, c, "the current note is kept");
        // The page's last save after a close removed the note (it was empty then) brings it back
        assert!(s.leave());
        assert_eq!(s.save(c, vec![NoteBlock::Text(" ".into())], 120), None, "still empty: not kept");
        assert_eq!(s.save(c, vec![NoteBlock::Text("late".into())], 130), Some(true));
        assert_eq!((s.current.as_str(), s.notes[0].id.as_str()), (c, c));
        // Esc right after emptying a note: close kept it (it still had text), the page's flush empties it, and it goes
        assert!(!s.leave());
        assert_eq!(s.save_closed(c, vec![NoteBlock::Text("\n".into())], 140), Some(true));
        assert!(s.current.is_empty() && !s.notes.iter().any(|n| n.id == c), "removed; current names no removed note");
        // A late save with text keeps the note current
        let mut s = Notes { current: a.into(), notes: vec![text_note(a, 10, "A")], ..Default::default() };
        assert_eq!(s.save_closed(a, vec![NoteBlock::Text("A, later".into())], 150), Some(true));
        assert_eq!((s.current.as_str(), s.notes[0].title()), (a, "A, later".to_string()));

        // A second quote while the page loads goes into the note here, after the first
        let mut s = Notes { current: a.into(), notes: vec![text_note(b, 20, "B"), text_note(a, 10, "A")], ..Default::default() };
        s.add_quote("first", "x.org", 30);
        assert_eq!(s.notes[0].blocks, [NoteBlock::Text("A".into()), NoteBlock::Quote { text: "first".into(), src: "x.org".into() }]);
        assert_eq!(s.notes[0].updated, 30);

        // A note step's addition at a note's end: the empty lines it ended with go, it becomes the newest
        let mut s = Notes { current: b.into(), notes: vec![text_note(b, 20, "B"), text_note(a, 10, "A\n  \n")], ..Default::default() };
        let row = NoteFile { id: "00000000000000f1".into(), name: "写真.jpg".into(), src: FileSrc::Copy { blob: String::new(), bytes: 1, w: 1, h: 1 } };
        assert!(s.add(a, vec![NoteBlock::Text("Итог".into()), NoteBlock::File(row.id.clone())], vec![row.clone()], 30));
        assert_eq!((s.notes[0].id.as_str(), s.current.as_str()), (a, b), "the newest; current as it was");
        assert_eq!(s.notes[0].blocks, [NoteBlock::Text("A".into()), NoteBlock::Text("Итог".into()), NoteBlock::File(row.id.clone())]);
        assert_eq!((s.notes[0].files.clone(), s.notes[0].updated), (vec![row], 30));
        let mut empty = text_note(c, 1, " \n");
        empty.add(vec![NoteBlock::Quote { text: "q".into(), src: String::new() }], Vec::new());
        assert_eq!(empty.blocks, [NoteBlock::Quote { text: "q".into(), src: String::new() }], "an empty line alone goes");
        assert!(!s.add("dddddddddddddddd", vec![NoteBlock::Text("x".into())], Vec::new(), 40), "no such note");

        // Read from the file after a note was made here: both stay, newest first
        let mut s = Notes { current: c.into(), notes: vec![text_note(c, 50, "here")], ..Default::default() };
        s.merge(Notes { current: a.into(), notes: vec![text_note(a, 10, "A"), text_note(b, 90, "B"), text_note(c, 5, "old")], ..Default::default() });
        assert_eq!(s.list().iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), [b, c, a]);
        assert_eq!((s.current.as_str(), s.notes[1].title()), (c, "here".to_string()));
        let mut s = Notes::default();
        s.merge(Notes { current: a.into(), notes: vec![text_note(a, 10, "A")], ..Default::default() });
        assert_eq!(s.current, a);
    }

    #[test]
    fn note_click_outside() {
        assert_eq!(note_foreground(true, false, Fg::Panel { click: false }, false, false), NoteFg::Hold);
        assert_eq!(note_foreground(true, false, Fg::Other, false, false), NoteFg::Keep, "before it held the foreground");
        assert_eq!(note_foreground(true, true, Fg::Other, false, false), NoteFg::Close);
        assert_eq!(note_foreground(true, true, Fg::Own, false, false), NoteFg::Keep, "the prompt bar, Settings: still held");
        assert_eq!(note_foreground(true, false, Fg::Own, false, false), NoteFg::Keep);
        assert_eq!(note_foreground(false, true, Fg::Other, false, false), NoteFg::Keep, "closed");
        // A press in Explorer or a browser may be a file dragged in: it waits for the release
        assert_eq!(note_foreground(true, true, Fg::Other, true, false), NoteFg::Wait);
        assert_eq!(note_foreground(true, false, Fg::Other, true, false), NoteFg::Keep);
        assert_eq!(note_foreground(true, true, Fg::Panel { click: true }, true, false), NoteFg::Hold);
        assert_eq!(note_foreground(false, true, Fg::Other, true, false), NoteFg::Keep);
        // Let go: dropped on the note, or let go over it, it stays; let go elsewhere, a click outside
        assert_eq!(note_released(true, Fg::Other, true, false, false), NoteFg::Keep, "a drop came");
        assert_eq!(note_released(true, Fg::Other, false, true, false), NoteFg::Keep, "let go over the note");
        assert_eq!(note_released(true, Fg::Other, false, false, false), NoteFg::Close);
        assert_eq!(note_released(true, Fg::Own, false, false, false), NoteFg::Keep);
        assert_eq!(note_released(true, Fg::Panel { click: false }, false, false, false), NoteFg::Hold);
        assert_eq!(note_released(false, Fg::Other, false, false, false), NoteFg::Keep, "closed meanwhile");
        // The notes panel pinned: a click or press outside never closes it, its own window still holds
        assert_eq!(note_foreground(true, true, Fg::Other, false, true), NoteFg::Keep);
        assert_eq!(note_foreground(true, true, Fg::Other, true, true), NoteFg::Keep, "no wait for a release");
        assert_eq!(note_foreground(true, false, Fg::Panel { click: false }, false, true), NoteFg::Hold);
        assert_eq!(note_released(true, Fg::Other, false, false, true), NoteFg::Keep);
        assert!(notes_served("notes.html") && notes_served("Notes.JS") && notes_served("settings.css") && notes_served("geist-latin-wght.woff2"));
        assert!(notes_served("menu.css") && notes_served("menu.js"));
        for name in ["index.html", "agent.js", "state.js", "mock.js", "icons.js", "controls.js", "notes.json", ""] {
            assert!(!notes_served(name), "{name}");
        }
    }

    // The clipboard panel's page: its own files, the shared styles and fonts; nothing of Settings' or the note's
    #[test]
    fn clip_page_files() {
        for name in ["clip.html", "Clip.JS", "clip.css", "settings.css", "menu.css", "geist-latin-wght.woff2"] {
            assert!(clip_served(name), "{name}");
        }
        for name in ["index.html", "notes.html", "notes.js", "menu.js", "state.js", "mock.js", "icons.js", "bg.jpg", "clip.htm", ""] {
            assert!(!clip_served(name), "{name}");
        }
    }

    fn note_file(id: &str, name: &str) -> NoteFile {
        NoteFile {
            id: id.into(),
            name: name.into(),
            src: FileSrc::Ref { path: format!(r"C:\Users\me\{name}"), vol: String::new(), rel: String::new(), fid: String::new(), dir: false },
        }
    }

    #[test]
    fn notes_with_files() {
        let (a, b, f1, f2) = ("aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "00000000000000f1", "00000000000000f2");
        let mut n = text_note(a, 1, " \n ");
        n.blocks.push(NoteBlock::File(f1.into()));
        n.files = vec![note_file(f1, "Отчёт 2024.pdf")];
        assert!(!n.is_empty(), "a file is content");
        assert_eq!(n.title(), "Отчёт 2024.pdf", "no line: the first file's name");
        n.blocks.insert(0, NoteBlock::Text("Taxes".into()));
        assert_eq!(n.title(), "Taxes");
        assert!(text_note(a, 1, " ").files.is_empty() && text_note(a, 1, " ").is_empty());

        // A save names a file just attached (pending) or one of the note's own; a block naming an unknown id goes
        let ids = |s: &Notes, i: usize| s.notes[i].files.iter().map(|f| f.id.clone()).collect::<Vec<_>>();
        let mut s = Notes { current: a.into(), notes: vec![n, text_note(b, 0, "B")], ..Default::default() };
        s.attach(vec![note_file(f2, "写真.jpg")]);
        let unknown = NoteBlock::File("00000000000000ff".into());
        let saved = vec![NoteBlock::File(f2.into()), NoteBlock::Text("x".into()), unknown.clone(), NoteBlock::File(f1.into())];
        assert_eq!(s.save(a, saved, 5), Some(true));
        assert_eq!(s.notes[0].blocks, [NoteBlock::File(f2.into()), NoteBlock::Text("x".into()), NoteBlock::File(f1.into())]);
        assert_eq!((ids(&s, 0), s.pending.len()), (vec![f2.to_string(), f1.to_string()], 0));
        // Its row removed: the note no longer has the file, which waits in pending, so Undo's save brings it back
        assert_eq!(s.save(a, vec![NoteBlock::Text("x".into()), NoteBlock::File(f1.into())], 6), Some(false));
        assert_eq!((ids(&s, 0), s.pending.iter().map(|f| f.id.as_str()).collect::<Vec<_>>()), (vec![f1.to_string()], vec![f2]));
        assert!(s.file(f2).is_some() && s.file(f1).is_some() && s.file("00000000000000ff").is_none());
        assert_eq!(s.save(a, vec![NoteBlock::Text("x".into()), NoteBlock::File(f1.into()), NoteBlock::File(f2.into())], 7), Some(false));
        assert_eq!(ids(&s, 0), [f1, f2]);
        // A row copied (or cut) into another note: that note's save adopts the file as its own record, the first keeps its
        assert_eq!(s.save(b, vec![NoteBlock::Text("B".into()), NoteBlock::File(f1.into())], 8), Some(true));
        assert_eq!((s.notes[0].id.as_str(), ids(&s, 0), ids(&s, 1)), (b, vec![f1.to_string()], vec![f1.to_string(), f2.to_string()]));
        let moved = FileSrc::Ref { path: r"D:\Отчёт.pdf".into(), vol: String::new(), rel: String::new(), fid: String::new(), dir: false };
        assert!(s.set_file(f1, "Отчёт.pdf", &moved) && s.notes.iter().all(|n| n.files[0].src == moved), "every record follows a move");
        // Only ids Rust made: a note made by a save naming nothing it knows stays away
        assert_eq!(s.save("cccccccccccccccc", vec![unknown], 9), None);
        // A copy's blob is named while pending, and by each note holding it (one blob, shared)
        let blob = format!("{}.png", "e".repeat(64));
        let c1 = "00000000000000c1";
        s.attach(vec![NoteFile { id: c1.into(), name: "Pasted image.png".into(), src: FileSrc::Copy { blob: blob.clone(), bytes: 10, w: 2, h: 1 } }]);
        assert_eq!(s.blobs(), std::slice::from_ref(&blob));
        s.save(b, vec![NoteBlock::Text("B".into()), NoteBlock::File(c1.into())], 10);
        s.save(a, vec![NoteBlock::Text("x".into()), NoteBlock::File(c1.into())], 11);
        assert_eq!(s.blobs().iter().filter(|b| **b == blob).count(), 2);
        assert!(sweep_pick(true, &[(blob.clone(), Duration::from_secs(9000))], &s.blobs()).is_empty());
        // Select all, Delete, Undo with more than 64 files: every row comes back
        let many: Vec<NoteFile> = (0..100).map(|i| note_file(&format!("{:016x}", 0x1000 + i), "x")).collect();
        let rows = |fs: &[NoteFile]| fs.iter().map(|f| NoteBlock::File(f.id.clone())).collect::<Vec<_>>();
        s.attach(many.clone());
        s.save(a, rows(&many), 12);
        s.save(a, vec![NoteBlock::Text("gone".into())], 13);
        assert!(s.notes[0].files.is_empty() && s.pending.len() >= 100);
        s.save(a, rows(&many), 14);
        assert_eq!(s.notes[0].files, many);
    }

    #[test]
    fn note_files_paste_and_places() {
        // A file list is always shortcuts, even with an image's pixels next to it; pixels alone are a copy
        assert_eq!(clip_files(true, true), ClipFiles::Shortcuts);
        assert_eq!(clip_files(true, false), ClipFiles::Shortcuts);
        assert_eq!(clip_files(false, true), ClipFiles::Copy);
        assert_eq!(clip_files(false, false), ClipFiles::Nothing);
        assert!(copy_fits(COPY_MAX) && !copy_fits(COPY_MAX + 1) && copy_fits(0));
        let temp = vec![r"C:\Users\Ю\AppData\Local\Temp\".to_string(), r"C:\Users\Ю\AppData\Local\Rondell\WebView2".to_string()];
        assert!(inside(r"C:\Users\Ю\AppData\Local\Temp\chrome_drag1\cat.jpg", &temp));
        assert!(inside(r"c:/users/ю/appdata/local/temp/x.png", &temp), "case and slashes");
        assert!(inside(r"C:\Users\Ю\AppData\Local\Rondell\WebView2\EBWebView\x.png", &temp));
        assert!(!inside(r"C:\Users\Ю\AppData\Local\Temporary\x.png", &temp) && !inside(r"C:\Users\Ю\AppData\Local\Temp", &temp));
        assert!(!inside(r"D:\Photos\x.png", &temp) && !inside(r"D:\x.png", &[String::new()]));
        assert!(recycled(r"C:\$Recycle.Bin\S-1-5-21-1\$R1AB2.txt") && recycled(r"D:\$RECYCLE.BIN\x") && !recycled(r"C:\Users\me\Recycle.Bin.txt"));
        assert_eq!(plain_path(r"\\?\C:\Users\me\a.txt"), r"C:\Users\me\a.txt");
        assert_eq!(plain_path(r"\\?\UNC\nas\share\a.txt"), r"\\nas\share\a.txt");
        assert_eq!(plain_path(r"C:\a"), r"C:\a");
    }

    #[test]
    fn note_file_lines() {
        assert_eq!(last_two("Documents › Taxes › 2024"), "Taxes › 2024");
        assert_eq!(last_two("Документы › Налоги"), "Документы › Налоги");
        assert_eq!(last_two("写真"), "写真");
        assert_eq!(last_two(""), "");
        assert_eq!(file_meta(&["Documents › Taxes", "2.4 MB"]), "Documents › Taxes · 2.4 MB");
        assert_eq!(file_meta(&["", "1280 × 720"]), "1280 × 720");
        assert_eq!(file_meta(&["ビデオ › 旅行", ""]), "ビデオ › 旅行");
        assert_eq!((duration_text(42), duration_text(725), duration_text(3723)), ("0:42".into(), "12:05".into(), "1:02:03".into()));
        assert_eq!((items_text(1), items_text(214), items_text(0)), ("1 item".into(), "214 items".into(), "0 items".into()));
        assert_eq!((items_text(ITEMS_MAX), items_text(ITEMS_MAX + 1)), ("999 items".into(), "999+ items".into()));
        assert_eq!((dims_text(1280, 720), dims_text(0, 5)), ("1280 × 720".into(), String::new()));
    }

    #[test]
    fn note_blobs_swept() {
        let hour = Duration::from_secs(3600);
        let (old, young, named) = (format!("{}.png", "a".repeat(64)), format!("{}.jpg", "b".repeat(64)), format!("{}.png", "c".repeat(64)));
        let blobs = vec![
            (old.clone(), hour * 2),
            (young.clone(), hour / 2),
            (named.clone(), hour * 5),
            ("notes.json".to_string(), hour * 9),
            (format!("{}.exe", "d".repeat(64)), hour * 9),
        ];
        assert_eq!(sweep_pick(true, &blobs, std::slice::from_ref(&named)), std::slice::from_ref(&old), "unnamed and old only; nothing that isn't a blob");
        assert!(sweep_pick(false, &blobs, &[]).is_empty(), "never after a read that failed or was refused");
        assert!(blob_ok(&old) && !blob_ok(&format!("{}.png", "A".repeat(64))) && !blob_ok("../x.png") && !blob_ok(&"a".repeat(64)));
    }

    // The cases the page's normSites and siteIn judge too (tests/fixtures/site-cases.json)
    #[test]
    fn shared_site_cases() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/site-cases.json")).unwrap();
        for c in v["host"].as_array().unwrap() {
            let value = c["value"].as_str().unwrap();
            assert_eq!(site_host(value), c["host"].as_str().unwrap(), "host {value:?}");
        }
        for c in v["in"].as_array().unwrap() {
            let value = c["value"].as_str().unwrap();
            let list: Vec<&str> = c["list"].as_array().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
            assert_eq!(site_in(list.iter().copied(), &site_host(value)), c["in"] == true, "in {value:?} {list:?}");
        }
        let label = "a".repeat(60);
        let long = |n: usize| format!("{}.com", vec![label.as_str(); n].join("."));
        assert_eq!((site_host(&long(4)), site_host(&long(5))), (long(4), String::new()), "253 characters at most");
    }
}

// --- Find on screen by text (core/files/ocr.rs picture_words, docs/jev-and-find-on-screen.md) ---

// A word Windows' OCR read in a picture: its text, its line (the recognizer's count) and its box in the picture's px
#[derive(Clone, Debug, PartialEq)]
pub struct OcrWord {
    pub text: String,
    pub line: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

// Where `query` is among a picture's words: the box (x, y, w, h) of the words the first match overlaps, lines top to
// bottom by their first word, each in its own order. Any case, the query's whitespace as one space; whole words first
// on any line, then inside a word ("Sign" in "Signin"); none so, then the lines and the query without spaces (a CJK
// line comes a character a word). None of those for a query with a digit: whole words again where the screen has OCR's
// look-alike at the query's digits alone (ocr_same: Windows reads ZQXST000W as ZQXSTOOOW; "1" never finds "File").
pub fn find_words(words: &[OcrWord], query: &str) -> Option<[f32; 4]> {
    let spaced = query.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    if spaced.is_empty() {
        return None;
    }
    let mut lines: Vec<Vec<&OcrWord>> = Vec::new();
    for w in words {
        match lines.iter_mut().find(|l| l[0].line == w.line) {
            Some(l) => l.push(w),
            None => lines.push(vec![w]),
        }
    }
    lines.sort_by(|a, b| a[0].y.total_cmp(&b[0].y));
    let solid = spaced.replace(' ', "");
    lines
        .iter()
        .find_map(|l| line_match(l, " ", &spaced, true, false))
        .or_else(|| lines.iter().find_map(|l| line_match(l, " ", &spaced, false, false)))
        .or_else(|| lines.iter().find_map(|l| line_match(l, "", &solid, false, false)))
        .or_else(|| spaced.contains(|c: char| c.is_ascii_digit()).then(|| lines.iter().find_map(|l| line_match(l, " ", &spaced, true, true))).flatten())
}

// A lowercase character as OCR mistakes it: 0 as o, 1 and i as l, 5 as s (ASCII for ASCII)
fn ocr_fold(c: char) -> char {
    match c {
        '0' => 'o',
        '1' | 'i' => 'l',
        '5' => 's',
        c => c,
    }
}

// Lowercase `seen` is what OCR may have read for lowercase `query`: the same but where the query has a digit and the
// screen its look-alike (ocr_fold)
fn ocr_same(seen: &str, query: &str) -> bool {
    seen.chars().count() == query.chars().count() && seen.chars().zip(query.chars()).all(|(s, q)| s == q || q.is_ascii_digit() && ocr_fold(s) == ocr_fold(q))
}

// The box of a line's words (joined by `gap`) that the first `query` in it overlaps; whole: only a match from a word's
// start to a word's end ("Save", not the "save" in "Unsaved"); fold: a whole match may be ocr_same
fn line_match(line: &[&OcrWord], gap: &str, query: &str, whole: bool, fold: bool) -> Option<[f32; 4]> {
    let mut joined = String::new();
    let mut spans = Vec::with_capacity(line.len());
    for (i, w) in line.iter().enumerate() {
        if i > 0 {
            joined.push_str(gap);
        }
        let start = joined.len();
        joined.push_str(&w.text.to_lowercase());
        spans.push((start, joined.len()));
    }
    // (an ocr_same match is as long in bytes as the query: its look-alikes are ASCII)
    let same = |t: &str| if fold { ocr_same(t, query) } else { t == query };
    let at = if whole {
        spans.iter().map(|s| s.0).find(|&s| joined.get(s..s + query.len()).is_some_and(&same) && spans.iter().any(|e| e.1 == s + query.len()))?
    } else {
        joined.find(query)?
    };
    let end = at + query.len();
    line.iter()
        .zip(&spans)
        .filter(|(_, (s, e))| *s < end && *e > at)
        .map(|(w, _)| [w.x, w.y, w.x + w.w, w.y + w.h])
        .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
        .map(|[l, t, r, b]| [l, t, r - l, b - t])
}

#[cfg(test)]
mod find_words_tests {
    use super::*;

    // A line of words from `x` at `y`, each 10 px a character wide and 20 px high, 10 px apart
    fn line(n: u32, mut x: f32, y: f32, text: &str) -> Vec<OcrWord> {
        text.split_whitespace()
            .map(|t| {
                let w = 10.0 * t.chars().count() as f32;
                let word = OcrWord { text: t.into(), line: n, x, y, w, h: 20.0 };
                x += w + 10.0;
                word
            })
            .collect()
    }

    #[test]
    fn text_found_among_the_words() {
        // Line 0 is the lower one: lines go top to bottom by their first word, not by the recognizer's count
        let words =
            [line(0, 0.0, 200.0, "Sign in to continue"), line(1, 50.0, 100.0, "Signin  or Create account"), line(2, 0.0, 300.0, "Sign in again")].concat();
        assert_eq!(find_words(&words, "to   continue"), Some([80.0, 200.0, 20.0 + 10.0 + 80.0, 20.0]), "two words, the query's spaces as one");
        assert_eq!(find_words(&words, "CREATE account"), Some([50.0 + 60.0 + 10.0 + 20.0 + 10.0, 100.0, 60.0 + 10.0 + 70.0, 20.0]), "any case");
        assert_eq!(find_words(&words, "Sign"), Some([0.0, 200.0, 40.0, 20.0]), "a whole word before the upper line's Signin");
        assert_eq!(find_words(&words, "Signi"), Some([50.0, 100.0, 60.0, 20.0]), "inside a word: that word; the upper line first");
        assert_eq!(find_words(&words, "sign in"), Some([0.0, 200.0, 40.0 + 10.0 + 20.0, 20.0]), "a match with its spaces before one without");
        assert_eq!(find_words(&words, "in a"), Some([50.0, 300.0, 20.0 + 10.0 + 50.0, 20.0]), "part of a word counts it");
        assert_eq!(find_words(&words, "Log out"), None);
        assert_eq!((find_words(&words, ""), find_words(&words, "  \t"), find_words(&[], "Sign")), (None, None, None));
    }

    #[test]
    fn whole_words_first() {
        let words =
            [line(0, 0.0, 0.0, "Unsaved changes"), line(1, 0.0, 40.0, "Booking"), line(2, 300.0, 80.0, "Cancel Save"), line(3, 0.0, 120.0, "OK")].concat();
        assert_eq!(find_words(&words, "save"), Some([370.0, 80.0, 40.0, 20.0]), "the Save button, not Unsaved above it");
        assert_eq!(find_words(&words, "OK"), Some([0.0, 120.0, 20.0, 20.0]), "a later OK before Booking");
        assert_eq!(find_words(&words, "saved ch"), Some([0.0, 0.0, 70.0 + 10.0 + 70.0, 20.0]), "no whole word: inside one");
        assert_eq!(find_words(&words, "cel sa"), Some([300.0, 80.0, 60.0 + 10.0 + 40.0, 20.0]));
    }

    #[test]
    fn text_found_in_other_scripts() {
        let words = [line(0, 0.0, 0.0, "Счёт за электрика"), line(1, 0.0, 40.0, "東 京 駅 の 切 符")].concat();
        assert_eq!(find_words(&words, "СЧЁТ ЗА"), Some([0.0, 0.0, 40.0 + 10.0 + 20.0, 20.0]), "Cyrillic, any case");
        assert_eq!(find_words(&words, "京駅"), Some([20.0, 40.0, 30.0, 20.0]), "CJK: a character a word, joined without spaces");
        assert_eq!(find_words(&words, "駅 の切符"), Some([40.0, 40.0, 70.0, 20.0]));
        assert_eq!(find_words(&words, "大阪"), None);
    }

    // OCR reads digits as their look-alike letters; a query with a digit finds them, a plain word never folds
    #[test]
    fn digits_read_as_letters() {
        let words =
            [line(0, 0.0, 0.0, "Show ZQXSTOOOW here"), line(1, 0.0, 40.0, "Call lO1 now"), line(2, 0.0, 80.0, "Room 5ign"), line(3, 0.0, 120.0, "Code 101")]
                .concat();
        assert_eq!(find_words(&words, "ZQXST000W"), Some([50.0, 0.0, 90.0, 20.0]), "000 read as OOO");
        assert_eq!(find_words(&words, "101"), Some([50.0, 120.0, 30.0, 20.0]), "an exact match before a folded one above it");
        assert_eq!(find_words(&words, "l01"), Some([50.0, 40.0, 30.0, 20.0]), "1 read as l, 0 as O");
        assert_eq!(find_words(&words, "10l"), None, "only at the query's digits: its l isn't the screen's 1");
        assert_eq!(find_words(&words, "Sign"), None, "a plain word never folds: 5ign isn't Sign");
        assert_eq!(find_words(&words, "ZQXST0O1W"), None, "1 isn't O");
    }

    // A folded digit never matches inside a word or a word that differs elsewhere
    #[test]
    fn digits_never_inside_words() {
        let words = [line(0, 0.0, 0.0, "File Edit View"), line(1, 0.0, 40.0, "Close Download"), line(2, 0.0, 80.0, "Tools")].concat();
        assert_eq!(find_words(&words, "1"), None, "1 isn't the i in File");
        assert_eq!(find_words(&words, "10"), None, "10 isn't the lo in Close or Download");
        assert_eq!(find_words(&words, "T00ls"), Some([0.0, 80.0, 50.0, 20.0]), "a whole word with look-alikes at the digits");
        assert_eq!(find_words(&words, "5"), None);
    }
}

// --- Key-shaped values (settings.rs export and import; settings/agent.js keyShapes, tests/fixtures/key-shapes.json "rule", T45) ---

// The prefixes providers give their keys and tokens
const KEY_PREFIXES: [&str; 25] = [
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "xai-",
    "gsk_",
    "hf_",
    "nvapi-",
    "fw_",
    "r8_",
    "pplx-",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
    "xapp-",
    "tgp_v1_",
    "AIza",
];

// A name that looks like it holds a secret: one of its words (split at non-letters/digits and lower-to-upper changes)
// or all of them joined is a secret's (settings/agent.js the same: tests/fixtures/api-call.json "stripRule"), so
// "apiKey" and "X-Auth-Token" are, "keywords" and "author" aren't
pub fn secret_name(name: &str) -> bool {
    let mut words = vec![String::new()];
    let mut prev = ' ';
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() || (prev.is_ascii_lowercase() && c.is_ascii_uppercase()) {
            words.push(String::new());
        }
        if c.is_ascii_alphanumeric() {
            words.last_mut().unwrap().push(c.to_ascii_lowercase());
        }
        prev = c;
    }
    const WORDS: [&str; 22] = [
        "auth",
        "authorization",
        "key",
        "apikey",
        "token",
        "secret",
        "password",
        "passwd",
        "pwd",
        "pass",
        "pw",
        "pin",
        "login",
        "cookie",
        "session",
        "appid",
        "signature",
        "sig",
        "bearer",
        "credential",
        "credentials",
        "jwt",
    ];
    words.iter().any(|w| WORDS.contains(&w.as_str()))
        || ["apikey", "accesstoken", "authtoken", "clientsecret", "appkey", "sessionid"].contains(&words.concat().as_str())
}

// Does the text end with a secret name given a value: `NAME=`, `NAME:`, `"NAME": "` (spaces or tabs around the = or :),
// or an option `-NAME ` / `--NAME `?
fn secret_assigned(before: &[u8]) -> bool {
    fn blank(c: &u8) -> bool {
        *c == b' ' || *c == b'\t'
    }
    // without its trailing spaces and tabs
    fn trim(s: &[u8]) -> &[u8] {
        &s[..s.len() - s.iter().rev().take_while(|c| blank(c)).count()]
    }
    // its trailing run of A-Z a-z 0-9 _ -
    fn tail(s: &[u8]) -> &[u8] {
        &s[s.len() - s.iter().rev().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_' || **c == b'-').count()..]
    }
    let name_ok = |n: &[u8]| !n.is_empty() && secret_name(std::str::from_utf8(n).unwrap_or(""));
    // NAME = value
    let s = trim(before.strip_suffix(b"\"").unwrap_or(before));
    if let Some(s) = s.strip_suffix(b"=").or_else(|| s.strip_suffix(b":")) {
        let s = trim(s);
        if name_ok(tail(s.strip_suffix(b"\"").unwrap_or(s))) {
            return true;
        }
    }
    // --NAME value
    let s = trim(before);
    let opt = tail(s);
    let lone = s.len() < before.len() && (opt.len() == s.len() || blank(&s[s.len() - opt.len() - 1]));
    let name = opt.strip_prefix(b"--").or_else(|| opt.strip_prefix(b"-"));
    lone && name.is_some_and(name_ok)
}

// The (start, end) of each value in the text that looks like a pasted key, in order. Tokens are runs of A-Z a-z 0-9 _ -
// (a JWT takes its two dots too); one is a key when it has a provider's prefix and 16+ characters after it, is a JWT, is
// 20+ long with an uppercase letter, a lowercase one and a digit, is 32+ long without uppercase, with a digit and a
// letter and not only hex and dashes, is 20+ long after "Bearer ", is an AWS access key (AKIA / ASIA and 16 of A-Z 0-9),
// or is 32+ hex given to a secret name (secret_assigned). A UUID, a bare hash, a slug or a {reference} isn't one.
pub fn key_shapes(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let tok = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-';
    let run = |i: usize| b[i..].iter().take_while(|&&c| tok(c)).count();
    // eyJ, 10+, a dot, 10+, a dot, 10+: its end
    let jwt = |i: usize| {
        if !b[i..].starts_with(b"eyJ") {
            return None;
        }
        let mut j = i + 3;
        for dot in [true, true, false] {
            let n = run(j);
            if n < 10 || dot && b.get(j + n) != Some(&b'.') {
                return None;
            }
            j += n + usize::from(dot);
        }
        Some(j)
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !tok(b[i]) {
            i += 1;
            continue;
        }
        if let Some(end) = jwt(i) {
            out.push((i, end));
            i = end;
            continue;
        }
        let end = i + run(i);
        let t = &b[i..end];
        let (upper, lower, digit) = (t.iter().any(u8::is_ascii_uppercase), t.iter().any(u8::is_ascii_lowercase), t.iter().any(u8::is_ascii_digit));
        let prefixed = KEY_PREFIXES.iter().any(|p| t.starts_with(p.as_bytes()) && t.len() - p.len() >= 16);
        let mixed = t.len() >= 20 && upper && lower && digit;
        let lowercase = t.len() >= 32 && !upper && digit && lower && !t.iter().all(|c| c.is_ascii_hexdigit() || *c == b'-');
        let before = text[..i].trim_end_matches(' ').as_bytes();
        let bearer = t.len() >= 20 && before.len() < i && before.len() >= 6 && before[before.len() - 6..].eq_ignore_ascii_case(b"bearer");
        let aws = t.len() == 20 && (t.starts_with(b"AKIA") || t.starts_with(b"ASIA")) && t[4..].iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        let hex = t.len() >= 32 && t.iter().all(u8::is_ascii_hexdigit) && secret_assigned(&b[..i]);
        if prefixed || mixed || lowercase || bearer || aws || hex {
            out.push((i, end));
        }
        i = end;
    }
    out
}

// The text without its key-shaped values
pub fn strip_key_shapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for (start, end) in key_shapes(text) {
        out.push_str(&text[pos..start]);
        pos = end;
    }
    out.push_str(&text[pos..]);
    out
}

// --- Start from other tools: rondell.exe --ring / --pill / --link (main.rs, core/hook.rs launch, settings.rs copyLaunch, N109) ---

// What another tool asked for by name: a ring opened at the cursor for clicking, or a pill run as its own hotkey would;
// Link is a ring a rondell:// link named (a web page can fire one, so it stays out where a hotkey would)
#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    Ring(String),
    Pill(String),
    Link(String),
}

// argv[1] asks for a launch: then it's the only thing the arguments say (--restart and --welcome are ignored: a `%1` an
// app didn't quote can add arguments), and one launch_args refuses does nothing (main.rs)
pub fn is_launch_flag(arg: &str) -> bool {
    matches!(arg, "--ring" | "--pill" | "--link")
}

// The arguments after the exe: `--ring <name>`, `--pill <name>` or `--link <url>` first (a link only ever names a ring:
// ring_link_name); anything else, a blank name or a link that isn't a ring's is None
pub fn launch_args(args: &[String]) -> Option<Launch> {
    let [flag, value, ..] = args else { return None };
    let launch = match flag.as_str() {
        "--ring" => Launch::Ring(value.clone()),
        "--pill" => Launch::Pill(value.clone()),
        "--link" => Launch::Link(ring_link_name(value)?),
        _ => return None,
    };
    let (Launch::Ring(name) | Launch::Pill(name) | Launch::Link(name)) = &launch;
    (!name.trim().is_empty()).then_some(launch)
}

const LINK_RING: &str = "ring/";

// rondell://ring/<percent-encoded name> → the name. The scheme and `ring` in any case; a query, a fragment and one trailing
// slash go; the rest must decode as UTF-8 (a bad %XX is None). Anything else, a pill's link too, is None: a web page can
// fire a link, so a link never runs a pill (N109)
pub fn ring_link_name(url: &str) -> Option<String> {
    let ci = |s: &str, p: &str| s.get(..p.len()).filter(|h| h.eq_ignore_ascii_case(p)).map(|_| s[p.len()..].to_string());
    let rest = ci(url.trim(), brand::LINK_SCHEME)?;
    let rest = ci(&rest, LINK_RING)?;
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let name = percent_decode(rest.strip_suffix('/').unwrap_or(rest))?;
    (!name.trim().is_empty()).then_some(name)
}

// A ring's link: every byte but unreserved ASCII (letters, digits, - . _ ~) as %XX, so any name comes back whole
pub fn ring_link(name: &str) -> String {
    let mut out = format!("{}{LINK_RING}", brand::LINK_SCHEME);
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// %XX decoded strictly (url_decode is lenient): a % without two hex digits, or bytes that aren't UTF-8, are None
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = |j: usize| b.get(j).and_then(|c| (*c as char).to_digit(16));
            out.push((hex(i + 1)? * 16 + hex(i + 2)?) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

// `"<exe>" <flag> "<name>"` as a shortcut, Stream Deck or a script starts it (also the link's shell command, with "%1"):
// each quoted by the MSVC argv rules (CommandLineToArgvW, Rust's args), a `"` as \" and backslashes before a quote doubled
pub fn launch_line(exe: &str, flag: &str, name: &str) -> String {
    format!("{} {flag} {}", argv_quote(exe), argv_quote(name))
}

fn argv_quote(s: &str) -> String {
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in s.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        out.push_str(&"\\".repeat(if c == '"' { slashes * 2 + 1 } else { slashes }));
        slashes = 0;
        out.push(c);
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

// The one of `names` equal to `want`, trimmed and in any case: its index; none or several is None. settings/pills.js
// launchMatches warns by the same rule
pub fn one_named<'a>(names: impl IntoIterator<Item = &'a str>, want: &str) -> Option<usize> {
    let want = want.trim().to_lowercase();
    if want.is_empty() {
        return None;
    }
    let mut hits = names.into_iter().enumerate().filter(|(_, n)| n.trim().to_lowercase() == want).map(|(i, _)| i);
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    // The args after argv[0] as CommandLineToArgvW reads them (no "" pairs: launch_line never writes one)
    fn argv(line: &str) -> Vec<String> {
        let (mut args, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    let mut n = 1;
                    while chars.peek() == Some(&'\\') {
                        chars.next();
                        n += 1;
                    }
                    if chars.peek() == Some(&'"') {
                        cur.push_str(&"\\".repeat(n / 2));
                        if n % 2 == 1 {
                            cur.push(chars.next().unwrap());
                        }
                    } else {
                        cur.push_str(&"\\".repeat(n));
                    }
                    any = true;
                }
                '"' => (quoted, any) = (!quoted, true),
                ' ' | '\t' if !quoted => {
                    if std::mem::take(&mut any) {
                        args.push(std::mem::take(&mut cur));
                    }
                }
                c => {
                    cur.push(c);
                    any = true;
                }
            }
        }
        if any {
            args.push(cur);
        }
        args
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    const NAMES: [&str; 11] =
        ["Writing", "Writing help", "a/b", "100% sure", "#1 ring", "why? & how", r#"say "hi""#, "Письмо", "翻訳する", r"back\slash\", r#"x\"y\\"#];

    // Every name survives its command line (as Windows splits it) and its link
    #[test]
    fn names_come_back_whole_from_the_line_and_the_link() {
        let exe = r"C:\Users\Ann Lee\AppData\Local\Rondell\current\rondell.exe";
        for n in NAMES {
            for (flag, want) in [("--ring", Launch::Ring(n.into())), ("--pill", Launch::Pill(n.into()))] {
                let a = argv(&launch_line(exe, flag, n));
                assert_eq!(a, [exe, flag, n], "{n}");
                assert_eq!(launch_args(&a[1..]), Some(want), "{n}");
            }
            let link = ring_link(n);
            assert!(link[brand::LINK_SCHEME.len()..].bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~%/".contains(&b)), "{link}");
            assert_eq!(ring_link_name(&link).as_deref(), Some(n), "{link}");
            assert_eq!(launch_args(&args(&["--link", &link])), Some(Launch::Link(n.into())));
        }
        assert_eq!(ring_link("Writing help"), brand::named("rondell://ring/Writing%20help"));
        assert_eq!(ring_link("Пи"), brand::named("rondell://ring/%D0%9F%D0%B8"));
        // the registered shell command
        assert_eq!(launch_line(r"C:\Rondell\rondell.exe", "--link", "%1"), r#""C:\Rondell\rondell.exe" --link "%1""#);
    }

    #[test]
    fn a_link_names_only_a_ring() {
        for (url, want) in [
            ("RONDELL://Ring/Writing", "Writing"),
            ("rondell://ring/Writing%20help?from=web#top", "Writing help"),
            ("rondell://ring/Writing/", "Writing"),
            ("rondell://ring/a%2Fb", "a/b"),
            ("rondell://ring/%e7%bf%bb", "翻"),
        ] {
            assert_eq!(ring_link_name(&brand::named(url)).as_deref(), Some(want), "{url}");
        }
        for url in [
            "rondell://pill/Translate",
            "rondell://PILL/Translate",
            "rondell://ring/",
            "rondell://ring/%20",
            "rondell://ring/?x",
            "rondell://ring/%zz",
            "rondell://ring/%4",
            "rondell://ring/%FF",
            "rondell://ring/%+F",
            "rondell://rings/Writing",
            "rondell://ringWriting",
            "rondell:ring/Writing",
            "https://ring/Writing",
            "",
            "rondell://",
        ] {
            assert_eq!(ring_link_name(&brand::named(url)), None, "{url}");
        }
        assert_eq!(launch_args(&args(&["--link", &brand::named("rondell://pill/Translate")])), None, "a link never runs a pill");
    }

    #[test]
    fn only_a_launch_flag_first_with_a_name_launches() {
        assert_eq!(launch_args(&args(&["--ring", " Writing "])), Some(Launch::Ring(" Writing ".into())));
        assert_eq!(launch_args(&args(&["--pill", "Translate", "--ring", "x"])), Some(Launch::Pill("Translate".into())));
        let refused: [&[&str]; 8] = [
            &[],
            &["--ring"],
            &["--ring", "  "],
            &["--pill", ""],
            &["--welcome"],
            &["--restart", "--ring"],
            &["x", "--ring", "Writing"],
            &["--RING", "Writing"],
        ];
        for a in refused {
            assert_eq!(launch_args(&args(a)), None, "{a:?}");
        }
        // a refused one with its flag first still does nothing else (main.rs); only these three are flags
        assert!(["--ring", "--pill", "--link"].iter().all(|f| is_launch_flag(f)));
        assert!(!["--RING", "--restart", "--welcome", "rondell://ring/x", ""].iter().any(|f| is_launch_flag(f)));
    }

    #[test]
    fn exactly_one_name_matches_trimmed_in_any_case() {
        assert_eq!(one_named(["Text", " writing ", "Files"], "WRITING"), Some(1));
        assert_eq!(one_named(["Письмо", "x"], " письмо"), Some(0));
        assert_eq!(one_named(["Text", "text "], "text"), None, "two share it");
        assert_eq!(one_named(["Text"], "Files"), None);
        assert_eq!(one_named(["", " "], " "), None, "a blank name matches nothing");
    }
}

// --- Where a press began: a rule's or pill's `at` (core/rings.rs, docs/rings-and-pills.md) ---

// A corner's square and an edge's band in DIP, × the monitor's scale: the same size to the eye at any scale
pub const AT_CORNER_DIP: f32 = 64.0;
pub const AT_EDGE_DIP: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

// A corner (its two edges) or an edge of any monitor, a monitor by device name ("\\.\DISPLAY2"), or a region of one in
// fractions of its whole rectangle, [x0, y0, x1, y1]: they survive a scale or resolution change, physical px wouldn't
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At<'a> {
    Corner(Edge, Edge),
    Edge(Edge),
    Monitor(&'a str),
    Region(&'a str, [f64; 4]),
}

impl<'a> At<'a> {
    // "top-left" … "bottom-right"; any other name is None (the condition fails)
    pub fn corner(name: &str) -> Option<At<'a>> {
        let (v, h) = name.split_once('-')?;
        let v = edge(v).filter(|e| matches!(e, Edge::Top | Edge::Bottom))?;
        Some(At::Corner(v, edge(h).filter(|e| matches!(e, Edge::Left | Edge::Right))?))
    }

    pub fn edge(name: &str) -> Option<At<'a>> {
        edge(name).map(At::Edge)
    }
}

fn edge(name: &str) -> Option<Edge> {
    match name {
        "top" => Some(Edge::Top),
        "bottom" => Some(Edge::Bottom),
        "left" => Some(Edge::Left),
        "right" => Some(Edge::Right),
        _ => None,
    }
}

// The monitor the cursor was on as a press began: device name, whole rectangle (left, top, right, bottom; physical px, as
// the cursor), scale (DPI / 96)
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub device: String,
    pub rect: (i32, i32, i32, i32),
    pub scale: f32,
}

// Whether the cursor (physical px) was where `at` says on its monitor (None: not known). Only the cursor's own monitor is
// matched by name, so one that's gone (or renumbered) fails rather than matching the wrong screen; so does a region
// that isn't x0 < x1, y0 < y1 within 0..1
pub fn at_holds(at: &At, (x, y): (i32, i32), mon: Option<&Monitor>) -> bool {
    let Some(m) = mon else { return false };
    let (l, t, r, b) = m.rect;
    if x < l || x >= r || y < t || y >= b {
        return false;
    }
    // a corner is in both its edges' bands, at its own size
    let near = |e: Edge, dip: f32| {
        let px = (dip * m.scale).round() as i32;
        match e {
            Edge::Top => y < t + px,
            Edge::Bottom => y >= b - px,
            Edge::Left => x < l + px,
            Edge::Right => x >= r - px,
        }
    };
    let named = |d: &str| !d.is_empty() && d.eq_ignore_ascii_case(&m.device);
    match *at {
        At::Corner(v, h) => near(v, AT_CORNER_DIP) && near(h, AT_CORNER_DIP),
        At::Edge(e) => near(e, AT_EDGE_DIP),
        At::Monitor(d) => named(d),
        At::Region(d, [x0, y0, x1, y1]) => {
            let ok = [x0, y0, x1, y1].iter().all(|v| (0.0..=1.0).contains(v)) && x0 < x1 && y0 < y1;
            // in whole pixels, its edges at the nearest one and inclusive: a far side saved to 4 decimals (0.9996 of
            // 2560 px is 2558.98) still takes the last pixel
            let px = |f: f64, lo: i32, hi: i32| lo + (f * (hi - lo) as f64).round() as i32;
            ok && named(d) && (px(x0, l, r)..=px(x1, l, r)).contains(&x) && (px(y0, t, b)..=px(y1, t, b)).contains(&y)
        }
    }
}

// --- A press's site: a rule's `sites`, the site condition (core/rings.rs, engine/text.rs; settings/state.js normSites and
// siteIn do the same, tests/fixtures/site-cases.json "rule") ---

// The site an address-bar value, a pasted link or a typed entry names: its host as a browser reads it (lowercase, IDN as
// punycode), without one trailing dot or a "www." that leaves a dot; "" for none. Another scheme than http(s) is no site,
// unless it's a host and port ("localhost:3000")
pub fn site_host(value: &str) -> String {
    let v = value.trim();
    if v.is_empty() {
        return String::new();
    }
    let scheme = v.split_once(':').map(|(s, _)| s).filter(|s| {
        let mut chars = s.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    let link = match scheme {
        Some(s) if s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https") => v.to_string(),
        Some(s) => {
            let rest = &v[s.len() + 1..];
            let port = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if port == 0 || !matches!(rest[port..].chars().next(), None | Some('/' | '?' | '#')) {
                return String::new();
            }
            format!("http://{v}")
        }
        None => format!("http://{v}"),
    };
    let Ok(parsed) = url::Url::parse(&link) else { return String::new() };
    let host = parsed.host_str().unwrap_or("");
    let host = host.strip_suffix('.').unwrap_or(host);
    let host = host.strip_prefix("www.").filter(|h| h.contains('.')).unwrap_or(host);
    if host.len() > 253 {
        return String::new();
    }
    host.to_string()
}

// Whether a site (site_host's) is one of the list's or under one ("m.youtube.com" under "youtube.com"); each entry is read
// by site_host. An unknown site, or an entry that names none, is in nothing
pub fn site_in<'a>(list: impl IntoIterator<Item = &'a str>, host: &str) -> bool {
    !host.is_empty() && list.into_iter().map(site_host).any(|e| !e.is_empty() && (host == e || host.strip_suffix(e.as_str()).is_some_and(|h| h.ends_with('.'))))
}

// --- Text snippets: a pill's abbreviation, typed anywhere, runs it (core/hook.rs, N110, N111) ---

// A pill's abbreviation as Settings keeps it (state.js abbrevOk, tests/fixtures/abbrev-cases.json): trimmed, 2–32
// characters (code points), none of them whitespace or a control character; else None. Rust's trim and is_whitespace
// are Unicode's White_Space and is_control its Cc, as the page's regexes.
pub fn abbrev_ok(v: &str) -> Option<String> {
    let t = v.trim();
    let n = t.chars().count();
    ((2..=32).contains(&n) && !t.chars().any(|c| c.is_whitespace() || c.is_control())).then(|| t.to_string())
}

// The characters typed last (the keyboard hook's, N110): in memory only, at most `cap` (the longest abbreviation's + 1,
// for the character before it)
#[derive(Default)]
pub struct Typed {
    chars: std::collections::VecDeque<char>,
    cap: usize,
}

impl Typed {
    pub fn new(cap: usize) -> Self {
        Typed { chars: std::collections::VecDeque::with_capacity(cap), cap }
    }

    pub fn push(&mut self, c: char) {
        if self.cap == 0 {
            return;
        }
        if self.chars.len() == self.cap {
            self.chars.pop_front();
        }
        self.chars.push_back(c);
    }

    pub fn clear(&mut self) {
        self.chars.clear();
    }

    // The first of `abbrevs` (pill id, abbreviation, in table order) the typed text ends with, case and all, where it
    // starts a word: one starting with a cased letter (Latin, Cyrillic, Greek…) or a digit needs none before it ("sig"
    // isn't in "design"); scripts without spaces between words (CJK, Thai) match anywhere. Its pill and how many
    // characters to erase.
    pub fn ends_with<'a>(&self, abbrevs: &'a [(String, String)]) -> Option<(&'a str, usize)> {
        abbrevs.iter().find_map(|(pill, a)| {
            let n = a.chars().count();
            let ends = n <= self.chars.len() && a.chars().rev().zip(self.chars.iter().rev()).all(|(x, y)| x == *y);
            let wordy = |c: char| c.is_numeric() || c.is_lowercase() || c.is_uppercase();
            let word = !a.starts_with(wordy) || !self.chars.len().checked_sub(n + 1).is_some_and(|i| wordy(self.chars[i]));
            (ends && word).then_some((pill.as_str(), n))
        })
    }
}

#[cfg(test)]
mod at_tests {
    use super::*;

    fn mon(device: &str, rect: (i32, i32, i32, i32), scale: f32) -> Monitor {
        Monitor { device: device.into(), rect, scale }
    }

    fn corner(name: &str) -> At<'static> {
        At::corner(name).unwrap()
    }

    fn edge(name: &str) -> At<'static> {
        At::edge(name).unwrap()
    }

    const ONE: &str = r"\\.\DISPLAY1";
    const TWO: &str = r"\\.\DISPLAY2";

    #[test]
    fn corners_and_edges_at_100_percent() {
        let m = mon(ONE, (0, 0, 1920, 1080), 1.0);
        let on = |at: &At, x, y| at_holds(at, (x, y), Some(&m));
        for (name, x, y) in
            [("top-left", 0, 0), ("top-left", 63, 63), ("top-right", 1919, 0), ("top-right", 1856, 63), ("bottom-left", 0, 1079), ("bottom-right", 1919, 1079)]
        {
            assert!(on(&corner(name), x, y), "{name} {x},{y}");
        }
        assert!(!on(&corner("top-left"), 64, 10) && !on(&corner("top-left"), 10, 64) && !on(&corner("top-right"), 5, 5));
        for (name, x, y) in [("top", 500, 0), ("top", 500, 23), ("bottom", 500, 1079), ("bottom", 500, 1056), ("left", 0, 500), ("right", 1919, 500)] {
            assert!(on(&edge(name), x, y), "{name} {x},{y}");
        }
        assert!(!on(&edge("top"), 500, 24) && !on(&edge("bottom"), 500, 1055) && !on(&edge("left"), 24, 500) && !on(&edge("right"), 1895, 500));
        assert!(["top", "bottom", "left", "right"].iter().all(|e| !on(&edge(e), 960, 540)), "the middle is no edge");
        // a corner counts for both its edges
        assert!(on(&edge("top"), 0, 0) && on(&edge("left"), 0, 0) && on(&edge("bottom"), 1919, 1079) && on(&edge("right"), 1919, 1079));
    }

    #[test]
    fn the_scale_sizes_the_bands() {
        let at = |scale: f32, a: &At, x, y| at_holds(a, (x, y), Some(&mon(ONE, (0, 0, 2880, 1620), scale)));
        assert!(at(1.5, &corner("top-left"), 95, 95) && !at(1.5, &corner("top-left"), 96, 0));
        assert!(at(1.5, &edge("top"), 500, 35) && !at(1.5, &edge("top"), 500, 36));
        assert!(!at(1.0, &edge("top"), 500, 30) && at(1.5, &edge("top"), 500, 30), "150 %: a band 36 px deep, 24 at 100 %");
        assert!(!at(1.0, &corner("bottom-right"), 2800, 1540) && at(1.5, &corner("bottom-right"), 2800, 1540));
    }

    // Monitors left of and above the primary have negative coordinates; each has its own corners and edges
    #[test]
    fn monitors_left_of_and_above_the_primary() {
        let left = mon(TWO, (-1920, 0, 0, 1080), 1.0);
        assert!(at_holds(&corner("top-left"), (-1920, 0), Some(&left)) && at_holds(&corner("top-right"), (-1, 0), Some(&left)));
        assert!(at_holds(&edge("right"), (-1, 500), Some(&left)) && !at_holds(&edge("left"), (-1, 500), Some(&left)));
        let above = mon(TWO, (0, -1080, 1920, 0), 1.0);
        assert!(at_holds(&edge("bottom"), (500, -1), Some(&above)) && at_holds(&corner("top-left"), (0, -1080), Some(&above)));
        assert!(!at_holds(&edge("top"), (500, -1), Some(&above)));
    }

    #[test]
    fn two_monitors_side_by_side() {
        let (one, two) = (mon(ONE, (0, 0, 1920, 1080), 1.0), mon(TWO, (1920, 0, 4480, 1440), 1.5));
        assert!(at_holds(&edge("right"), (1919, 500), Some(&one)) && at_holds(&edge("left"), (1920, 500), Some(&two)));
        assert!(at_holds(&edge("left"), (1955, 500), Some(&two)) && !at_holds(&edge("left"), (1956, 500), Some(&two)));
        assert!(at_holds(&At::Monitor(TWO), (1920, 500), Some(&two)) && !at_holds(&At::Monitor(ONE), (1920, 500), Some(&two)));
        assert!(at_holds(&At::Monitor(r"\\.\display1"), (10, 10), Some(&one)), "any case");
        assert!(!at_holds(&edge("left"), (10, 500), Some(&two)), "a cursor off the monitor it came with: nothing holds");
    }

    // One region in fractions is the same part of the screen at any resolution
    #[test]
    fn a_region_in_fractions_of_its_monitor() {
        let region = At::Region(ONE, [0.5, 0.5, 1.0, 1.0]);
        let (hd, uhd) = (mon(ONE, (0, 0, 1920, 1080), 1.0), mon(ONE, (0, 0, 3840, 2160), 1.5));
        assert!(at_holds(&region, (960, 540), Some(&hd)) && !at_holds(&region, (959, 540), Some(&hd)) && at_holds(&region, (1919, 1079), Some(&hd)));
        assert!(at_holds(&region, (1920, 1080), Some(&uhd)) && !at_holds(&region, (1919, 1080), Some(&uhd)) && at_holds(&region, (3839, 2159), Some(&uhd)));
        let left = At::Region(TWO, [0.0, 0.0, 0.25, 0.1]);
        let two = mon(TWO, (-1920, 0, 0, 1080), 1.0);
        assert!(at_holds(&left, (-1920, 0), Some(&two)) && at_holds(&left, (-1440, 108), Some(&two)) && !at_holds(&left, (-1439, 50), Some(&two)));
        assert!(!at_holds(&left, (10, 10), Some(&hd)), "another monitor's region");
    }

    // A drag to the last pixel saves its clientX / innerWidth to 4 decimals, just under 1: the last pixel still holds
    #[test]
    fn a_region_to_the_last_pixel() {
        let qhd = mon(ONE, (0, 0, 2560, 1440), 1.0);
        let on = |at: &At, x, y| at_holds(at, (x, y), Some(&qhd));
        let right = At::Region(ONE, [0.9, 0.0, 0.9996, 1.0]); // 2559 / 2560
        assert!(on(&right, 2559, 0) && on(&right, 2559, 1439) && on(&right, 2304, 700) && !on(&right, 2303, 700));
        let bottom = At::Region(ONE, [0.0, 0.9, 1.0, 0.9993]); // 1439 / 1440
        assert!(on(&bottom, 0, 1439) && on(&bottom, 2559, 1439) && on(&bottom, 700, 1296) && !on(&bottom, 700, 1295));
        // 3840 px at 150 %: the page is 2560 wide, its last pixel's clientX 2559.33 (0.9997); 2160 high, 1439.33 (0.9995)
        let uhd = mon(ONE, (0, 0, 3840, 2160), 1.5);
        let corner = At::Region(ONE, [0.5, 0.5, 0.9997, 0.9995]);
        assert!(at_holds(&corner, (3839, 2159), Some(&uhd)) && at_holds(&corner, (1920, 1080), Some(&uhd)) && !at_holds(&corner, (1919, 2159), Some(&uhd)));
        // narrower than a pixel: its one pixel holds, its neighbours don't
        let thin = At::Region(ONE, [0.5, 0.0, 0.5001, 1.0]);
        assert!(on(&thin, 1280, 700) && !on(&thin, 1279, 700) && !on(&thin, 1281, 700));
    }

    #[test]
    fn a_gone_monitor_fails() {
        let one = mon(ONE, (0, 0, 1920, 1080), 1.0);
        assert!(!at_holds(&At::Monitor(r"\\.\DISPLAY3"), (10, 10), Some(&one)));
        assert!(!at_holds(&At::Region(r"\\.\DISPLAY3", [0.0, 0.0, 1.0, 1.0]), (10, 10), Some(&one)));
        // a press with no monitor: nothing holds, a corner neither
        for at in [corner("top-left"), edge("top"), At::Monitor(ONE), At::Region(ONE, [0.0, 0.0, 1.0, 1.0])] {
            assert!(!at_holds(&at, (0, 0), None), "{at:?}");
        }
    }

    #[test]
    fn malformed_shapes_fail() {
        for name in ["top", "left-top", "top-top", "right-left", "", "top-left-x", "Top-Left", "top_left"] {
            assert_eq!(At::corner(name), None, "{name}");
        }
        for name in ["middle", "", "Top", "top-left"] {
            assert_eq!(At::edge(name), None, "{name}");
        }
        let one = mon(ONE, (0, 0, 1920, 1080), 1.0);
        for rect in
            [[0.5, 0.0, 0.2, 1.0], [0.0, 0.5, 1.0, 0.5], [-0.1, 0.0, 1.0, 1.0], [0.0, 0.0, 1.1, 1.0], [f64::NAN, 0.0, 1.0, 1.0], [0.0, 0.0, f64::INFINITY, 1.0]]
        {
            assert!(!at_holds(&At::Region(ONE, rect), (960, 540), Some(&one)), "{rect:?}");
        }
        assert!(!at_holds(&At::Monitor(""), (10, 10), Some(&mon("", (0, 0, 1920, 1080), 1.0))), "no name names no monitor");
        assert!(!at_holds(&corner("top-left"), (0, 0), Some(&mon(ONE, (0, 0, 0, 0), 1.0))), "an empty rectangle");
    }
}

#[cfg(test)]
mod abbrev_tests {
    use super::*;

    // The cases the page's abbrevOk judges too (tests/abbrev.test.js)
    #[test]
    fn shared_abbrev_cases() {
        let cases: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/abbrev-cases.json")).unwrap();
        for c in cases.as_array().unwrap() {
            let text = c["text"].as_str().unwrap();
            assert_eq!(abbrev_ok(text).is_some(), c["ok"] == true, "{text:?}");
            if let Some(t) = abbrev_ok(text) {
                assert_eq!(t, text.trim());
            }
        }
    }

    fn typed(cap: usize, text: &str) -> Typed {
        let mut t = Typed::new(cap);
        text.chars().for_each(|c| t.push(c));
        t
    }

    fn list(a: &[(&str, &str)]) -> Vec<(String, String)> {
        a.iter().map(|(p, s)| (p.to_string(), s.to_string())).collect()
    }

    #[test]
    fn keeps_only_the_longest_abbreviations_length() {
        let t = typed(5, "hello ;addr");
        assert_eq!(t.chars.iter().collect::<String>(), ";addr");
        assert_eq!(t.ends_with(&list(&[("p", ";addr")])), Some(("p", 5)));
        assert_eq!(typed(0, "abc").chars.len(), 0, "no abbreviation: nothing is kept");
    }

    #[test]
    fn a_clear_forgets_what_was_typed() {
        let mut t = typed(8, ";ad");
        t.clear();
        "dr".chars().for_each(|c| t.push(c));
        assert_eq!(t.ends_with(&list(&[("p", ";addr")])), None);
        assert_eq!(t.ends_with(&list(&[("q", "dr")])), Some(("q", 2)));
    }

    #[test]
    fn matches_the_end_anywhere_in_the_text_case_sensitively() {
        let a = list(&[("p", ";addr")]);
        assert_eq!(typed(6, "x;addr").ends_with(&a), Some(("p", 5)), "a symbol first: no word start needed");
        assert_eq!(typed(5, ";ADDR").ends_with(&a), None);
        assert_eq!(typed(5, ";addr ").ends_with(&a), None, "only at the end");
        assert_eq!(typed(5, ";add").ends_with(&a), None);
    }

    #[test]
    fn a_letter_or_digit_first_needs_a_word_start() {
        let a = list(&[("p", "sig")]);
        assert_eq!(typed(4, "design").ends_with(&a), None);
        assert_eq!(typed(4, "1sig").ends_with(&a), None, "a digit before it");
        assert_eq!(typed(4, "дsig").ends_with(&a), None, "a Cyrillic letter before it");
        assert_eq!(typed(4, "sig").ends_with(&a), Some(("p", 3)), "nothing before it");
        assert_eq!(typed(4, "a sig").ends_with(&a), Some(("p", 3)));
        assert_eq!(typed(4, "(sig").ends_with(&a), Some(("p", 3)));
        assert_eq!(typed(4, "_sig").ends_with(&a), Some(("p", 3)), "an underscore is no letter");
        assert_eq!(typed(4, "x;sig").ends_with(&list(&[("q", ";sig")])), Some(("q", 4)), "a symbol first: anywhere");
    }

    #[test]
    fn the_first_in_table_order_wins() {
        // both end the text: the first listed
        assert_eq!(typed(6, "a;dr").ends_with(&list(&[("long", "a;dr"), ("short", ";dr")])), Some(("long", 4)));
        assert_eq!(typed(6, "a;dr").ends_with(&list(&[("short", ";dr"), ("long", "a;dr")])), Some(("short", 3)));
        // a prefix matches first while typing (the hook clears on a match): the longer never runs
        let a = list(&[("long", ";ab"), ("prefix", ";a")]);
        assert_eq!(typed(3, ";a").ends_with(&a), Some(("prefix", 2)));
        assert_eq!(typed(3, ";ab").ends_with(&a), Some(("long", 3)));
    }

    #[test]
    fn counts_characters_not_bytes() {
        let a = list(&[("ru", ";адрес"), ("ja", "住所"), ("emoji", ";👍")]);
        let cap = a.iter().map(|(_, s)| s.chars().count()).max().unwrap();
        assert_eq!(cap, 6);
        assert_eq!(typed(cap, "x;адрес").ends_with(&a), Some(("ru", 6)));
        assert_eq!(typed(cap, "東京の住所").ends_with(&a), Some(("ja", 2)), "no spaces between words: anywhere");
        assert_eq!(typed(cap, "東京sig").ends_with(&list(&[("p", "sig")])), Some(("p", 3)), "an uncased letter before it");
        assert_eq!(typed(cap, "ok;👍").ends_with(&a), Some(("emoji", 2)));
        assert_eq!(typed(cap, ";адрeс").ends_with(&a), None, "a Latin e is no Cyrillic е");
    }
}
