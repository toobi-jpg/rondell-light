// Pill steps, Try it, the pill builder agent and model requests (rules → rings live in rings.rs, user regexes in
// pattern.rs).
//
// A pill runs its steps in order on its own worker (Core::run_pill → run_pill), checking ctx.cancel between steps and
// handing every HTTP call the token and a deadline (300 s for a model call; Try it's for a dry run). Whatever
// needs the screen goes back with core::send, as JSON commands (App::command).
pub mod generate;
mod kept;
pub(crate) mod launch;
pub mod model;
pub(crate) mod rowacts;
pub(crate) mod shellmenu;
pub mod text;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering},
        mpsc, Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

use serde_json::{json, Map, Value};

use super::{
    actions, answers, bookmarks, brightness, builtin, capture, clipboard, files, jev, keys, media, pattern, provider, radio, rings, screen, send, system,
    CancelToken, CoreMsg, Press, StepCtx, TraceEntry,
};
use crate::{brand, paths, pure, qsguard, store::truthy};
use text::{clip, field, WS};

// The first pill with this id in any ring, else in the library (its own key runs it: hook.rs build)
pub fn find_pill(settings: &Value, id: &str) -> Option<Value> {
    if id.is_empty() {
        return None;
    }
    pills(settings).find(|p| p["id"] == id).cloned()
}

// Every ring's pills, then the library's
fn pills(settings: &Value) -> impl Iterator<Item = &Value> {
    let rings = settings["rings"].as_array().into_iter().flatten().filter_map(|r| r["pills"].as_array()).flatten();
    rings.chain(settings["library"]["pills"].as_array().into_iter().flatten())
}

// A pill's steps with their if / jev / ask / Ask AI lanes (text::holds_lanes), in order (a step, its yes lane, its no
// lane), down to the 3rd level
pub fn pill_steps(pill: &Value) -> Vec<&Value> {
    fn into<'a>(out: &mut Vec<&'a Value>, steps: &'a Value, depth: u32) {
        for st in steps.as_array().into_iter().flatten().filter(|s| s.is_object()) {
            out.push(st);
            if depth < 3 && text::holds_lanes(st) {
                into(out, &st["yesSteps"], depth + 1);
                into(out, &st["noSteps"], depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    into(&mut out, &pill["steps"], 1);
    out
}

// A pill of media steps only (play / pause, tracks, volume): they show their own song card or volume overlay, so the
// chosen pill doesn't become the busy status pill (the ring item's `media`)
pub fn pill_only_media(pill: &Value) -> bool {
    let steps = pill_steps(pill);
    !steps.is_empty() && steps.iter().all(|s| s["type"] == "media")
}

pub fn pill_has_step(pill: &Value, kind: &str) -> bool {
    pill_steps(pill).iter().any(|s| s["type"] == kind)
}

// A template that is just one reference that can stand for what a step made, spaces around it aside
#[derive(Debug, PartialEq)]
enum LoneRef<'a> {
    Picture(&'a str), // {sN.picture}: its id; {picture}, the run's: ""
    File(&'a str),    // {sN.file}
    Answer(&'a str),  // {sN.answer}
    Result,           // {result}
}

fn lone_ref(t: &str) -> Option<LoneRef<'_>> {
    let t = t.trim();
    match t {
        "{picture}" => return Some(LoneRef::Picture("")),
        "{result}" => return Some(LoneRef::Result),
        _ => {}
    }
    let (id, key) = t.strip_prefix('{')?.strip_suffix('}')?.split_once('.').filter(|(id, _)| text::is_step_id(id))?;
    match key {
        "picture" => Some(LoneRef::Picture(id)),
        "file" => Some(LoneRef::File(id)),
        "answer" => Some(LoneRef::Answer(id)),
        _ => None,
    }
}

// A picture Jev's limits can't hold: it has none (Shot::jpeg empty, a thin window's or a model's), or one for other models,
// a dragged region's of its area's shape (screen::region_of)
fn too_thin(jpeg: &[u8], area: Option<[i32; 4]>) -> bool {
    jpeg.is_empty() || area.is_some_and(|[l, t, r, b]| pure::shot_size((r - l) as u32, (b - t) as u32).is_none())
}

// A step that reads a Screenshot's picture alone, so at its own size (screenshot_step)
fn takes_own_size(s: &Value) -> bool {
    let t = match s["type"].as_str() {
        Some("copy" | "paste" | "savefile") => &s["text"],
        Some("convert") => &s["files"],
        _ => return false,
    };
    matches!(lone_ref(&field(t)), Some(LoneRef::Picture(_)))
}

// What a template that is one reference alone stands for (Exec::lone)
enum Held {
    Picture { png: Option<Vec<u8>>, jpeg: Vec<u8>, made: bool, converted: bool }, // made: a model's, not a Screenshot's; converted: a Convert images'
    File(Arc<generate::MadeFile>, String),                                        // a model's sound, video or other file, and its type
    Would(&'static str),                                                          // Try it: what that step would have made
    Missing(String),                                                              // the status pill's text: its step didn't run
}

impl Held {
    // Try it's word for it, also for a step that didn't run: Try it doesn't drag a region
    fn what(&self) -> &'static str {
        match self {
            Held::Would(what) => what,
            Held::File(_, mime) if mime.starts_with("video/") => "a video",
            Held::File(_, mime) if mime.starts_with("audio/") => "a sound",
            Held::File(..) => "a file",
            _ => "a picture",
        }
    }

    // As it goes on the clipboard or into a file; a File goes as itself, and its callers say so first
    fn into_png(self) -> Result<Vec<u8>, String> {
        match self {
            Held::Picture { png: Some(png), .. } => Ok(png),
            Held::Picture { png: None, jpeg, .. } => screen::to_png(&jpeg),
            Held::File(..) => Err("It isn't a picture".into()),
            Held::Would(what) => Err(what.to_string()),
            Held::Missing(why) => Err(why),
        }
    }

    // As a chat panel shows it
    fn into_output(self) -> Result<model::Output, String> {
        if let Held::File(file, mime) = self {
            return Ok(model::Output { mime, bytes: Vec::new(), file: Some(file) });
        }
        self.into_png().map(|bytes| model::Output { mime: "image/png".into(), bytes, file: None })
    }

    // The extension Save as a file gives it
    fn saving(&self) -> text::Saving {
        match self {
            Held::File(_, mime) => text::Saving::Made(generate::ext_of(mime)),
            Held::Would("a video") => text::Saving::Made("mp4"),
            Held::Would("a sound") => text::Saving::Made("mp3"),
            _ => text::Saving::Picture,
        }
    }
}

// An Ask AI step that shows its answer in the chat panel (`panel`, once the answer step): a writing one; a deciding
// one ignores `panel`
pub fn shows_answer(st: &Value) -> bool {
    st["type"] == "ai" && truthy(&st["panel"]) && text::questions(st).is_none()
}

// A pill with such a step (lanes included): its prompt bar becomes the waiting chat panel
pub fn pill_shows_answer(pill: &Value) -> bool {
    pill_steps(pill).into_iter().any(shows_answer)
}

// An Ask AI step that answers before the AI does (`quick`, Answer it's): when it can't answer, the pill goes on to the AI
fn quick(st: &Value) -> bool {
    text::questions(st).is_some() && st["quick"] == true
}

// A Find question answered on this PC ("by": "text"): its text found in the picture by Windows' OCR, not by Jev
fn by_text(q: &Value) -> bool {
    q["kind"] == "find" && q["by"] == "text"
}

// An If that reads only step `id`'s answers (every condition's source is one of its fields): a quick one that didn't ask
// hands over past it (run_steps), whatever that If's own no end, as Answer it went on to the AI
fn reads_only(st: &Value, id: &str) -> bool {
    st["type"] == "if" && text::conditions(st).1.iter().all(|c| text::source_of(c).split_once('.').is_some_and(|(s, _)| s == id))
}

// A step that may also end the pill on purpose (a Stop; an if, ask or deciding ai through a Stop in its lane; files; a
// folder's ring, bookmarks' or clipboard history's ring): its false is no failure, only what it marks with Exec::fail
fn stops_on_purpose(step: &Value) -> bool {
    let kind = field(&step["type"]);
    matches!(kind.as_str(), "stop" | "if" | "files" | "ring" | "ask" | "bookmarks" | "clipboard") || (kind == "ai" && text::questions(step).is_some())
}

// The welcome practice (ctx.mimic, N93): the step types that run for real, as they touch nothing outside Rondell; ai, open
// and run are mimicked (Exec::mimic_step), every other step does nothing
fn mimic_runs(kind: &str) -> bool {
    matches!(kind, "paste" | "ring" | "if" | "stop" | "set" | "transform" | "wait" | "notify" | "ask")
}

// A mimicked ai step's answer: the pill's own canned one, else any other's ('*')
fn canned(mimic: &Value, pill: &str) -> String {
    mimic[pill].as_str().or(mimic["*"].as_str()).unwrap_or("").to_string()
}

// Its prompt bar is the Find files bar (the ring item's `find`: it searches as you type, Enter opens a file): its first
// step finds files for what you type. A files step after other steps (an AI that picks the words) runs from the
// normal bar, and opens the find bar on its query when it gets there.
pub fn pill_finds_as_typed(pill: &Value) -> bool {
    !brand::LIGHT && pill["steps"].as_array().and_then(|s| s.first()).is_some_and(|s| s["type"] == "files" && field(&s["query"]).trim_matches(WS).is_empty())
}

// A step this build can't run: Rondell Light has no file search
pub fn step_missing(step: &Value) -> bool {
    brand::LIGHT && step["type"] == "files"
}

// A pill made only of such steps: no ring shows it (rings::pill_shown)
pub fn pill_missing(pill: &Value) -> bool {
    pill["steps"].as_array().is_some_and(|s| !s.is_empty() && s.iter().all(step_missing))
}

// An ai step sends the selected files: the ring item's `files`
pub fn pill_attaches_selection(pill: &Value) -> bool {
    pill_steps(pill).iter().any(|s| s["type"] == "ai" && truthy(&s["files"]))
}

// A pill that would send the copied files (an ai step's `files`) without a prompt bar showing them asks
// first: "Send 3 files to Anthropic?" for the status pill. None: nothing to ask (no files, its "Don't ask"
// `dontAskFiles` is on, or only local models get them).
pub fn files_question(settings: &Value, pill: &Value, files: usize) -> Option<String> {
    if files == 0 || pill["dontAskFiles"] == true {
        return None;
    }
    let mut to: Vec<&str> = Vec::new();
    for st in pill_steps(pill).into_iter().filter(|s| s["type"] == "ai" && truthy(&s["files"])) {
        let Some(preset) = model::preset(settings, &field(&st["model"])) else { continue };
        let name = match provider::provider_of(&preset) {
            p if provider::is_local(p) => continue,
            "google" => "Google",
            "openai" => "OpenAI",
            // The program is on this PC, its models aren't
            "antigravity" => "Google",
            p => provider::compat(p).map_or("Anthropic", |c| c.name),
        };
        if !to.contains(&name) {
            to.push(name);
        }
    }
    let (last, rest) = to.split_last()?;
    let to = if rest.is_empty() { last.to_string() } else { format!("{} and {last}", rest.join(", ")) };
    Some(format!("Send {files} file{} to {to}?", if files == 1 { "" } else { "s" }))
}

// What the model of the pill's first writing ai step can read: the ring item's `accept`; null: no such
// step or model, nothing can be attached
pub fn pill_attach(settings: &Value, pill: &Value) -> Value {
    let step = pill_steps(pill).into_iter().find(|s| s["type"] == "ai" && text::questions(s).is_none());
    step.and_then(|s| model::preset(settings, &field(&s["model"]))).map_or(Value::Null, |p| model::model_attach(&p))
}

// A prompt pill whose quick Ask AI (Answer it: store::answer_it) comes before its chat panel Ask AI: the bar stays open
// while Jev answers (the ring item's `jev`), and the answer shows in it
pub fn pill_jev_bar(pill: &Value) -> bool {
    if pill["input"] != "prompt" {
        return false;
    }
    let mut seen = false;
    for st in pill_steps(pill) {
        if shows_answer(st) {
            return seen;
        }
        seen = seen || quick(st);
    }
    false
}

// Its prompt bar may send what's typed into a recent conversation (the ring item's `route`, with nothing selected): a
// chat panel Ask AI follows up recent answers (`continue`). A Jev bar's too: a prompt sent into a conversation skips
// Jev, a new one asks Jev first.
pub fn pill_continues(pill: &Value) -> bool {
    pill["input"] == "prompt" && pill_steps(pill).into_iter().any(|s| shows_answer(s) && truthy(&s["continue"]))
}

pub fn any_continues(settings: &Value) -> bool {
    pills(settings).any(pill_continues)
}

// The app's host window, which owns what steps put on the clipboard (set by Core::run_pill on the UI thread)
static HOST: AtomicIsize = AtomicIsize::new(0);

pub(super) fn set_host(h: isize) {
    HOST.store(h, Ordering::Relaxed);
}

pub(super) fn host() -> isize {
    HOST.load(Ordering::Relaxed)
}

// The pill a prompt bar holds while it shows Jev's answer: Enter (jev_go) runs the rest of its steps;
// a newer question, the bar closing or the run's cancel drops it
struct Pending {
    wake: CancelToken,
    go: Arc<AtomicBool>,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
const PARK_MAX: Duration = Duration::from_secs(30 * 60);
// Find on screen waits this long for the status pill to fade (180 ms) before the screen is copied
const SHOT_WAIT: Duration = Duration::from_millis(300);

// Try it's Screenshot: the Settings window is cloaked while the screen is copied (it keeps the focus and its taskbar
// button), and comes back however the step ends, a panic included
struct SettingsAway;

impl SettingsAway {
    fn new() -> Self {
        send(CoreMsg::Command(json!({"cmd": "cloak-settings", "on": true})));
        SettingsAway
    }
}

impl Drop for SettingsAway {
    fn drop(&mut self) {
        send(CoreMsg::Command(json!({"cmd": "cloak-settings", "on": false})));
    }
}

// While it lives a late run's busy pill stays off the screen (App::late_pill): its 700 ms timer and the tick that brings it
// back would otherwise put it there after the step hid it, into the copy. Ends however the step ends.
struct LateHold;

impl LateHold {
    fn new() -> Self {
        emit(json!({"cmd": "late-hold", "on": true}), false);
        LateHold
    }
}

impl Drop for LateHold {
    fn drop(&mut self) {
        emit(json!({"cmd": "late-hold", "on": false}), false);
    }
}

fn pending() -> std::sync::MutexGuard<'static, Option<Pending>> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner())
}

// An Ask me step waiting for its pick: the ask's number and the channel its worker waits on. One at a time: a newer ask's
// ring takes the older one's place on screen, so the older gets no pick.
struct Asking {
    id: u64,
    tx: mpsc::Sender<Option<usize>>,
}

static ASKING: Mutex<Option<Asking>> = Mutex::new(None);
static ASK_N: AtomicU64 = AtomicU64::new(0);
// How long an Ask me ring waits for a pick
const ASK_WAIT: Duration = Duration::from_secs(60);
// An Ask me ring's id (":ask:7") and its pills' (":ask:7:0"); no ring or pill id has a colon, so a pick never runs a pill
pub const ASK: &str = ":ask:";

fn asking() -> MutexGuard<'static, Option<Asking>> {
    ASKING.lock().unwrap_or_else(|e| e.into_inner())
}

// From the UI thread: a pick in an Ask me ring (Some: the choice's place) or the ring gone without one (None)
pub fn ask_answer(id: u64, pick: Option<usize>) {
    if let Some(a) = asking().take_if(|a| a.id == id) {
        let _ = a.tx.send(pick);
    }
}

// An Input step's Type it waiting for its bar's text: (its ask, where the text goes)
static TYPING: Mutex<Option<(u64, mpsc::Sender<Option<String>>)>> = Mutex::new(None);
// How long a Type it bar waits for its text
const TYPE_WAIT: Duration = Duration::from_secs(300);

// From the UI thread: a Type it bar's text (None: it closed without one)
pub fn ask_typed(id: u64, text: Option<String>) {
    if let Some((_, tx)) = TYPING.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(a, _)| *a == id) {
        let _ = tx.send(text);
    }
}

// An Ask me ring's pill: (the ask, the choice's place); None: any other pill
pub fn ask_pick(item: &str) -> Option<(u64, usize)> {
    let (ask, i) = item.strip_prefix(ASK)?.split_once(':')?;
    Some((ask.parse().ok()?, i.parse().ok()?))
}

// The screen picker waiting for a pick (picker.rs): a region for Screenshot, a pixel for Pick a color. One at a time, as
// an Ask me ring is.
struct Picking {
    id: u64,
    tx: mpsc::Sender<Option<crate::picker::Picked>>,
}

static PICKING: Mutex<Option<Picking>> = Mutex::new(None);
static PICK_N: AtomicU64 = AtomicU64::new(0);
// How long the picker waits for a pick
const PICK_WAIT: Duration = Duration::from_secs(120);
// A picture of a shape Jev's limits can't hold, for Jev to answer about (too_thin)
const THIN: &str = "Ask AI: too narrow for Jev. Drag a less narrow area";
// An ai step before any provider is set up: the stock steps name presets that adding one creates
const NO_PROVIDER: &str = "Add an AI provider in Settings";

fn picking() -> MutexGuard<'static, Option<Picking>> {
    PICKING.lock().unwrap_or_else(|e| e.into_inner())
}

// From the UI thread: what the picker `id` picked (None: cancelled)
pub fn pick_answer(id: u64, picked: Option<crate::picker::Picked>) {
    if let Some(p) = picking().take_if(|p| p.id == id) {
        let _ = p.tx.send(picked);
    }
}

// Rename files' undo, one level and in memory: the (old, new) pairs of the last rename any Rename files step made
static LAST_RENAME: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());

fn last_rename() -> MutexGuard<'static, Vec<(PathBuf, PathBuf)>> {
    LAST_RENAME.lock().unwrap_or_else(|e| e.into_inner())
}

// Enter on Jev's answer in the prompt bar: the rest of the waiting pill runs
pub fn jev_go() {
    if let Some(p) = pending().take() {
        p.go.store(true, Ordering::Release);
        p.wake.cancel();
    }
}

// The bar closed (or a newer question came): Enter on the older answer doesn't count
pub fn drop_pending() {
    if let Some(p) = pending().take() {
        p.wake.cancel();
    }
}

fn first(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// A chat panel Ask AI's wait for its turn's answer (answers::answer_step), the run's cancel checked between waits. None:
// the run was stopped, or the turn ended without an answer (nothing in it, or its worker gone)
fn answer_text(done: &mpsc::Receiver<answers::Answered>, cancel: &CancelToken) -> Option<answers::Answered> {
    while !cancel.is_cancelled() {
        match done.recv_timeout(Duration::from_millis(200)) {
            Ok(a) => return Some(a).filter(|a| !a.text.is_empty() || !a.made.is_empty()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

const UNSET: u64 = u64::MAX; // a trace line whose time isn't known yet

// {result} = the newest text an earlier step gave: the steps whose text is "the result" and its field (settings/base.js
// keeps the same list for the editor, N33). Not Set a value (its value is {name}) nor an Ask me yes/no (a branch, like If)
const RESULT_FIELD: &[(&str, &str)] =
    &[("ai", "answer"), ("transform", "text"), ("readfile", "text"), ("ask", "choice"), ("ask", "text"), ("readtext", "text"), ("pickcolor", "hex")];

// The fields that are a path the step itself made, which Read a file and Append take whole (text::read_path), by step
// type: a field's name alone isn't enough (an API call gives a `path` from a web reply)
const TRUSTED_PATHS: &[(&str, &str)] = &[("savefile", "path")];

// A dial's level: the field of its On scroll lane's last step that is one (base.js LEVEL_FIELD keeps the same list, N33)
const LEVEL_FIELD: &[(&str, &str)] = &[("media", "level"), ("system", "brightness")];

// An API call's wait for its reply, and the largest 2xx reply it takes
const API_WAIT: Duration = Duration::from_secs(30);
const API_MAX: usize = 2 * 1024 * 1024;

// Ok(false): the pill ends here (a stop, a failure); Err: a step broke off
type Flow = Result<bool, String>;

// One pill run
struct Exec {
    ctx: StepCtx,
    hud: String,          // the last status text a step showed ("" or "…...": cleared when the pill ends)
    answered: bool,       // a chat panel Ask AI handed the prompt bar to the answer panel
    jev_bar: bool,        // the prompt bar waits for a Jev step's answer (pill_jev_bar)
    waiting: bool,        // the bar shows Jev's answer; Enter goes on
    in_bar: bool,         // a Show a message showed in that bar (notify_step): a Stop waits there for Enter (stop_step)
    stop_later: bool,     // a Stop comes later in the running step list (run_steps): only then a message takes that bar
    entry: Option<usize>, // Try it: the running step's trace line
    entry_start: Instant,
    lane: Vec<Value>,                     // Try it: the running lane's place in pill.steps (empty: the pill's own steps)
    up_to: Option<Vec<Value>>,            // Try it: the path of the step the run ends after (None: the whole pill)
    after: Vec<CoreMsg>,                  // what opens once the pill has cleared its status pill (a folder ring)
    boxed: bool,                          // the step just run drew a Render element: a Pick one right after it holds the box (ask_step)
    shot_id: Option<String>,              // the id of the Screenshot step that took ctx.shot (Find on screen's `of`)
    shots: HashMap<String, [i32; 4]>,     // each Screenshot's area by its step's id (Render element's `of`)
    shot_jpegs: HashMap<String, Vec<u8>>, // and its picture (an Ask AI step's {sN.picture})
    shot_bmps: HashMap<String, Vec<u8>>,  // and its pixels at their own size, kept when the pill finds text or copies it (Shot::bmp)
    shot_order: Vec<String>,              // the Screenshots' ids as they ran: a generating model gets them all, in order (step_shots)
    made: HashSet<String>,                // the ai steps whose picture is in shot_jpegs and shot_bmps (never shots or ctx.shot: T21)
    made_files: HashMap<String, (Arc<generate::MadeFile>, String)>, // the ai steps' other outputs, and their types; they go with the run (Drop)
    last_made: Option<String>,            // the step {result} stands for when it's alone: the last to make something, unless a text came since
    result_of: String,                    // the step whose text {result} is
    only_wrote: HashSet<String>,          // the steps on a model that makes things which answered in words: that text names no files (convert_step)
    would: HashMap<String, &'static str>, // Try it: the steps that would have made something, and what
    kept: Option<PathBuf>,                // where Set a value keeps values between runs (start_values; None: nowhere, a test's run)
    paths: HashSet<String>,               // the {sN.field}s that are a path a step made (TRUSTED_PATHS): a path field takes them whole
    passed: Option<(String, bool)>,       // a quick Ask AI that didn't ask: its id, and whether its If's no lane runs (a follow-up)
    failed: bool,                         // a step failed or broke off (as Try it marks one): the run ends with the error sound (end_sound)
    // the pill ended on purpose without its work done (an Ask me dismissed, a Type it bar closed, a chat panel turn with no
    // answer, a hand-off to a ring or the Find files bar): no end sound
    quiet: bool,
}

// The commands a test's runs on this thread gave the UI, sent or not (a dry run sends none)
#[cfg(test)]
thread_local! {
    static COMMANDS: std::cell::RefCell<Vec<Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

// A command for the UI; a dry run's is only recorded (tests)
fn emit(v: Value, dry: bool) {
    #[cfg(test)]
    COMMANDS.with(|c| c.borrow_mut().push(v.clone()));
    if !dry {
        send(CoreMsg::Command(v));
    }
}

// An ai step's busy pill: the pill's label (else "Thinking"); a built-in model whose server isn't up yet loads first
// (seconds): "Loading model" until it has, then the label
fn busy_texts(cold: bool, label: &str) -> (String, Option<String>) {
    let busy = format!("{}...", if label.is_empty() { "Thinking" } else { label });
    if cold {
        ("Loading model...".into(), Some(busy))
    } else {
        (busy, None)
    }
}

// A generating step's busy pill as its minutes go: "Gen Edit 1:20..."
fn busy_elapsed(label: &str, secs: u64) -> String {
    format!("{} {}:{:02}...", if label.is_empty() { "Thinking" } else { label }, secs / 60, secs % 60)
}

// How a Paste went, as the status pill says it
fn paste_status(pasted: Result<(), String>) -> (String, u64) {
    match pasted {
        Ok(()) => ("Done".to_string(), 1100),
        Err(e) if e == capture::BUSY => (e, 3000),
        Err(_) => ("Copied to Clipboard".into(), 1100),
    }
}

// On the run's worker thread. Its failures show on the HUD as the pill goes; Err is left for a run
// that couldn't start.
pub fn run_pill(mut ctx: StepCtx) -> Result<(), String> {
    builtins(&mut ctx);
    let link = text::selection_link(ctx.vars.get("selection").map_or("", String::as_str));
    ctx.vars.insert("link".into(), link);
    // A prompt sent into a recent conversation: the bar has already become the answer panel
    let jev_bar = ctx.bar.is_some() && ctx.cont.is_none() && pill_jev_bar(&ctx.pill);
    let steps = ctx.pill["steps"].as_array().cloned().unwrap_or_default();
    // the practice keeps no value between runs (N93: no file written)
    let kept = Some(paths::kept_file()).filter(|_| ctx.mimic.is_none());
    let mut x = Exec::new(ctx, jev_bar);
    x.start_values(kept);
    x.finish(&steps, 1);
    for m in x.after.drain(..) {
        send(m);
    }
    Ok(())
}

// A dial (`dial`: {notch}; docs/rings-and-pills.md): the points one notch turns it, 1-100 (store.rs dial,
// default 5); None: not a dial
pub fn dial_notch(pill: &Value) -> Option<f64> {
    pill["dial"].is_object().then(|| pill["dial"]["notch"].as_f64().unwrap_or(5.0).clamp(1.0, 100.0))
}

// A dial's steps (its On scroll lane), on its worker: {scroll} is the notches turned × its notch. No status pill or overlay
// (`dial`). The level its last step gives (LEVEL_FIELD), 0-100; None: none (that step gives none, or it failed). At 0 (the
// ring just opened, or notches that came to nothing) nothing else runs: only that last step, made a read (dial_read)
pub fn run_dial(mut ctx: StepCtx, scroll: f64) -> Option<f64> {
    builtins(&mut ctx);
    ctx.dial = true;
    ctx.vars.insert("scroll".into(), pure::plain_number(scroll));
    let mut steps = ctx.pill["steps"].as_array().cloned().unwrap_or_default();
    if scroll == 0.0 {
        steps = vec![dial_read(steps.last()?)?];
    }
    let kept = Some(paths::kept_file()).filter(|_| ctx.mimic.is_none()); // as run_pill's
    let mut x = Exec::new(ctx, false);
    x.start_values(kept);
    let _ = x.run_steps(&steps, 1);
    let last = steps.last()?;
    let (_, key) = LEVEL_FIELD.iter().find(|(t, _)| last["type"] == *t)?;
    let v: f64 = x.ctx.vars.get(&format!("{}.{key}", field(&last["id"])))?.parse().ok()?;
    Some(v.clamp(0.0, 100.0))
}

// A dial's last step as a read of its level that changes nothing: a volume one changes by 0 (mute never toggles), a
// brightness one goes up by 0 on its screens; None: it reads no level
fn dial_read(last: &Value) -> Option<Value> {
    let mut read = last.clone();
    match last["type"].as_str()? {
        "media" if matches!(last["action"].as_str(), Some("volup" | "voldown" | "mute" | "volume")) => {
            read["action"] = "volume".into();
            read["amount"] = 0.into();
        }
        "system" if last["action"] == "brightness" => {
            read["change"] = "up".into();
            read["amount"] = 0.into();
        }
        _ => return None,
    }
    Some(read)
}

// The press's files for a step that attaches them. Only folders copied: an error, never a model call with nothing
// attached (a folder opens the files ring, but no step reads one)
pub fn press_files(press: &Press) -> Result<Vec<std::path::PathBuf>, String> {
    if press.files.is_empty() && !press.folders.is_empty() {
        return Err("A folder can't be attached".into());
    }
    Ok(press.files.clone())
}

// The built-ins a run's templates read besides selection, prompt, clipboard and link (docs/data-flow.md):
// {date}, {time} (HH:MM), {uuid} (a new one per run), {files} (the selected files' paths, one per line: the prompt
// bar's when it has them, as an ai step sends them) and {app} (the app that was in front)
fn builtins(ctx: &mut StepCtx) {
    let (date, time) = launch::today();
    let files = if ctx.bar.is_some() { &ctx.files } else { &ctx.press.files };
    let files = files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>().join("\n");
    let app = launch::app_name(&ctx.press);
    for (k, v) in [("date", date), ("time", time), ("uuid", pure::uuid_v4(&builtin::random_hex(16).unwrap_or_default())), ("files", files), ("app", app)] {
        ctx.vars.insert(k.into(), v);
    }
}

impl Exec {
    fn new(ctx: StepCtx, jev_bar: bool) -> Self {
        Exec {
            ctx,
            hud: String::new(),
            answered: false,
            jev_bar,
            waiting: false,
            in_bar: false,
            stop_later: false,
            entry: None,
            entry_start: Instant::now(),
            lane: Vec::new(),
            up_to: None,
            after: Vec::new(),
            boxed: false,
            shot_id: None,
            shots: HashMap::new(),
            shot_jpegs: HashMap::new(),
            shot_bmps: HashMap::new(),
            shot_order: Vec::new(),
            made: HashSet::new(),
            made_files: HashMap::new(),
            last_made: None,
            result_of: String::new(),
            only_wrote: HashSet::new(),
            would: HashMap::new(),
            kept: None,
            paths: HashSet::new(),
            passed: None,
            failed: false,
            quiet: false,
        }
    }

    // Every id a Set a value step of the pill uses (text::set_name) is {id} from the start (empty, so a test before it
    // reads "", not "{id}"), and the values kept from earlier runs (in `file`, by id) fill theirs; a built-in is never one
    fn start_values(&mut self, file: Option<PathBuf>) {
        let ids: Vec<String> =
            pill_steps(&self.ctx.pill).iter().filter(|s| s["type"] == "set").filter_map(|s| text::set_name(&field(&s["name"])).ok()).collect();
        for id in ids {
            self.ctx.vars.entry(id).or_default();
        }
        for (id, value) in file.as_deref().map(kept::load).into_iter().flatten().filter(|(n, _)| text::set_name(n).is_ok_and(|id| id == *n)) {
            self.ctx.vars.insert(id, value);
        }
        self.kept = file;
    }

    // The name as typed of the Set a value step whose id this is ("Email subject" for email_subject), for Try it's lines
    fn set_named(&self, id: &str) -> Option<String> {
        pill_steps(&self.ctx.pill)
            .iter()
            .filter(|s| s["type"] == "set")
            .map(|s| field(&s["name"]).trim().to_string())
            .find(|n| text::set_name(n).is_ok_and(|x| x == id))
    }

    fn var(&self, name: &str) -> String {
        self.ctx.vars.get(name).cloned().unwrap_or_default()
    }

    // A text field as a template, its default when empty
    fn text(&self, step: &Value, name: &str, default: &str) -> String {
        let t = field(&step[name]);
        text::expand_vars(if t.is_empty() { default } else { &t }, &self.ctx.vars, false)
    }

    // A number field's value as saved (docs/data-flow.md, "Numbers from data"): a number, a text one as written, or
    // a value from data ("{prompt}", "{s2.text}") filled in, read as its first number (pure::first_number). Ok(None): none
    // given (missing, empty, or text with no number: the field's default); Err: data with no number in it
    fn num_of(&self, v: &Value) -> Result<Option<f64>, ()> {
        match v {
            Value::Number(n) => Ok(n.as_f64()),
            Value::String(s) if s.contains('{') => pure::first_number(&text::expand_vars(s, &self.ctx.vars, false)).map(Some).ok_or(()),
            Value::String(s) => Ok(pure::first_number(s)),
            _ => Ok(None),
        }
    }

    // A number field (num_of) kept within min-max, `def` when none is given; data's number is in the field's own unit, × `per`
    // in the saved one's (Wait's seconds as ms). None: data with no number: the status pill names the field, the step stops.
    fn number(&mut self, step: &Value, key: &str, (who, label): (&str, &str), (min, max): (f64, f64), def: f64, per: f64) -> Option<f64> {
        let data = step[key].as_str().is_some_and(|s| s.contains('{'));
        match self.num_of(&step[key]) {
            Ok(n) => Some(n.map_or(def, |n| if data { n * per } else { n }).clamp(min, max)),
            Err(()) => {
                self.step_hud(&format!("{who}: no number for {label}"), 3000);
                None
            }
        }
    }

    fn command(&self, v: Value) {
        emit(v, self.ctx.dry);
    }

    // with its pill: the status pill keeps a pill's named look only for that pill's notices (app.rs status_for)
    fn show_hud(&self, text: &str, ms: u64) {
        if !self.ctx.dial {
            self.command(json!({"cmd": "hud", "text": text, "ms": ms, "pill": self.ctx.pill["id"]}));
        }
    }

    // A step that couldn't act (no player, no screen) in a dial's turn: the status pill says why, which a dial's run
    // otherwise never shows (its pill shows the level); a dial's read as its ring opens says nothing
    fn miss_hud(&self, text: &str, ms: u64) {
        if self.ctx.dial && self.var("scroll").parse::<f64>().is_ok_and(|s| s != 0.0) {
            self.command(json!({"cmd": "hud", "text": text, "ms": ms, "pill": self.ctx.pill["id"]}));
        }
    }

    // A dry run shows nothing: the message goes in the step's trace line instead (not the busy ones, "…...")
    fn step_hud(&mut self, text: &str, ms: u64) {
        self.hud = text.to_string();
        if !self.ctx.dry {
            self.show_hud(text, ms);
        } else if !text.ends_with("...") {
            self.note(text);
        }
    }

    // Try it: adds text to the running step's trace line
    fn note(&mut self, text: &str) {
        let Some(e) = self.entry.filter(|_| self.ctx.dry && !text.is_empty()) else { return };
        let line = &mut self.ctx.trace[e].text;
        if !line.is_empty() {
            line.push_str(" · ");
        }
        line.push_str(text);
    }

    // The running step failed (one that may also stop on purpose: if, jev, ring): Try it's line shows it, a run ends with
    // the error sound
    fn fail(&mut self) {
        self.failed = true;
        if let Some(e) = self.entry.filter(|_| self.ctx.dry) {
            self.ctx.trace[e].ok = false;
        }
    }

    // What the running step gave (docs/data-flow.md), `fields` an object: each field is {id.field} for the
    // steps after it (as text, numbers written plainly; a picture only goes to Try it), and Try it's trace line gets
    // them as its `out` (step_out; `of`: the Screenshot a box is in). Never logged: they can be the selection or the screen.
    fn give(&mut self, step: &Value, fields: Value, of: Option<Value>) {
        let id = field(&step["id"]);
        for (k, v) in fields.as_object().into_iter().flatten().filter(|_| !id.is_empty()) {
            let text = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.as_i64().map_or_else(|| pure::plain_number(n.as_f64().unwrap_or(0.0)), |i| i.to_string()),
                _ => continue,
            };
            if TRUSTED_PATHS.iter().any(|(t, f)| step["type"] == *t && k == f) {
                self.paths.insert(format!("{id}.{k}"));
            }
            self.ctx.vars.insert(format!("{id}.{k}"), text);
        }
        // also without an id: saved pills' {result} predates ids
        let branch = step["type"] == "ask" && step["mode"] == "yesno";
        if let Some(text) = RESULT_FIELD.iter().filter(|(t, _)| step["type"] == *t && !branch).find_map(|(_, f)| fields[*f].as_str()) {
            self.ctx.vars.insert("result".into(), text.to_string());
            self.last_made = None;
            self.result_of.clone_from(&id);
        }
        if let Some(e) = self.entry.filter(|_| self.ctx.dry) {
            self.ctx.trace[e].out = Some(step_out(&id, of, fields));
        }
    }

    // Runs steps of the pill (all of them, or the rest after Jev's answer in the prompt bar) and cleans up after them
    fn finish(&mut self, steps: &[Value], depth: u32) {
        if let Err(e) = self.run_steps(steps, depth) {
            // a step that broke off must not leave the busy pill or a waiting answer panel behind
            self.answered = false;
            self.waiting = false;
            self.failed = true;
            self.step_hud(&format!("Error: {}", first(&e, 60)), 3000);
        }
        if self.waiting {
            return;
        }
        // a prompt bar turns into the waiting answer panel when the pill has a chat panel Ask AI (or waits for Jev):
        // close it if a branch never got there (never a bar or panel left spinning)
        if !self.answered && self.ctx.bar.is_some() && (self.jev_bar || pill_shows_answer(&self.ctx.pill)) {
            self.command(json!({"cmd": "cancel-search"}));
        }
        // the chosen pill became a busy status pill: cleared unless a step left a message there
        if self.hud.is_empty() || self.hud.ends_with("...") {
            self.show_hud("", 1100);
        }
        self.end_sound();
    }

    // The run's end sound (settings sounds, sound.rs)
    fn end_sound(&self) {
        if let Some(s) = self.end_name().and_then(|name| crate::sound::event(&self.ctx.settings["sounds"], name, None)) {
            crate::sound::play(s);
        }
    }

    // None for a run stopped (Escape, its bar closed) or one that ended without its work (quiet), else error after a
    // failure (its notice shows now) or done
    fn end_name(&self) -> Option<&'static str> {
        if self.ctx.cancel.is_cancelled() || self.quiet {
            None
        } else {
            Some(if self.failed { "error" } else { "done" })
        }
    }

    fn run_steps(&mut self, steps: &[Value], depth: u32) -> Flow {
        let mut past: Option<bool> = None; // the If a quick Ask AI that didn't ask hands over past: whether its no lane runs
        for (i, step) in steps.iter().enumerate() {
            if self.ctx.cancel.is_cancelled() {
                return Ok(false);
            }
            self.stop_later = steps[i + 1..].iter().any(|s| s["type"] == "stop");
            let ok = match past.take() {
                Some(lane) => {
                    !lane || {
                        // a Stop in that lane (a migrated "not sure → stop") ends nothing here: the pill goes on past the If
                        let mut by = step.clone();
                        if let Some(l) = by.get_mut("noSteps").and_then(Value::as_array_mut) {
                            l.retain(|s| s["type"] != "stop");
                        }
                        self.run_lane(&by, "no", depth)?
                    }
                }
                None if self.ctx.dry => self.dry_step(step, depth, i),
                None => {
                    let ok = self.run_step(step, depth)?;
                    self.failed |= !ok && !self.quiet && !stops_on_purpose(step);
                    ok
                }
            };
            past = self.passed.take().filter(|(id, _)| steps.get(i + 1).is_some_and(|n| reads_only(n, id))).map(|(_, lane)| lane);
            if !ok {
                return Ok(false);
            }
            // Try it up to a step: it, or the lane step on its path, is the last to run
            let n = self.lane.len();
            if self.up_to.as_ref().is_some_and(|to| to.len() > n && to[..n] == self.lane[..] && to[n] == i) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Try it: one step and its trace line {step, text, ok, ms, path, out}, pushed before the step runs so a lane's lines
    // come after its step's. False: it failed, except stop, if, files, ring, ask and a deciding ai, which also stop on purpose
    // (an if, ask or ai through a Stop in its lane). Past the deadline, or a step that breaks off, ends the run with an error.
    fn dry_step(&mut self, step: &Value, depth: u32, index: usize) -> bool {
        let kind = field(&step["type"]);
        let path = self.lane.iter().cloned().chain([Value::from(index)]).collect();
        self.ctx.trace.push(TraceEntry { step: kind, text: String::new(), ok: true, ms: UNSET, path, out: None });
        let me = self.ctx.trace.len() - 1;
        let outer = (self.entry, self.entry_start);
        self.entry = Some(me);
        self.entry_start = Instant::now();
        let past = self.ctx.deadline.is_some_and(|d| Instant::now() > d);
        let r = if past { Err("Timed out".to_string()) } else { self.run_step(step, depth) };
        let ok = match r {
            Ok(ok) => {
                if !ok && !stops_on_purpose(step) {
                    self.ctx.trace[me].ok = false;
                }
                ok
            }
            Err(e) => {
                self.entry = Some(me);
                self.ctx.trace[me].ok = false;
                self.note(&if e == "Timed out" { e.clone() } else { format!("Error: {e}") });
                self.ctx.error = e;
                false
            }
        };
        if self.ctx.trace[me].ms == UNSET {
            self.ctx.trace[me].ms = self.entry_start.elapsed().as_millis() as u64;
        }
        (self.entry, self.entry_start) = outer;
        ok
    }

    // An if / ask / Ask AI step's lane for an answer (side "yes" / "no"), with the pill's vars, so {result} flows in and out.
    // Lanes below the 3rd level are ignored, as Settings drops them.
    fn run_lane(&mut self, step: &Value, side: &str, depth: u32) -> Flow {
        let Some(side) = self.lane_side(side) else { return Ok(true) };
        let lane = step[format!("{side}Steps")].as_array().cloned().unwrap_or_default();
        if depth >= 3 || lane.is_empty() {
            return Ok(true);
        }
        if let Some(e) = self.entry.filter(|_| self.ctx.dry) {
            if self.ctx.trace[e].ms == UNSET {
                // the step's own time, without its lane's
                self.ctx.trace[e].ms = self.entry_start.elapsed().as_millis() as u64;
            }
        }
        // Try it: the lane's steps are at its step's path, then the lane
        let Some(e) = self.entry.filter(|_| self.ctx.dry) else { return self.run_steps(&lane, depth + 1) };
        let at = self.ctx.trace[e].path.iter().cloned().chain([Value::from(format!("{side}Steps"))]).collect();
        let outer = std::mem::replace(&mut self.lane, at);
        let r = self.run_steps(&lane, depth + 1);
        self.lane = outer;
        r
    }

    // The lane that runs for an answer's side. Try it up to a step: only the lane on its path runs, whatever the step
    // decided, so the target is reached; None when the path doesn't go through this step's lanes.
    fn lane_side(&self, side: &str) -> Option<String> {
        let (Some(to), Some(e)) = (&self.up_to, self.entry.filter(|_| self.ctx.dry)) else { return Some(side.to_string()) };
        let at = &self.ctx.trace[e].path;
        let way = to.get(at.len()).filter(|_| to.starts_with(at)).and_then(Value::as_str).and_then(|l| l.strip_suffix("Steps"));
        way.filter(|w| matches!(*w, "yes" | "no")).map(str::to_string)
    }

    // Try it: what ran after a deciding step's answer (`side`), the end of its line: "so the yes actions ran", "so the pill
    // went on", or "but the no actions ran to reach your action" (Try it up to a step in the other lane). A Stop that runs
    // writes its own line.
    fn then_line(&self, step: &Value, side: &str, depth: u32) -> String {
        let steps = |s: &str| format!("the {s} actions");
        let runs = self.lane_side(side);
        if let Some(w) = runs.as_deref().filter(|w| *w != side) {
            return format!("but {} ran to reach your action", steps(w));
        }
        let lane = runs.is_some() && depth < 3 && step[format!("{side}Steps")].as_array().is_some_and(|l| !l.is_empty());
        if lane {
            format!("so {} ran", steps(side))
        } else {
            "so the pill went on".into()
        }
    }

    fn step_model(&mut self, step: &Value) -> Option<Value> {
        let id = field(&step["model"]);
        let preset = model::preset(&self.ctx.settings, &id);
        if preset.is_none() {
            if self.ctx.settings["models"].as_array().is_none_or(|m| m.is_empty()) {
                self.step_hud(NO_PROVIDER, 3000);
            } else if id.is_empty() {
                self.step_hud("No model chosen", 1100);
            } else {
                self.step_hud(&format!("Model not found: {id}"), 1100);
            }
        }
        preset
    }

    // The files an ai step sends: the prompt bar's, else the selected ones if the step asks for them; with the run's
    // Screenshot (step_shot). None (with a message) when the model can't take them.
    fn step_files(&mut self, step: &Value, preset: &Value) -> Option<Vec<std::path::PathBuf>> {
        let shots = self.step_shot(step).map(<[u8]>::len).into_iter().collect();
        self.files_with_shots(step, preset, shots)
    }

    // step_files with Screenshots of these sizes
    fn files_with_shots(&mut self, step: &Value, preset: &Value, shots: Vec<usize>) -> Option<Vec<std::path::PathBuf>> {
        let files = if self.ctx.bar.is_some() {
            self.ctx.files.clone()
        } else if truthy(&step["files"]) {
            match press_files(&self.ctx.press) {
                Ok(f) => f,
                Err(e) => {
                    self.step_hud(&e, 3000);
                    return None;
                }
            }
        } else {
            Vec::new()
        };
        if shots.contains(&0) {
            self.step_hud("Screenshot: its shape can't be sent", 3000);
            return None;
        }
        let shot = (!shots.is_empty()).then(|| shots.iter().sum());
        let problem = model::attach_problem(&files, shot, &model::model_attach(preset));
        if !problem.is_empty() {
            self.step_hud(&problem, 3000);
            return None;
        }
        Some(files)
    }

    // The run's Screenshot as an ai step sends it, its JPEG from memory, never a file (N42); not a chat panel one's, as
    // answers::answer_step sends
    fn step_shot(&self, step: &Value) -> Option<&[u8]> {
        self.ctx.shot.as_ref().filter(|_| step["type"] == "ai" && !shows_answer(step)).map(|s| s.jpeg.as_slice())
    }

    // What a generating model gets instead: every Screenshot so far, in order, as an edit needs the whole and the crop; a
    // model that takes no pictures none, with no error (a Screenshot before a speech model was likely for Read text)
    fn step_shots(&self, makes: &generate::Makes) -> Vec<&[u8]> {
        if !makes.route.generates() || !makes.takes_images {
            return Vec::new();
        }
        self.shot_order.iter().filter_map(|id| self.shot_jpegs.get(id)).map(Vec::as_slice).collect()
    }

    // What this template stands for when it's one reference alone: a Screenshot's picture, or what an ai step made. None:
    // it's text as ever, so {sN.answer} and {result} after a model that writes stay text. who: the status pill's "Copy: ...".
    fn lone(&self, t: &str, who: &str) -> Option<Held> {
        let is_ai = |id: &str| pill_steps(&self.ctx.pill).iter().any(|s| s["id"] == id && s["type"] == "ai");
        let (id, file) = match lone_ref(t)? {
            LoneRef::Picture("") => {
                return Some(match &self.ctx.shot {
                    Some(shot) => Held::Picture { png: shot.bmp.clone(), jpeg: shot.jpeg.clone(), made: false, converted: false },
                    None => Held::Missing(format!("{who}: add a Screenshot action first")),
                });
            }
            LoneRef::Picture(id) => (id.to_string(), false),
            LoneRef::File(id) if self.made_files.contains_key(id) || self.would.contains_key(id) || is_ai(id) => (id.to_string(), true),
            LoneRef::File(_) => return None,
            LoneRef::Answer(id) if self.made.contains(id) || self.made_files.contains_key(id) || self.would.contains_key(id) => {
                (id.to_string(), self.made_files.contains_key(id) && !self.made.contains(id))
            }
            LoneRef::Answer(_) => return None,
            LoneRef::Result => {
                let id = self.last_made.clone()?;
                let file = self.made_files.contains_key(&id) && !self.made.contains(&id);
                (id, file)
            }
        };
        if let Some(what) = self.would.get(&id) {
            return Some(Held::Would(what));
        }
        if let Some((made, mime)) = self.made_files.get(&id).filter(|_| file) {
            return Some(Held::File(made.clone(), mime.clone()));
        }
        let (png, jpeg) = (self.shot_bmps.get(&id).cloned(), self.shot_jpegs.get(&id).cloned().filter(|_| !file));
        if file || (png.is_none() && jpeg.is_none()) {
            let why = match (is_ai(&id), self.ctx.vars.contains_key(&format!("{id}.answer"))) {
                (true, true) if file => "its AI step made no file",
                (true, true) => "its AI step made no picture",
                (true, false) => "its AI step didn't run",
                _ if pill_steps(&self.ctx.pill).iter().any(|s| s["id"] == id.as_str() && s["type"] == "convert") => "its Convert images step didn't run",
                _ => "its Screenshot didn't run",
            };
            return Some(Held::Missing(format!("{who}: {why}")));
        }
        let converted = pill_steps(&self.ctx.pill).iter().any(|s| s["id"] == id.as_str() && s["type"] == "convert");
        Some(Held::Picture { png, jpeg: jpeg.unwrap_or_default(), made: self.made.contains(&id), converted })
    }

    // What a generating step made, for the steps after it: its text is `answer` (it may be empty), the first picture goes
    // where a Screenshot's does, so every picture reader takes it, in memory until the run ends; the first other output is a
    // file (a panel turn's already has one) that goes with the run, as is a downloaded picture no reader can take
    fn take_made(&mut self, step: &Value, reply: model::Reply) -> Result<(), String> {
        let id = field(&step["id"]);
        let picture = reply.outputs.iter().find(|o| generate::is_picture(&o.mime)).map(generate::picture_of).transpose()?.flatten();
        let file = match reply.outputs.iter().find(|o| !generate::is_picture(&o.mime) || (picture.is_none() && o.file.is_some())) {
            Some(o) => {
                let file = match &o.file {
                    Some(f) => f.clone(),
                    None => generate::MadeFile::write(&o.bytes, &o.mime)?,
                };
                Some((file, o.mime.clone()))
            }
            None => None,
        };
        self.give(step, json!({"answer": reply.text}), None);
        let made = picture.is_some() || file.is_some();
        if let Some((png, jpeg)) = picture {
            self.shot_bmps.insert(id.clone(), png);
            self.shot_jpegs.insert(id.clone(), jpeg);
            self.made.insert(id.clone());
        }
        if let Some(file) = file {
            self.made_files.insert(id.clone(), file);
        }
        if made {
            self.last_made = Some(id);
        }
        Ok(())
    }

    // An ai step on a model that makes something (generate.rs): the prompt with the attached files and every Screenshot
    // (step_shots), the provider's answer as a plain error, what came back for the steps after it. Try it never calls (N31):
    // it says what it would make, and the steps after it say what they'd do with that.
    fn generate_step(&mut self, step: &Value, preset: &Value, makes: &generate::Makes) -> Flow {
        let sizes = self.step_shots(makes).iter().map(|s| s.len()).collect();
        let Some(files) = self.files_with_shots(step, preset, sizes) else { return Ok(false) };
        let message = self.text(step, "message", if shows_answer(step) { "{prompt}" } else { "{selection}" });
        let instruction = self.text(step, "instruction", "");
        // Try it spends nothing, and its Input gives no text: an empty message there says nothing of a real run
        if !self.ctx.dry && generate::nothing_to_send(&instruction, &message, &files, self.step_shots(makes).len()) {
            self.step_hud("No text selected", 1100);
            return Ok(false);
        }
        let prompt = generate::prompt_of(&instruction, &message);
        let what = makes.route.what();
        if self.ctx.dry {
            let name = if preset.get("name").is_some() { field(&preset["name"]) } else { field(&preset["model"]) };
            self.note(&format!("Would generate {what} with {name}"));
            let id = field(&step["id"]);
            self.would.insert(id.clone(), what);
            self.last_made = Some(id);
            return Ok(true);
        }
        let inputs = match generate::inputs(&files, &self.step_shots(makes)) {
            Ok(i) => i,
            Err(e) => {
                self.step_hud(&e, 3000);
                return Ok(false);
            }
        };
        let label = field(&self.ctx.pill["label"]);
        self.step_hud(&busy_texts(false, &label).0, 1100);
        let ticker = (!self.ctx.dial).then(|| generate::Ticker::start(self.ctx.pill["id"].clone(), label));
        let provider = provider::provider_of(preset);
        let endpoint = provider::endpoint(&self.ctx.settings, provider);
        let deadline = Instant::now() + makes.route.deadline();
        let cancel = self.ctx.cancel.clone();
        let reply = generate::run(makes, &endpoint, preset["model"].as_str().unwrap_or(""), &prompt, &inputs, deadline, Some(&cancel));
        // before any text below: a late tick would hide an error behind a busy pill
        drop(ticker);
        if cancel.is_cancelled() {
            return Ok(false);
        }
        if !reply.error.is_empty() {
            // The user's clipboard stays as it was
            self.step_hud(&format!("{}: {}", provider::provider_name(provider), generate::said(&reply)), generate::ERROR_MS);
            return Ok(false);
        }
        if let Err(e) = self.take_made(step, reply) {
            self.step_hud(&format!("{}: {e}", provider::provider_name(provider)), generate::ERROR_MS);
            return Ok(false);
        }
        self.note_only_wrote(step);
        Ok(true)
    }

    // After a step on a model that makes things: whether it made nothing, only words
    fn note_only_wrote(&mut self, step: &Value) {
        let id = field(&step["id"]);
        if !id.is_empty() && !self.made.contains(&id) && !self.made_files.contains_key(&id) {
            self.only_wrote.insert(id);
        }
    }

    // This template is that step's words alone, as {result} or {sN.answer}
    fn words_of_a_maker(&self, t: &str) -> bool {
        match lone_ref(t) {
            Some(LoneRef::Result) => self.only_wrote.contains(&self.result_of),
            Some(LoneRef::Answer(id)) => self.only_wrote.contains(id),
            _ => false,
        }
    }

    // A Paste whose text stands for a picture or a file (lone): as text pastes, its status the same. A file's clipboard names
    // it, so it stays after the run (MadeFile::keep).
    fn paste_held(&mut self, held: Held) -> Flow {
        if self.ctx.dry {
            self.note(&format!("Would paste {}", held.what()));
            return Ok(true);
        }
        let formats = if let Held::File(file, _) = &held {
            file.keep();
            rowacts::file_formats(&file.path)
        } else {
            let png = match held.into_png() {
                Ok(png) => png,
                Err(why) => {
                    self.step_hud(&why, 3000);
                    return Ok(false);
                }
            };
            clipboard::image_formats(&png)?.into_iter().map(|(f, bytes)| (f, bytes.into_owned())).collect()
        };
        let p = &self.ctx.press;
        let keep = self.ctx.settings["keepPasted"] == true && p.snippet == 0;
        let (status, ms) = paste_status(capture::paste_made(formats, p.target, keep, p.snippet, &self.ctx.cancel));
        self.step_hud(&format!("{}  •  {status}", field(&self.ctx.pill["label"])), ms);
        Ok(true)
    }

    // A model call's deadline: Try it's, else the call's own 300 s
    fn deadline(&self) -> Option<Instant> {
        if self.ctx.dry {
            self.ctx.deadline
        } else {
            None
        }
    }

    // The welcome practice's step that doesn't run for real (mimic_runs; None: it does). No model, Jev, launch or panel: a
    // writing ai gives its canned answer (a paste after it pastes that), a chat panel one shows it in the status pill, a
    // deciding one takes its no way (a quick one hands over to the AI); open and run show the pill's canned text, if any.
    // The rest does nothing and gives nothing.
    fn mimic_step(&mut self, step: &Value, depth: u32) -> Option<Flow> {
        let kind = field(&step["type"]);
        let mimic = self.ctx.mimic.clone().filter(|_| !mimic_runs(&kind))?;
        let pill = field(&self.ctx.pill["id"]);
        match kind.as_str() {
            "ai" if quick(step) => self.passed = Some((field(&step["id"]), false)),
            "ai" if text::one_yes_no(step) => return Some(self.run_lane(step, "no", depth)),
            "ai" if text::questions(step).is_some() => {}
            "ai" => {
                let said = canned(&mimic, &pill);
                if shows_answer(step) {
                    self.step_hud(&said, 4000);
                }
                self.give(step, json!({"answer": said}), None);
            }
            "open" | "run" => {
                if let Some(t) = mimic[&pill].as_str() {
                    self.step_hud(t, 4000);
                }
            }
            _ => {}
        }
        Some(Ok(true))
    }

    // Runs one step
    fn run_step(&mut self, step: &Value, depth: u32) -> Flow {
        let boxed = std::mem::take(&mut self.boxed);
        if let Some(flow) = self.mimic_step(step, depth) {
            return flow;
        }
        let dry = self.ctx.dry;
        match field(&step["type"]).as_str() {
            // a deciding step: its model "jev" is no preset (step_model)
            "ai" if text::questions(step).is_some() => return self.ask_ai_step(step, depth),
            "ai" if shows_answer(step) && !dry => return self.panel_ai_step(step),
            "ai" => {
                let Some(preset) = self.step_model(step) else { return Ok(false) };
                let makes = generate::makes(provider::provider_of(&preset), preset["model"].as_str().unwrap_or(""));
                if let generate::Route::Refused(why) = makes.route {
                    self.step_hud(why, generate::ERROR_MS);
                    return Ok(false);
                }
                if makes.route.generates() {
                    return self.generate_step(step, &preset, &makes);
                }
                let Some(files) = self.step_files(step, &preset) else { return Ok(false) };
                // Try it asks a chat panel one as a writing one, what its turn would send (no web search, no panel)
                let (message, system) = if shows_answer(step) {
                    let a = answers::asking(step, &self.ctx.vars, !files.is_empty(), !self.ctx.press.files.is_empty());
                    let none = a.question.is_empty() && a.context.is_empty() && files.is_empty();
                    (if none { String::new() } else { a.user_msg }, a.system)
                } else {
                    (self.text(step, "message", "{selection}"), self.text(step, "instruction", ""))
                };
                if message.trim_matches(WS).is_empty() && files.is_empty() {
                    // e.g. {selection} with nothing selected
                    self.step_hud("No text selected", 1100);
                    return Ok(false);
                }
                let (busy, then) = busy_texts(builtin::cold(&preset), &field(&self.ctx.pill["label"]));
                self.step_hud(&busy, 1100);
                let then = then.filter(|_| !self.ctx.dry && !self.ctx.dial).map(|t| json!({"cmd": "hud", "text": t, "ms": 1100, "pill": self.ctx.pill["id"]}));
                let system = Value::from(system);
                let res = model::request(
                    &self.ctx.settings,
                    &preset,
                    &system,
                    &message,
                    "",
                    &files,
                    self.step_shot(step),
                    self.deadline(),
                    Some(&self.ctx.cancel.clone()),
                    &mut || {
                        if let Some(v) = &then {
                            emit(v.clone(), false);
                        }
                    },
                );
                if self.ctx.cancel.is_cancelled() {
                    return Ok(false);
                }
                if res.text.is_empty() {
                    // The user's clipboard stays as it was
                    self.step_hud(&format!("{}: {}", provider::provider_name(provider::provider_of(&preset)), res.error), 1100);
                    return Ok(false);
                }
                let name = if preset.get("name").is_some() { field(&preset["name"]) } else { field(&preset["model"]) };
                self.note(&format!("{name} answered: {}", clip(&res.text, 200)));
                self.give(step, json!({"answer": res.text}), None);
            }
            "files" => return Ok(self.files_step(step)),
            "paste" => {
                let template = field(&step["text"]);
                if let Some(held) = self.lone(if template.is_empty() { "{result}" } else { &template }, "Paste") {
                    return self.paste_held(held);
                }
                let t = self.text(step, "text", "{result}");
                if dry {
                    let what = if self.var("selection").is_empty() { "Would paste: " } else { "Would replace the selection with: " };
                    self.note(&format!("{what}{}", clip(&t, 200)));
                    return Ok(true);
                }
                let p = &self.ctx.press;
                // a snippet's paste never stays: the user's clipboard comes back and the history skips it
                let keep = self.ctx.settings["keepPasted"] == true && p.snippet == 0;
                let (status, ms) = paste_status(capture::paste(&t, p.target, &p.lead, &p.trail, keep, p.snippet, &self.ctx.cancel));
                self.step_hud(&format!("{}  •  {status}", field(&self.ctx.pill["label"])), ms);
            }
            "copy" => {
                // Text that is just one picture reference, or a model's picture (lone), copies that picture at its own size
                // (Shot::bmp, kept for it: screenshot_step); any other text copies as text, a picture in it as nothing
                // (pictures aren't text)
                let template = field(&step["text"]);
                if let Some(held) = self.lone(if template.is_empty() { "{result}" } else { &template }, "Copy") {
                    if dry {
                        self.note(&format!("Would copy {}", held.what()));
                        return Ok(true);
                    }
                    if let Held::File(file, _) = &held {
                        // the clipboard names it now
                        file.keep();
                        if let Err(e) = rowacts::copy_file(HOST.load(Ordering::Relaxed), &file.path) {
                            self.step_hud(&format!("Copy: {e}"), 3000);
                            return Ok(false);
                        }
                        return Ok(true);
                    }
                    let png = match held.into_png() {
                        Ok(png) => png,
                        Err(why) => {
                            self.step_hud(&why, 3000);
                            return Ok(false);
                        }
                    };
                    let cancel = &self.ctx.cancel;
                    clipboard::put_picture(HOST.load(Ordering::Relaxed), &png, &|| cancel.is_cancelled())?;
                    return Ok(true);
                }
                let t = self.text(step, "text", "{result}");
                // Nothing to copy (nothing was selected): the clipboard keeps what's on it, and the status pill says so
                if t.is_empty() {
                    self.step_hud(&format!("{}  •  Nothing to copy", field(&self.ctx.pill["label"])), 1100);
                } else if dry {
                    self.note(&format!("Would copy: {}", clip(&t, 200)));
                } else {
                    let cancel = &self.ctx.cancel;
                    launch::set_clipboard(HOST.load(Ordering::Relaxed), &t, &|| cancel.is_cancelled())?;
                }
            }
            "notify" => self.notify_step(step),
            "stop" => return self.stop_step(),
            "media" => {
                let action = field(&step["action"]);
                if action == "mic" || action == "output" {
                    return Ok(self.sound_device_step(step, &action));
                }
                let verb = match action.as_str() {
                    "playpause" => Some("play or pause"),
                    "next" => Some("skip to the next track in"),
                    "previous" => Some("go back a track in"),
                    "volup" => Some("turn up"),
                    "voldown" => Some("turn down"),
                    "mute" => Some("mute or unmute"),
                    "volume" => Some("change the volume of"),
                    _ => None,
                };
                // Change volume by: points, a negative one turns it down (a dial's {scroll}); 0 only reads it
                let by = if action == "volume" {
                    let Some(n) = self.number(step, "amount", ("Media", "Change by"), (-100.0, 100.0), 5.0, 1.0) else { return Ok(false) };
                    n.round() as i32
                } else {
                    0
                };
                if dry {
                    let target = media::dry_target(&self.ctx.settings, &step["player"], matches!(action.as_str(), "volup" | "voldown" | "mute" | "volume"));
                    self.note(&match (action.as_str(), by) {
                        ("volume", 0) => format!("Would read the level of {target}"),
                        ("volume", n) => format!("Would turn {} {target} by {}", if n > 0 { "up" } else { "down" }, n.abs()),
                        _ => format!("Would {} {target}", verb.unwrap_or("do nothing in")),
                    });
                    return Ok(true);
                }
                if verb.is_some() {
                    match media::action(&action, &step["player"], &self.ctx.settings, by, self.ctx.dial) {
                        // mute also gives `muted`, Yes or No, as the mic does (steps.js GIVES, N33)
                        Ok(Some((level, muted))) if action == "mute" => {
                            self.give(step, json!({"level": level, "muted": if muted { "Yes" } else { "No" }}), None)
                        }
                        Ok(Some((level, _))) => self.give(step, json!({"level": level}), None),
                        Ok(None) => {}
                        Err(miss) => self.miss_hud(&miss, 1500),
                    }
                }
                self.hud = "media".into(); // these show their own HUD
            }
            "open" => {
                let Some(url) = text::open_url(&field(&step["url"]), &self.ctx.vars) else {
                    self.step_hud("Open: not a web link", 2500);
                    return Ok(false);
                };
                if dry {
                    self.note(&format!("Would open {url}"));
                    return Ok(true);
                }
                if let Err(e) = launch::shell_open(&url, "") {
                    self.step_hud(&format!("Open: {}", first(&e, 40)), 1100);
                    return Ok(false);
                }
            }
            "run" => {
                // %VARS% in the step's own text only: {variables} are filled in later (run_args), so a value's %VAR% stays text
                let env = |n: &str| std::env::var(n).ok();
                let (command, args) = (text::expand_env(&field(&step["command"]), &env), text::expand_env(&field(&step["args"]), &env));
                // plan_run looks the program up; Try it doesn't look one up on a share, and gates it by its name
                let plan = if dry && remote_program(&command) {
                    launch::plan_remote(&command, &args, &self.ctx.vars).map(|shown| (None, shown))
                } else {
                    launch::plan_run(&command, &args, &self.ctx.vars).map(|(l, shown)| (Some(l), shown))
                };
                let (l, shown) = match plan {
                    Ok(p) => p,
                    Err(e) => {
                        let ms = if e.contains("{variables}") || e == text::DASHED { 3000 } else { 1100 };
                        self.step_hud(&e, ms);
                        return Ok(false);
                    }
                };
                let target = if truthy(&step["newCopy"]) { None } else { launch::run_target(&command, &args, l.is_none()) };
                if dry {
                    self.note(&if target.is_some() { format!("Would bring {shown} to the front, or start it") } else { format!("Would run {shown}") });
                    return Ok(true);
                }
                // Already open: that window comes to the front (as Window's focus; one that won't still starts nothing)
                let window = target.map_or(0, |t| launch::target_window(&t));
                if window != 0 {
                    launch::window_act(window, launch::WindowAct::Focus);
                } else if let Some(Err(e)) = l.as_ref().map(launch::launch) {
                    let said = if e == "not found" { launch::run_missing(&command) } else { format!("Run: {}", first(&e, 40)) };
                    self.step_hud(&said, 1100);
                    return Ok(false);
                }
            }
            "keys" => {
                let keys = field(&step["keys"]);
                if dry {
                    self.note(&format!("Would press {}", keys::send_label(&keys)));
                } else {
                    capture::send_keys(&keys, &self.ctx.cancel)?;
                }
            }
            "actions" => {
                if dry {
                    for line in actions::dry_lines(step, &self.ctx.vars) {
                        self.note(&line);
                    }
                    return Ok(true);
                }
                let done = actions::replay(step, &self.ctx.vars, &self.ctx.cancel);
                if self.ctx.cancel.is_cancelled() {
                    return Ok(false);
                }
                if let Err(e) = done {
                    self.step_hud(&e, 3000);
                    return Ok(false);
                }
            }
            "wait" => {
                // 0-60 s, as Settings allows (saved as ms; a value from data is seconds)
                let Some(ms) = self.number(step, "ms", ("Wait", "How long"), (0.0, 60000.0), 0.0, 1000.0) else { return Ok(false) };
                let ms = ms.round();
                if dry {
                    self.note(&format!("Would wait {} s", ms / 1000.0));
                } else if !self.ctx.cancel.sleep(Duration::from_millis(ms as u64)) {
                    return Ok(false);
                }
            }
            "if" => return self.if_step(step, depth),
            "panel" => return Ok(self.panel_step(step)),
            "transform" => return Ok(self.transform_step(step)),
            "set" => return Ok(self.set_step(step)),
            "window" => return Ok(self.window_step(step)),
            "system" => return Ok(self.system_step(step)),
            "ask" => return self.ask_step(step, depth, boxed),
            "readfile" => return Ok(self.readfile_step(step)),
            "append" => return Ok(self.append_step(step)),
            "savefile" => return Ok(self.savefile_step(step)),
            "api" => return Ok(self.api_step(step)),
            "rename" => return Ok(self.rename_step(step)),
            "convert" => return Ok(self.convert_step(step)),
            "screenshot" => return Ok(self.screenshot_step(step)),
            "readtext" => return Ok(self.readtext_step(step)),
            "pickcolor" => return Ok(self.pickcolor_step(step)),
            "box" => return Ok(self.show_box_step(step)),
            "click" => return Ok(self.click_step(step)),
            "note" => return Ok(self.note_step(step)),
            "ring" => {
                // a folder: that ring's pills for clicking, with this press; it ends the pill
                let id = field(&step["ring"]);
                let Some(ring) = rings::find_ring(&self.ctx.settings, &id) else {
                    let why = if rings::ring_off(&self.ctx.settings, &id) { "off" } else { "gone" };
                    self.step_hud(&format!("Open a ring: that ring is {why}"), 2500);
                    self.fail();
                    return Ok(false);
                };
                if dry {
                    let name = if ring.get("name").is_some() { field(&ring["name"]) } else { id };
                    self.note(&format!("Would open the ring {name}"));
                } else {
                    self.after.push(CoreMsg::FolderRing { ring: id, press: self.ctx.press.clone() });
                }
                self.quiet = true; // the ring's own On open is heard
                return Ok(false);
            }
            "bookmarks" => return Ok(self.bookmarks_step(step)),
            "clipboard" => return Ok(self.clipboard_step(step)),
            other => {
                self.step_hud(&format!("Unknown action: {other}"), 1100);
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Show bookmarks: the browser's folder read here, on the pill's worker, then its ring at the cursor for clicking
    // (Core::bookmarks_opened), as a folder's; it ends the pill and gives nothing. Try it reads it too and opens nothing
    // (N31).
    fn bookmarks_step(&mut self, step: &Value) -> bool {
        let favicons = !self.ctx.dry && self.ctx.settings["panel"]["favicons"] != false;
        let at = bookmarks::ring::Where::Step { browser: field(&step["browser"]), folder: field(&step["folder"]) };
        match at.read(&self.ctx.press.app, favicons) {
            Err(miss) => {
                self.step_hud(miss.text(), 2500);
                self.fail();
                return false;
            }
            Ok(read) if self.ctx.dry => self.note(&bookmarks::ring::found(&read.folder)),
            Ok(read) => self.after.push(CoreMsg::BookmarkRing { pill: field(&self.ctx.pill["id"]), press: self.ctx.press.clone(), read }),
        }
        self.quiet = true; // the ring's own On open is heard
        false
    }

    // Clipboard history: `show` "panel" (missing or unknown too) opens the clipboard panel (Core::clip_panel_opened,
    // clip_panel.rs, which lists the copies on a worker of its own); "ring" reads the copies here, on the pill's worker
    // (their thumbnails made), then opens their ring at the cursor for clicking (Core::clips_opened), as Show bookmarks'
    // is. Either ends the pill and gives nothing. Not listening (no ring that's on holds the pill) or, for a ring, nothing
    // copied yet: the status pill says so (the panel opens empty). Try it only counts them (N31, N3).
    fn clipboard_step(&mut self, step: &Value) -> bool {
        let show = clipboard::ring::show_of(step);
        let got = if self.ctx.dry {
            clipboard::ring::ready(show).map(|n| self.note(&clipboard::ring::found(n)))
        } else if show == clipboard::ring::Show::Ring {
            clipboard::ring::read().map(|read| self.after.push(CoreMsg::ClipRing { pill: field(&self.ctx.pill["id"]), press: self.ctx.press.clone(), read }))
        } else {
            clipboard::ring::ready(show).map(|_| self.after.push(CoreMsg::ClipPanel { press: self.ctx.press.clone() }))
        };
        if let Err(miss) = got {
            self.step_hud(miss.text(), 2500);
            self.fail();
            return false;
        }
        self.quiet = true; // the ring's own On open is heard
        false
    }

    // "If…": tests its source (a variable, default the selection; the window title, the answer panel, the app in front, the
    // press's site, a file, the time: text::condition), or several conditions (text::conditions) in order: all must hold (it stops at the
    // first that doesn't) or any (at the first that does); one that can't run fails the step. The answer's lane runs, then
    // the pill goes on (a Stop in the lane ends it). Try it's why: the condition that decided it, "all 3 were true" or
    // "none of the 2 were true".
    fn if_step(&mut self, step: &Value, depth: u32) -> Flow {
        let (all, conds) = text::conditions(step);
        let (n, mut decided, mut last) = (conds.len(), None, String::new());
        for c in conds {
            match self.test(c) {
                Ok((hit, why)) if hit != all => {
                    decided = Some((hit, why));
                    break;
                }
                Ok((_, why)) => last = why,
                Err(problem) => {
                    self.fail();
                    self.step_hud(&problem, 3000);
                    return Ok(false);
                }
            }
        }
        let (hit, why) = decided.unwrap_or_else(|| match (n, all) {
            (1, _) => (all, last),
            (_, true) => (true, format!("all {n} were true")),
            _ => (false, format!("none of the {n} were true")),
        });
        self.outcome(step, hit, depth, &format!("{}, {why}", if hit { "Yes" } else { "No" }), "")
    }

    // An If step's condition with what's true now: the run's variables, the press's app, window and site, the panel, the
    // clock, and files (looked at here, on the worker); with Try it's why
    fn test(&self, cfg: &Value) -> Result<(bool, String), String> {
        let (weekday, minute) = launch::clock();
        let title = launch::window_title(self.ctx.press.target);
        let vars = &self.ctx.vars;
        let exists = |template: &str| -> Result<bool, String> {
            let documents = launch::append_roots().map_err(|_| "If: no Documents folder".to_string())?.documents;
            let env = |n: &str| std::env::var(n).ok();
            text::probe_path(template, vars, &documents, &env).map(|p| p.exists())
        };
        let facts = text::Facts {
            panel_open: crate::answer::panel_open(),
            app: &self.ctx.press.app,
            title: &title,
            site: &self.ctx.press.site,
            weekday,
            minute,
            file: Some(&exists),
            ui_thread: false,
        };
        let value = |name: &str| self.var(name);
        if let Some(problem) = self.never_given(&text::source_of(cfg)) {
            return Err(problem);
        }
        // a number test's number from data ("{prompt}"): its first number, as every number field's
        let with_n;
        let num_test = matches!(cfg["test"].as_str(), Some("longer" | "shorter" | "above" | "below" | "equals" | "at-least"));
        let cfg = match cfg["n"].as_str().filter(|s| num_test && s.contains('{')) {
            Some(_) => {
                let n = self.num_of(&cfg["n"]).ok().flatten().ok_or_else(|| "If: no number to compare with".to_string())?;
                let mut c = cfg.clone();
                c["n"] = if n.fract() == 0.0 && n.abs() < 1e15 { json!(n as i64) } else { json!(n) };
                with_n = c;
                &with_n
            }
            None => cfg,
        };
        let hit = text::condition(cfg, &value, &facts)?;
        let why = if self.ctx.dry { text::condition_why(cfg, hit, &value, &facts) } else { String::new() };
        // a Set a value's id is named as typed ("Email subject was empty"), an Ask AI question's answer by its name
        // ("Needs a lookup wasn't “No”")
        let id = text::source_of(cfg);
        let named = self.set_named(&id).map(|n| (format!("{id} "), n)).or_else(|| self.question_named(&id).map(|n| (format!("{} ", text::subject(&id)), n)));
        let why = match named.filter(|(head, _)| why.starts_with(head.as_str())) {
            Some((head, name)) => format!("{name} {}", &why[head.len()..]),
            None => why,
        };
        Ok((hit, why))
    }

    // An Ask AI question's field by its name (`sN.q2`: "Needs a lookup"; `sN.q2_confidence`: "Needs a lookup ·
    // Confidence", as the editor's GIVES name them); None: no question's
    fn question_named(&self, source: &str) -> Option<String> {
        let (id, key) = source.split_once('.').filter(|(id, _)| text::is_step_id(id))?;
        let st = pill_steps(&self.ctx.pill).into_iter().find(|s| s["id"] == id)?;
        text::questions(st)?.iter().enumerate().find_map(|(i, q)| {
            let qid = field(&q["id"]);
            let name = || Some(field(&q["name"]).trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Question {}", i + 1));
            match key.strip_prefix(qid.as_str()).filter(|_| !qid.is_empty()) {
                Some("") => Some(name()),
                Some("_confidence") => Some(format!("{} · Confidence", name())),
                _ => None,
            }
        })
    }

    // An If on a field its step never gives says so instead of reading empty text: a writing Ask AI gives only its
    // answer (a Check a model on this PC answered became one, and its sN.confidence is gone: store.rs from_check_model)
    fn never_given(&self, source: &str) -> Option<String> {
        let (id, key) = source.split_once('.').filter(|(id, key)| text::is_step_id(id) && !key.is_empty())?;
        let st = pill_steps(&self.ctx.pill).into_iter().find(|s| s["id"] == id)?;
        (st["type"] == "ai" && text::questions(st).is_none() && key != "answer").then(|| format!("If: {id} writes an answer and gives no {key}"))
    }

    // An answer (if; ask's yes / no): its lane runs, then the pill goes on (a Stop in the lane ends it). Try it's line is
    // `head`, what ran after it (then_line), then `tail`.
    fn outcome(&mut self, step: &Value, hit: bool, depth: u32, head: &str, tail: &str) -> Flow {
        let lane = if hit { "yes" } else { "no" };
        if self.ctx.dry {
            let then = self.then_line(step, lane, depth);
            self.note(&format!("{head}, {then}{tail}"));
        }
        self.run_lane(step, lane, depth)
    }

    // Show a message: its text in the status pill (Try it: its line). A text that is one Ask AI answer ({s2.q3}) shows as
    // Jev's verdict, with how sure. While the prompt bar waits for Jev (Answer it) one with a Stop later in its list shows
    // in the bar instead, and that Stop waits there for Enter (stop_step); each one
    // after it in the bar replaces its text.
    fn notify_step(&mut self, step: &Value) {
        let t = self.text(step, "text", "");
        let verdict = self.verdict(&field(&step["text"]));
        if self.jev_bar && self.stop_later {
            self.jev_bar = false;
            self.in_bar = true;
        }
        if self.in_bar {
            let v = verdict.clone().unwrap_or_else(|| json!({"text": t, "pct": "", "tone": ""}));
            self.command(json!({"cmd": "jev-bar", "verdict": v["text"], "pct": v["pct"], "tone": v["tone"]}));
        }
        match verdict {
            Some(v) if self.ctx.dry => self.note(&format!("Would show: {} {}", field(&v["text"]), field(&v["pct"]))),
            _ if self.ctx.dry => self.note(&format!("Would show: {}", clip(&t, 200))),
            _ if self.in_bar => {}
            Some(v) => self.jev_show(&v),
            None => self.step_hud(&t, 1100),
        }
    }

    // Stop: the pill ends here, from a lane too (run_lane hands it up). After a message showed in the prompt bar that waited
    // for Jev (notify_step) it waits there instead: Enter runs the rest of the pill (jev_go), Escape or a newer question
    // ends it where it waits.
    fn stop_step(&mut self) -> Flow {
        if !std::mem::take(&mut self.in_bar) {
            self.note("Stopped the pill");
            return Ok(false);
        }
        self.waiting = true;
        if !self.park() {
            return Ok(false);
        }
        self.waiting = false;
        Ok(true)
    }

    // A message that is one yes/no answer of an Ask AI step with its confidence ({s2.q3}, s2.q3_confidence) shows as Jev's
    // verdict: Yes in green, No in red, how sure, by Jev (jev_show's "show")
    fn verdict(&self, template: &str) -> Option<Value> {
        let name = template.trim().strip_prefix('{')?.strip_suffix('}')?;
        let text = self.ctx.vars.get(name).filter(|t| matches!(t.as_str(), "Yes" | "No"))?;
        let pct = self.ctx.vars.get(&format!("{name}_confidence"))?;
        Some(json!({"type": "show", "text": text, "pct": format!("{pct}%"), "tone": text.to_lowercase()}))
    }

    // --- The steps of docs/steps.md ---

    // Chat panel: opens the newest answer, the history or the conversation with some words, closes the panel, toggles
    // the newest answer, or shows a template as an answer page (no AI). Whether it's open is the UI thread's flag
    // (answer::panel_open); the history is read here, on the worker.
    fn panel_step(&mut self, step: &Value) -> bool {
        let (dry, open) = (self.ctx.dry, crate::answer::panel_open());
        let settings = self.ctx.settings.clone();
        let what = match step["action"].as_str() {
            Some("close") => "close",
            Some("show") => "show",
            Some("toggle") if open => "close",
            Some("toggle") => "newest",
            _ => match step["what"].as_str() {
                Some("history") => "history",
                Some("words") => "words",
                _ => "newest",
            },
        };
        let why = match (step["action"] == "toggle", open) {
            (false, _) => "",
            (true, true) => " (it's open)",
            (true, false) => " (the panel is closed)",
        };
        match what {
            "close" if dry => self.note(&format!("Would close the chat panel{why}")),
            "close" => self.command(json!({"cmd": "panel-close"})),
            "history" if dry => self.note("Would show the answer history"),
            "newest" if dry => self.note(&format!("Would show the last answer{why}")),
            "history" | "newest" => {
                if !(if what == "history" { answers::show_history(&settings) } else { answers::show_last(&settings) }) {
                    self.step_hud("No answers yet", 2000);
                }
            }
            "words" => {
                let words = self.text(step, "words", "{selection}");
                if words.trim_matches(WS).is_empty() {
                    self.step_hud("Chat panel: no words to look for", 2500);
                    return false;
                }
                match answers::conversation(&words) {
                    None => self.step_hud("No conversation has those words", 2000),
                    Some((_, _, _, title)) if dry => self.note(&format!("Would show the conversation “{}”", clip(&title, 80))),
                    Some((page, question, files, _)) => answers::show_page(&settings, &page, &question, &files),
                }
            }
            _ => {
                let label = field(&self.ctx.pill["label"]);
                let title = if label.trim().is_empty() { crate::brand::NAME.to_string() } else { label };
                // Text that is one reference alone shows what a model made; a Screenshot's picture stays out: a page is a
                // file for months (N42)
                let template = field(&step["text"]);
                let held = self
                    .lone(if template.is_empty() { "{result}" } else { &template }, "Chat panel")
                    .filter(|h| !matches!(h, Held::Picture { made: false, .. }));
                if let Some(held) = held {
                    if dry {
                        self.note(&format!("Would show {} in the panel", held.what()));
                        return true;
                    }
                    let shown = held.into_output().and_then(|o| answers::show_made(&settings, &title, o));
                    if let Err(e) = &shown {
                        self.step_hud(&first(e, 60), 3000);
                    }
                    return shown.is_ok();
                }
                let shown = self.text(step, "text", "{result}");
                if shown.trim_matches(WS).is_empty() {
                    self.step_hud("Chat panel: nothing to show", 2500);
                    return false;
                }
                if dry {
                    self.note(&format!("Would show in the panel: {}", clip(&shown, 200)));
                    return true;
                }
                if let Err(e) = answers::show_text(&settings, &title, &shown) {
                    self.step_hud(&first(&e, 60), 3000);
                    return false;
                }
            }
        }
        true
    }

    // Text: changes text on this PC (no AI, no key) and gives it as `text`. Try it runs it.
    fn transform_step(&mut self, step: &Value) -> bool {
        let input = self.text(step, "text", "{selection}");
        let out = match self.transform(step, &input) {
            Ok(out) => out,
            Err(e) => {
                self.step_hud(&e, 3000);
                return false;
            }
        };
        if step["op"] == "extract" && out.is_empty() {
            self.note("Found nothing");
        } else {
            self.note(&format!("Changed to: {}", clip(&out, 200)));
        }
        self.give(step, json!({"text": out}), None);
        true
    }

    fn transform(&self, step: &Value, t: &str) -> Result<String, String> {
        let op = field(&step["op"]);
        Ok(match op.as_str() {
            "upper" => t.to_uppercase(),
            "lower" => t.to_lowercase(),
            "title" => pure::title_case(t),
            "sentence" => pure::sentence_case(t),
            "trim" => t.trim().to_string(),
            "sort" => pure::sort_lines(t),
            "dedupe" => pure::dedupe_lines(t),
            "base64" => crate::settings::b64_encode(t.as_bytes()).ok_or("Text: couldn't encode it")?,
            "unbase64" => String::from_utf8(qsguard::base64_decode(t.trim()).ok_or("Text: not base64")?).map_err(|_| "Text: that base64 isn't text")?,
            "urlencode" => text::uri_encode(t),
            "urldecode" => pure::url_decode(t),
            "sha256" => {
                let mut h = builtin::Sha256::new().map_err(|e| format!("Text: {e}"))?;
                h.update(t.as_bytes());
                h.hex()
            }
            "json-format" | "json-minify" => {
                serde_json::from_str::<Value>(t).map_err(|_| "Text: not JSON")?;
                pure::json_layout(t, op == "json-format")
            }
            "calc" => pure::calc(t).map(pure::calc_text).map_err(|e| format!("Text: {e}"))?,
            "random" => {
                let r = u64::from_str_radix(&builtin::random_hex(8).unwrap_or_default(), 16).unwrap_or(0);
                pure::pick_line(t, r).ok_or("Text: no lines to pick from")?.to_string()
            }
            "replace" => {
                let find = field(&step["find"]);
                if truthy(&step["regex"]) {
                    if find.is_empty() {
                        return Err("Text: nothing to find".into());
                    }
                    let re = pattern::compile(&find).map_err(|_| "Text: the pattern doesn't work")?;
                    // a filled-in value's $ is a dollar sign, not a group
                    let with = text::expand_with(&field(&step["with"]), &self.ctx.vars, |_, v| v.replace('$', "$$"));
                    pattern::replace_all(&re, t, &with).map_err(|_| "Text: the pattern took too long")?
                } else {
                    let find = text::expand_vars(&find, &self.ctx.vars, false);
                    if find.is_empty() {
                        return Err("Text: nothing to find".into());
                    }
                    t.replace(&find, &self.text(step, "with", ""))
                }
            }
            "extract" => {
                let what = step["what"].as_str().unwrap_or("link");
                let own = field(&step["pattern"]);
                let p = match what {
                    "email" => r"(*UCP)[\w.!#$%&'*+/=?^{|}~-]+@[\w-]+(?:\.[\w-]+)*\.\w{2,}",
                    "number" => r"(?<![\w.,])[+\-\x{2212}]?\d+(?:[.,]\d+)*",
                    "pattern" if own.is_empty() => return Err("Text: no pattern".into()),
                    "pattern" => own.as_str(),
                    _ => r#"i)https?://[^\s"'<>()]+"#,
                };
                let re = pattern::compile(p).map_err(|_| "Text: the pattern doesn't work")?;
                let link = !matches!(what, "email" | "number" | "pattern");
                // a link's trailing punctuation is the sentence's, as {link}'s
                let trim = |m: String| if link { m.trim_end_matches(['.', ',', ';', ':', '!', '?']).to_string() } else { m };
                pattern::find_all(&re, t).map_err(|_| "Text: the pattern took too long")?.into_iter().map(trim).collect::<Vec<_>>().join("\n")
            }
            "" => return Err("Text: choose what to do".into()),
            other => return Err(format!("Text: unknown change {other}")),
        })
    }

    // Set a value: {id} for the steps after it (its name's id, text::set_name) and its `value`; with `keep` also kept
    // between runs in kept.json by id (never the settings file, never in Try it). Values are never logged.
    fn set_step(&mut self, step: &Value) -> bool {
        let name = field(&step["name"]).trim().to_string();
        let id = match text::set_name(&name) {
            Ok(id) => id,
            Err(e) => {
                self.step_hud(&e, 3000);
                return false;
            }
        };
        let value = self.text(step, "value", "");
        let keep = truthy(&step["keep"]);
        self.ctx.vars.insert(id.clone(), value.clone());
        if self.ctx.dry {
            self.note(&format!("Set {name} to: {}{}", clip(&value, 200), if keep { " (Try it doesn't keep it)" } else { "" }));
        } else if let Some(file) = self.kept.clone().filter(|_| keep) {
            if let Err(e) = kept::save(&file, &id, &value) {
                self.step_hud(&format!("Set a value: couldn't keep it ({})", first(&e, 40)), 3000);
            }
        }
        self.give(step, json!({"value": value}), None);
        true
    }

    // Window: focuses (starting it if it isn't running), closes, minimizes, maximizes or restores the window in front at
    // the press or an app's frontmost window, and gives the window (window_fields). Try it finds the window but never acts.
    fn window_step(&mut self, step: &Value) -> bool {
        use launch::WindowAct::*;
        let (act, verb) = match step["action"].as_str() {
            None | Some("focus") => (Focus, "focus"),
            Some("close") => (Close, "close"),
            Some("minimize") => (Minimize, "minimize"),
            Some("maximize") => (Maximize, "maximize"),
            Some("restore") => (Restore, "restore"),
            // their Try it lines are their own
            Some("top") => (OnTop, ""),
            Some("move") => (Move, ""),
            Some("next") => (Next, ""),
            Some(_) => {
                self.step_hud("Window: unknown command", 2500);
                return false;
            }
        };
        let app = field(&step["app"]).trim().to_string();
        let front = match step["target"].as_str() {
            Some("front") => true,
            Some("app") => false,
            _ => app.is_empty(),
        };
        let window = match front {
            true if self.ctx.press.target == 0 => {
                self.step_hud("Window: no window in front", 2500);
                return false;
            }
            true => self.ctx.press.target,
            false if app.is_empty() => {
                self.step_hud("Window: no app chosen", 2500);
                return false;
            }
            false => launch::app_window(&app),
        };
        if window != 0 && !launch::window_ok(window) {
            self.step_hud("Window: not that window", 2500);
            return false;
        }
        if window == 0 {
            let name = launch::app_of(0, &app);
            if act != Focus {
                self.step_hud(&format!("Window: {name} isn't open"), 2500);
                return false;
            }
            // Not running: its program file started alone, checked in Try it too; there one on a network drive is
            // only checked as written, not looked up
            let plan = if self.ctx.dry && remote_program(&app) { launch::start_shape(&app).map(|_| None) } else { launch::plan_start(&app).map(Some) };
            let l = match plan {
                Ok(l) => l,
                Err(e) => {
                    self.step_hud(&e, 2500);
                    return false;
                }
            };
            if self.ctx.dry {
                self.note(&format!("Would start {app}"));
            } else if let Some(Err(e)) = l.as_ref().map(launch::launch) {
                let e = if e == "not found" { format!("Window: {app} wasn't found") } else { format!("Window: {}", first(&e, 40)) };
                self.step_hud(&e, 2500);
                return false;
            }
            self.give(step, window_fields(&name, ""), None);
            return true;
        }
        let name = launch::app_of(window, if front { &self.ctx.press.app } else { &app });
        let mut title = launch::window_title(window);
        match act {
            // onTop: on, off, else (missing) switched
            OnTop => {
                let on = match step["onTop"].as_str() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => !launch::on_top(window),
                };
                if self.ctx.dry {
                    self.note(&if on { format!("Would keep {name} on top") } else { format!("Would stop keeping {name} on top") });
                } else if !launch::set_on_top(window, on) {
                    self.step_hud(&format!("Window: couldn't change {name}"), 2500);
                    return false;
                }
            }
            Move => {
                let Some(target) = self.move_target(step, window) else { return false };
                let on = match step["screen"].as_str() {
                    None | Some("this") => "its screen".to_string(),
                    Some("main") => "the main screen".to_string(),
                    Some(n) => format!("the {} screen", pure::ordinal(n)),
                };
                if self.ctx.dry {
                    self.note(&match step["place"].as_str().unwrap_or("left-half") {
                        "full" => format!("Would make {name} fill {on}"),
                        "custom" => format!("Would move {name} to a custom place on {on}"),
                        place => format!("Would move {name} to the {} of {on}", place_words(place)),
                    });
                } else if !launch::move_to(window, target) {
                    self.step_hud(&format!("Window: couldn't move {name}"), 2500);
                    return false;
                }
            }
            // the window after this one in the app's front-to-back list (after the last: the first)
            Next => {
                let list = launch::app_windows(window);
                let next = match list.iter().position(|&w| w == window) {
                    Some(i) => list[(i + 1) % list.len()],
                    None => list.first().copied().unwrap_or(window),
                };
                title = launch::window_title(next);
                if self.ctx.dry && next == window {
                    self.note(&format!("Would bring {name} to the front: it has no other window"));
                } else if self.ctx.dry {
                    self.note(&format!("Would bring {name}'s next window to the front: {}", clip(&title, 80)));
                } else {
                    launch::to_next(window, next, list.last().copied().unwrap_or(window));
                }
            }
            Focus if self.ctx.dry => self.note(&format!("Would bring {name} to the front")),
            _ if self.ctx.dry => {
                let what = if front { format!("the window in front: {}", clip(&title, 80)) } else { name.clone() };
                self.note(&format!("Would {verb} {what}"));
            }
            _ => launch::window_act(window, act),
        }
        self.give(step, window_fields(&name, &title), None);
        true
    }

    // Move to's place on its screen (screen px): `screen` this (missing), main, or 2-9 (pure::screen_order); `place`
    // (default left-half, pure::place_rect); custom's left, top, width, height in % (10, 10, 80, 80)
    fn move_target(&mut self, step: &Value, window: isize) -> Option<[i32; 4]> {
        let pick = match step["screen"].as_str() {
            None | Some("this") => None,
            Some("main") => Some(0),
            Some(n) => match n.parse::<usize>() {
                Ok(n @ 2..=9) => Some(n - 1),
                _ => {
                    self.step_hud("Window: unknown screen", 2500);
                    return None;
                }
            },
        };
        let Some(work) = launch::screen_work(window, pick) else {
            self.step_hud(&format!("Window: there's no {} screen", pure::ordinal(step["screen"].as_str().unwrap_or(""))), 2500);
            return None;
        };
        let mut custom = [0.0; 4];
        for (i, (k, label, d)) in
            [("left", "From left", 10.0), ("top", "From top", 10.0), ("width", "Width", 80.0), ("height", "Height", 80.0)].into_iter().enumerate()
        {
            if step["place"] == "custom" {
                custom[i] = self.number(step, k, ("Window", label), (0.0, 100.0), d, 1.0)?;
            }
        }
        let target = pure::place_rect(work, step["place"].as_str().unwrap_or("left-half"), custom);
        if target.is_none() {
            self.step_hud("Window: unknown place", 2500);
        }
        target
    }

    // System: a PC setting, by `action`: awake (missing), theme, brightness or wireless
    fn system_step(&mut self, step: &Value) -> bool {
        match step["action"].as_str() {
            None | Some("awake") => self.awake_step(step),
            Some("theme") => self.theme_step(step),
            Some("brightness") => self.brightness_step(step),
            Some("wireless") => self.wireless_step(step),
            Some(_) => {
                self.step_hud("System: unknown command", 2500);
                false
            }
        }
    }

    // Keep awake: `awake` on (missing: until turned off), for (`minutes`, 1-1440, default 30) or off; `display` also
    // keeps the screen on. Replaces what an earlier run asked. Gives `awake`, Yes or No.
    fn awake_step(&mut self, step: &Value) -> bool {
        let minutes = match step["awake"].as_str() {
            None | Some("on") => Some(None),
            Some("for") => {
                let Some(m) = self.number(step, "minutes", ("System", "Minutes"), (1.0, 1440.0), 30.0, 1.0) else { return false };
                Some(Some(m.round() as u32))
            }
            Some("off") => None,
            Some(_) => {
                self.step_hud("System: unknown keep awake", 2500);
                return false;
            }
        };
        let display = step["display"] == true;
        if self.ctx.dry {
            let what = if display { "the PC and screen" } else { "the PC" };
            self.note(&match minutes {
                None => "Would stop keeping the PC awake".to_string(),
                Some(None) => format!("Would keep {what} awake until you turn it off"),
                Some(Some(m)) => format!("Would keep {what} awake for {m} minute{}", if m == 1 { "" } else { "s" }),
            });
        } else {
            let awake = minutes.map(|m| system::Awake {
                display,
                until: m.map(|m| Instant::now() + Duration::from_secs(m as u64 * 60)),
                ends: m.map_or(String::new(), |m| pure::clock_after(launch::clock().1, m)),
            });
            if !system::keep_awake(awake) {
                self.step_hud("System: couldn't keep the PC awake", 2500);
                return false;
            }
        }
        self.give(step, json!({"awake": if minutes.is_some() { "Yes" } else { "No" }}), None);
        true
    }

    // Theme: `theme` light, dark or switch (missing) for the apps and Windows, or the apps alone (`appsOnly`). Gives
    // `theme`, Light or Dark.
    fn theme_step(&mut self, step: &Value) -> bool {
        let light = match step["theme"].as_str() {
            Some("light") => true,
            Some("dark") => false,
            None | Some("switch") => !system::light_theme(),
            Some(_) => {
                self.step_hud("System: unknown theme", 2500);
                return false;
            }
        };
        let windows_too = step["appsOnly"] != true;
        let mode = if light { "light" } else { "dark" };
        if self.ctx.dry {
            self.note(&format!("Would switch {} to {mode} mode", if windows_too { "apps and Windows" } else { "apps" }));
        } else if let Err(e) = system::set_theme(light, windows_too) {
            crate::log(&format!("theme: {e}"));
            self.step_hud("System: couldn't change the theme", 2500);
            return false;
        }
        self.give(step, json!({"theme": if light { "Light" } else { "Dark" }}), None);
        true
    }

    // Brightness: `change` to (missing) a percent, up or down by points (`amount`, 0-100; default 70 for to, else 10) on
    // `screen` all (missing), mouse (the one under it), main or 2-9 (as Move to's). A screen that can't change is
    // skipped and named. Gives `brightness`, the first changed screen's new level.
    fn brightness_step(&mut self, step: &Value) -> bool {
        use crate::pure::Bright;
        let to = match step["change"].as_str() {
            None | Some("to") => true,
            Some("up") | Some("down") => false,
            Some(_) => {
                self.step_hud("System: unknown brightness change", 2500);
                return false;
            }
        };
        // up / down by points, a negative one the other way (a dial's {scroll}); 0 only reads it
        let label = if to { "Level" } else { "Amount" };
        let range = if to { (0.0, 100.0) } else { (-100.0, 100.0) };
        let Some(n) = self.number(step, "amount", ("System", label), range, if to { 70.0 } else { 10.0 }, 1.0) else { return false };
        let n = n.round() as i32;
        let change = if to {
            Bright::To(n)
        } else if step["change"] == "up" {
            Bright::By(n)
        } else {
            Bright::By(-n)
        };
        let (pick, who) = match step["screen"].as_str() {
            None | Some("all") => (brightness::Pick::All, "all screens".to_string()),
            Some("mouse") => (brightness::Pick::Mouse, "the screen under the mouse".to_string()),
            Some("main") => (brightness::Pick::Nth(0), brightness::name(0)),
            Some(s) => match s.parse::<usize>() {
                Ok(k @ 2..=9) => (brightness::Pick::Nth(k - 1), brightness::name(k - 1)),
                _ => {
                    self.step_hud("System: unknown screen", 2500);
                    return false;
                }
            },
        };
        if self.ctx.dry {
            self.note(&match change {
                Bright::To(n) => format!("Would set the brightness of {who} to {n}%"),
                Bright::By(0) => format!("Would read the brightness of {who}"),
                Bright::By(d) => format!("Would {} the brightness of {who} by {}", if d > 0 { "raise" } else { "lower" }, d.abs()),
            });
            if let Bright::To(n) = change {
                self.give(step, json!({"brightness": n}), None);
            }
            return true;
        }
        let (done, skipped) = match brightness::change(pick, change) {
            Ok(r) => r,
            Err(e) => {
                let miss = format!("System: {e}");
                self.step_hud(&miss, 2500);
                self.miss_hud(&miss, 2500);
                return false;
            }
        };
        let Some(&level) = done.first() else {
            let one = skipped.len() == 1;
            let miss = if one { "System: this screen can't change its brightness" } else { "System: no screen here can change its brightness" };
            self.step_hud(miss, 2500);
            self.miss_hud(miss, 2500);
            return false;
        };
        if !skipped.is_empty() {
            self.step_hud(&format!("Brightness: skipped {}", skipped.join(", ")), 2500);
        }
        self.give(step, json!({"brightness": level}), None);
        true
    }

    // Media's mic (mutes or unmutes the default microphone; gives `muted`, Yes or No) and output (`device`: an output's
    // id, "" or next: the one after the default). Their status pill says what came of it (media::mic, media::output); a
    // miss changes nothing and the pill goes on, as the other media actions' do.
    fn sound_device_step(&mut self, step: &Value, action: &str) -> bool {
        let dry = self.ctx.dry;
        if action == "mic" {
            if dry {
                self.note("Would mute or unmute the mic");
                return true;
            }
            match media::mic(self.ctx.dial) {
                Ok(muted) => self.give(step, json!({"muted": if muted { "Yes" } else { "No" }}), None),
                Err(miss) => self.miss_hud(&miss, 1500),
            }
        } else {
            let device = field(&step["device"]);
            let device = device.trim();
            if dry {
                match media::output_name(device) {
                    Ok(Some(name)) => self.note(&format!("Would switch the sound to {name}")),
                    Ok(None) => self.note("Would switch the sound to the next output"),
                    Err(miss) => {
                        self.fail();
                        self.note(&miss);
                    }
                }
                return true;
            }
            if let Err(miss) = media::output(device, self.ctx.dial) {
                self.miss_hud(&miss, 1500);
            }
        }
        self.hud = "media".into(); // they show their own status pill
        true
    }

    // System's Wi-Fi or Bluetooth: `radio` wifi (missing) or bluetooth turned on, off or the other way (`turn`, toggle
    // missing), through Windows' radios (core/radio.rs, waited for on this worker); the status pill says "Wi-Fi off" or why not
    fn wireless_step(&mut self, step: &Value) -> bool {
        let Some(kind) = radio::Kind::read(step["radio"].as_str()) else {
            self.step_hud("System: unknown radio", 2500);
            return false;
        };
        let Some(act) = radio::Act::read(step["turn"].as_str()) else {
            self.step_hud("System: unknown radio command", 2500);
            return false;
        };
        if self.ctx.dry {
            self.note(&radio::dry_line(kind, act));
            return true;
        }
        match radio::set(kind, act) {
            Ok(on) => {
                self.step_hud(&format!("{} {}", kind.name(), if on { "on" } else { "off" }), 1500);
                true
            }
            Err(e) => {
                self.step_hud(&e, 2500);
                self.miss_hud(&e, 2500);
                false
            }
        }
    }

    // Ask me: its choices (yes / no, or the options) as pills in a ring at the cursor; the pick is `choice`, and yes / no
    // then goes on as an If does. No pick (Escape, a click elsewhere, the run's stop, ASK_WAIT) ends the pill quietly. Try
    // it takes the first choice and says so. boxed: a Render element came right before, which shows what it asks about: its
    // box stays while the ring is open and goes with it (ASK_WAIT and a bit: the ring's own end hides it, this only bounds it).
    fn ask_step(&mut self, step: &Value, depth: u32, boxed: bool) -> Flow {
        if step["mode"] == "type" {
            return Ok(self.type_step(step));
        }
        let yesno = step["mode"] == "yesno";
        let options: Vec<String> = if yesno {
            vec!["Yes".into(), "No".into()]
        } else {
            let all = step["options"].as_array().into_iter().flatten();
            all.map(|o| text::expand_vars(&field(o), &self.ctx.vars, false).trim_matches(WS).to_string())
                .filter(|o| !o.is_empty())
                .take(pure::SLOTS.len())
                .collect()
        };
        if options.is_empty() {
            self.fail();
            self.step_hud("Input: no choices", 2500);
            return Ok(false);
        }
        let pick = if self.ctx.dry {
            0
        } else {
            if boxed {
                self.command(json!({"cmd": "mark-hold", "ms": (ASK_WAIT + Duration::from_secs(1)).as_millis() as u64}));
            }
            let pick = self.ask(&options, yesno);
            if boxed {
                self.command(json!({"cmd": "unmark"}));
            }
            match pick {
                Some(n) => n,
                None => {
                    self.quiet = true;
                    return Ok(false);
                }
            }
        };
        self.give(step, json!({"choice": options[pick]}), None);
        if yesno {
            return self.outcome(step, pick == 0, depth, &format!("Took {}", options[pick]), " (Try it doesn't ask)");
        }
        self.note(&format!("Took {}, the first choice (Try it doesn't ask)", clip(&options[0], 80)));
        Ok(true)
    }

    // Input's Type it: the prompt bar opens mid-run with the step's `question` (a template) and the pill waits for what's
    // sent; gives `text` and, when it has one, its first `number` (pure::first_number). Closed without sending, the run's
    // stop or TYPE_WAIT: the pill ends quietly. Try it doesn't ask: it gives nothing and says so.
    fn type_step(&mut self, step: &Value) -> bool {
        let question = self.text(step, "question", "").trim_matches(WS).to_string();
        if self.ctx.dry {
            self.note(&format!("Would ask “{}” (Try it doesn't ask)", clip(if question.is_empty() { "Type it" } else { &question }, 80)));
            return true;
        }
        let (tx, rx) = mpsc::channel();
        let id = ASK_N.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some((_, old)) = TYPING.lock().unwrap_or_else(|e| e.into_inner()).replace((id, tx.clone())) {
            let _ = old.send(None);
        }
        let stop = move || {
            let _ = tx.send(None);
        };
        let text = self.ctx.cancel.on_cancel(stop).and_then(|hook| {
            self.show_hud("", 0);
            // listen: Listen right away, the bar listens as it opens (voice input)
            send(CoreMsg::Command(json!({"cmd": "ask-bar", "ask": id, "hint": question, "listen": step["listen"] == true})));
            let text = rx.recv_timeout(TYPE_WAIT).ok().flatten();
            self.ctx.cancel.remove(hook);
            text
        });
        TYPING.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(a, _)| *a == id);
        let Some(text) = text.map(|t| t.trim_matches(WS).to_string()) else {
            send(CoreMsg::Command(json!({"cmd": "ask-bar-close", "ask": id})));
            self.quiet = true;
            return false;
        };
        let mut gives = json!({"text": text});
        if let Some(n) = pure::first_number(&text) {
            gives["number"] = json!(n);
        }
        self.give(step, gives, None);
        true
    }

    // The choices as a ring at the cursor (the core opens it: CoreMsg::Ask), waited for on this worker: a pick
    // (ask_answer), the ring gone, the run's stop or ASK_WAIT. None: no pick, and the ring goes.
    fn ask(&mut self, options: &[String], yesno: bool) -> Option<usize> {
        let (tx, rx) = mpsc::channel();
        let id = ASK_N.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(old) = asking().replace(Asking { id, tx: tx.clone() }) {
            let _ = old.tx.send(None);
        }
        let stop = move || {
            let _ = tx.send(None);
        };
        let pick = self.ctx.cancel.on_cancel(stop).and_then(|hook| {
            self.show_hud("", 0); // the chosen pill's busy status pill: the ring is where it was
            send(CoreMsg::Ask(ask_ring(&self.ctx.settings, &self.ctx.pill, id, options, yesno)));
            let pick = rx.recv_timeout(ASK_WAIT).ok().flatten();
            self.ctx.cancel.remove(hook);
            pick
        });
        asking().take_if(|a| a.id == id);
        if pick.is_none() {
            send(CoreMsg::Command(json!({"cmd": "ask-close", "ask": id})));
        }
        pick.filter(|&n| n < options.len())
    }

    // Read a file: a text file inside Documents, at most 200 KB, as `text`. Try it reads it too. Its contents are never
    // logged.
    fn readfile_step(&mut self, step: &Value) -> bool {
        let env = |n: &str| std::env::var(n).ok();
        let read = launch::append_roots()
            .map_err(|_| "Read a file: no Documents folder".to_string())
            .and_then(|roots| text::read_path(&field(&step["file"]), &self.ctx.vars, &|n: &str| self.paths.contains(n), &roots.documents, &env, &launch::real))
            .and_then(|path| launch::read_text(&path).map(|t| (path, t)));
        match read {
            Ok((path, text)) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.note(&format!("Read {name} ({} characters)", text.chars().count()));
                self.give(step, json!({"text": text}), None);
                true
            }
            Err(e) => {
                self.step_hud(&e, 3000);
                false
            }
        }
    }

    // "Find files": searches file search's index for the step's query (empty: what was typed, else the selection) and
    // opens the prompt bar on it with what it found under it (App's find mode, where typing searches again); it ends the
    // pill. Try it searches too and names the first few.
    fn files_step(&mut self, step: &Value) -> bool {
        if brand::LIGHT {
            self.fail();
            self.step_hud(&format!("{} has no file search", brand::NAME), 2500);
            return false;
        }
        let q = match field(&step["query"]) {
            t if t.trim_matches(WS).is_empty() => {
                if self.var("prompt").is_empty() {
                    self.var("selection")
                } else {
                    self.var("prompt")
                }
            }
            t => text::expand_vars(&t, &self.ctx.vars, false),
        };
        let q = q.trim_matches(WS).to_string();
        if q.is_empty() {
            self.fail();
            self.step_hud("Find files: nothing to look for", 1100);
            return false;
        }
        if self.ctx.bar.is_none() && !self.ctx.dry {
            self.step_hud("Finding files...", 1100);
        }
        let (bar, data, rank) = files::step_results(&self.ctx.settings, &q);
        // The bar it opens searches as you type: its reranker starts now
        if !self.ctx.dry {
            files::warm(&self.ctx.settings);
        }
        if self.ctx.cancel.is_cancelled() {
            return false;
        }
        if self.ctx.dry {
            let names: Vec<String> = data["files"].as_array().into_iter().flatten().take(3).map(|f| field(&f["name"])).collect();
            let n = data["files"].as_array().map_or(0, Vec::len);
            match data["state"].as_str() {
                Some("off") => self.note("File search is off (Settings → File search)"),
                Some("empty") => self.note("File search has no index yet"),
                Some("error") => self.note(&field(&data["error"])),
                _ if n == 0 => self.note("Would show: no files found"),
                _ => {
                    // What the query's words became: "Would show 3 files (PDF, Last week): …"
                    let said: Vec<String> = data["said"].as_array().into_iter().flatten().map(field).collect();
                    let said = if said.is_empty() { String::new() } else { format!(" ({})", said.join(", ")) };
                    self.note(&format!("Would show {n} file{}{said}: {}", if n == 1 { "" } else { "s" }, names.join(", ")))
                }
            }
            if data["state"] != "ok" {
                self.fail();
            }
            return false;
        }
        self.command(json!({"cmd": "files", "bar": bar, "query": q, "data": data}));
        // Its list is reranked as a typed search's is, once the bar shows it
        rank.start();
        self.quiet = true; // handed to the Find files bar
        false
    }

    // Adds text (default {selection}) and a line break to a file
    fn append_step(&mut self, step: &Value) -> bool {
        let mut entry = self.text(step, "text", "{selection}");
        if entry.trim_matches(WS).is_empty() {
            self.step_hud("Nothing to save", 1100);
            return false;
        }
        let env = |n: &str| std::env::var(n).ok();
        let path = launch::append_roots()
            .and_then(|roots| text::append_path(&field(&step["file"]), &self.ctx.vars, &|n: &str| self.paths.contains(n), &roots, &env, &launch::real));
        let path = match path {
            Ok(p) => p,
            Err(e) => {
                let ms = if e == "Append: no file chosen" { 1100 } else { 3000 };
                self.step_hud(&e, ms);
                return false;
            }
        };
        if truthy(&step["stamp"]) {
            let (date, time) = launch::today();
            entry = format!("{date} {time}  {entry}");
        }
        if self.ctx.dry {
            self.note(&format!("Would add the text to {}: {}", launch::display(&path), clip(&entry, 200)));
            return true;
        }
        if let Err(e) = launch::append(&path, &entry) {
            self.step_hud(&format!("Append: {}", first(&e, 50)), 3000);
            return false;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.step_hud(&format!("Saved to {name}"), 1100);
        true
    }

    // Save as a file: the text (`text`, default {selection}), or with `from` "clipboard" the copied picture (else the copied
    // text), as a new file named `name` (default Note.txt; text::save_name) in the folder open in Explorer at the press
    // (`folder` missing) or Documents ("documents"), never over a file (text::save_path). Text that is one picture reference,
    // or what a model made (lone), saves that; a model's gets Mark-of-the-Web. Gives `path`. With `open`, it then opens the
    // file, or shows it in its folder (N77).
    fn savefile_step(&mut self, step: &Value) -> bool {
        let clipboard = step["from"] == "clipboard";
        let held = if clipboard { None } else { self.lone(&field(&step["text"]), "Save as a file") };
        if let Some(Held::Missing(why)) = held.as_ref().filter(|_| !self.ctx.dry) {
            self.step_hud(why, 3000);
            return false;
        }
        let made = matches!(held, Some(Held::Picture { made: true, .. } | Held::File(..)));
        let picture = held.is_some() || (clipboard && screen::has_clipboard_picture());
        let saving = match &held {
            Some(h) => h.saving(),
            None if picture => text::Saving::Picture,
            None => text::Saving::Text,
        };
        let text = match (picture, clipboard) {
            (true, _) => String::new(),
            (false, true) => launch::clipboard_text(),
            (false, false) => self.text(step, "text", "{selection}"),
        };
        if !picture && text.trim_matches(WS).is_empty() {
            self.step_hud("Save as a file: nothing to save", 1100);
            return false;
        }
        let name = self.text(step, "name", "Note.txt");
        let documents = step["folder"] == "documents";
        if self.ctx.dry {
            return match text::save_name(&name, saving) {
                Ok(name) => {
                    self.note(&format!("Would save {name} in {}", if documents { "Documents" } else { "the folder open in Explorer" }));
                    true
                }
                Err(e) => {
                    self.step_hud(&e, 3000);
                    false
                }
            };
        }
        let Ok(roots) = launch::append_roots() else {
            self.step_hud("Save as a file: no Documents folder", 3000);
            return false;
        };
        let folder = if documents { Ok(Some(roots.documents.clone())) } else { launch::explorer_folder(self.ctx.press.target, &self.ctx.cancel) };
        let folder = match folder {
            Ok(Some(folder)) => folder,
            _ if self.ctx.cancel.is_cancelled() => return false,
            Ok(None) => {
                self.step_hud("Save as a file: no Explorer folder was open", 3000);
                return false;
            }
            Err(e) => {
                self.step_hud(&format!("Save as a file: {e}"), 3000);
                return false;
            }
        };
        let saved = text::save_path(&name, saving, &folder, &roots, &launch::real, &|p: &std::path::Path| p.exists()).and_then(|path| {
            let jpeg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"));
            let written = if let Some(Held::File(file, _)) = &held {
                launch::copy_new(&file.path, &path).map_err(|e| first(&e, 50))
            } else {
                let bytes = match (held, picture, jpeg) {
                    (Some(held), _, true) => held.into_png().and_then(|png| screen::to_jpeg(&png)),
                    (Some(held), _, false) => held.into_png(),
                    (None, false, _) => Ok(text.into_bytes()),
                    (None, true, true) => screen::clipboard_picture(),
                    (None, true, false) => screen::clipboard_png(),
                };
                bytes.and_then(|b| launch::write_new(&path, &b).map_err(|e| first(&e, 50)))
            };
            if made && written.is_ok() {
                crate::saveas::mark(&path);
            }
            written.map(|_| path).map_err(|e| format!("Save as a file: {e}"))
        });
        match saved {
            Ok(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.step_hud(&format!("Saved {name}"), 1100);
                self.give(step, json!({"path": launch::display(&path)}), None);
                if truthy(&step["open"]) {
                    if let Err(e) = launch::open_or_show(&path) {
                        self.step_hud(&format!("Open: {}", first(&e, 50)), 3000);
                    }
                }
                true
            }
            Err(e) => {
                self.step_hud(&e, 3000);
                false
            }
        }
    }

    // API call: `method` (any case; GET when missing or another) to an http(s) `url` (values URL-encoded, as open's) with `headers`
    // ("Name: value" lines, text::api_headers) and `body` (never for GET; references JSON-escaped in a JSON body,
    // text::api_body), never following a redirect (T1). Gives `status`,
    // `text` (the reply; a 2xx past API_MAX fails the step) and, from a 2xx JSON reply, each path of `fields` under its key (text::api_keys).
    // Never logs the URL, headers, body or reply: they can hold keys and the selection (N3, N38). Try it never sends, a GET
    // either (a webhook or a bot acts on one), and only describes it (N31).
    // A key it names ({key.<name>}, N84) is filled in only here, at send time, from a copy of the vars kept for this one
    // request, once every such key is there and is for the request's host; Try it reads none, only whether each is there
    // and for the host the URL names with the keys left empty. A model's key goes only in a header or the URL, never the
    // body (provider::body_key_refused): a provider's own, or a named key to a model's host, which may hand it back
    // rewritten, past text::scrub.
    fn api_step(&mut self, step: &Value) -> bool {
        // (any case: a hand-written "post" must never become a GET that loses its body)
        let method = match field(&step["method"]).trim().to_ascii_uppercase().as_str() {
            m @ ("POST" | "PUT" | "PATCH" | "DELETE") => m.to_string(),
            _ => "GET".to_string(),
        };
        let (url, headers, body) = (field(&step["url"]), field(&step["headers"]), if method == "GET" { String::new() } else { field(&step["body"]) });
        let named = text::open_url(&url, &self.ctx.vars).and_then(|u| pure::split_url(&u).map(|p| p.host.to_string())).unwrap_or_default();
        if text::key_refs(&[&body]).iter().any(|name| provider::body_key_refused(name, &named)) {
            self.step_hud("API call: a model's key goes only in a header or the address", 3000);
            return false;
        }
        let settings = self.ctx.settings.clone();
        let mut vars = self.ctx.vars.clone();
        let (mut hosts, mut secrets) = (Vec::new(), Vec::new());
        for name in text::key_refs(&[&url, &headers, &body]) {
            let found = if self.ctx.dry {
                provider::key_host(&settings, &name).ok_or_else(|| format!("API call: no key named {name}"))
            } else {
                provider::named_key(&settings, &name).map(|(value, host)| {
                    secrets.push(value.clone());
                    vars.insert(format!("key.{name}"), value);
                    host
                })
            };
            match found {
                Ok(host) => hosts.push((name, host)),
                Err(e) => {
                    self.step_hud(&e, 3000);
                    return false;
                }
            }
        }
        let url = text::open_url(&url, &vars).and_then(|u| pure::split_url(&u).map(|p| (p.host.to_string(), p.secure, u.clone())));
        let Some((host, secure, url)) = url else {
            self.step_hud("API call: not a web address", 2500);
            return false;
        };
        // the host, port aside, in any case
        if let Some((name, only)) = hosts.iter().find(|(_, h)| !h.eq_ignore_ascii_case(&host)) {
            let why = if only.is_empty() { format!("API call: the key {name} has no host") } else { format!("API call: the key {name} is only for {only}") };
            self.step_hud(&why, 3000);
            return false;
        }
        // a key never crosses the network in the clear; this PC's own servers may take plain http
        if !hosts.is_empty() && !secure && !["127.0.0.1", "localhost", "::1"].iter().any(|h| host.eq_ignore_ascii_case(h)) {
            self.step_hud("API call: a key goes only over https", 3000);
            return false;
        }
        let headers = match text::api_headers(&headers, &vars) {
            Ok(h) => h,
            Err(e) => {
                self.step_hud(&e, 3000);
                return false;
            }
        };
        if self.ctx.dry {
            self.note(&format!("Would send {method} to {host}"));
            return true;
        }
        let body = text::api_body(&body, &vars);
        let deadline = Instant::now() + API_WAIT;
        let sent = {
            let headers: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
            let req = crate::http::Request {
                headers: &headers,
                body: body.as_bytes(),
                deadline: Some(self.deadline().map_or(deadline, |d| d.min(deadline))),
                cancel: Some(&self.ctx.cancel),
                // a 2xx reply past it fails, never cut (a cut JSON reply gives no fields); another status's is the first MB
                max_body: API_MAX,
                ..crate::http::Request::new(&method, &url)
            };
            crate::http::send(&req, None)
        };
        let res = match sent {
            Ok(r) => r,
            Err(_) if self.ctx.cancel.is_cancelled() => return false,
            Err(e) => {
                let why = match e {
                    crate::http::Error::Deadline => "no answer in time".to_string(),
                    crate::http::Error::TooLarge => format!("the reply is over {} MB", API_MAX >> 20),
                    _ => format!("couldn't reach {host}"),
                };
                self.step_hud(&format!("API call: {why}"), 3000);
                return false;
            }
        };
        let (ok, reply) = (res.ok(), res.body);
        // a reply that echoes a key the request carried gives it without (N84): a later step could send it anywhere
        let cancelled = || self.ctx.cancel.is_cancelled();
        let text = text::scrub(&String::from_utf8_lossy(&reply), &secrets, &cancelled);
        let mut fields = json!({"status": res.status, "text": text});
        if let Some(json) = serde_json::from_slice::<Value>(&reply).ok().filter(|_| ok) {
            let paths: Vec<String> = step["fields"].as_array().into_iter().flatten().map(field).collect();
            for (key, path) in text::api_keys(&paths).into_iter().zip(&paths) {
                if let Some(v) = text::api_value(&json, path) {
                    fields[key] = text::scrub(&v, &secrets, &cancelled).into();
                }
            }
        }
        self.give(step, fields, None);
        if !ok {
            self.step_hud(&format!("API call · {}", res.status), 3000);
            return false;
        }
        true
    }

    // A step's `files`: a template of paths (default {files}, the selected files) read by text::file_list. None: one is on
    // a network share, or there are none (said on the HUD after the step's `title`)
    fn step_paths(&mut self, step: &Value, title: &str) -> Option<Vec<PathBuf>> {
        match text::file_list(&self.text(step, "files", "{files}")) {
            Ok(files) if files.is_empty() => self.step_hud(&format!("{title}: no files selected"), 1100),
            Ok(files) => return Some(files),
            Err(e) => self.step_hud(&format!("{title}: {e}"), 3000),
        }
        None
    }

    // Rename files: the files (step_paths) by a pattern (`how` missing: `pattern`, default {name}), a replace (`find`,
    // `replace`, `regex`) or an Ask AI's names (`names`, default {result}), each in its own folder and never over a file
    // (text::rename_plan, launch::rename); `action` "undo" renames the last rename back. Gives `names`, every file's name
    // after it.
    fn rename_step(&mut self, step: &Value) -> bool {
        if step["action"] == "undo" {
            return self.undo_rename();
        }
        let Some(files) = self.step_paths(step, "Rename files") else { return false };
        let (find, with, names) = (field(&step["find"]), field(&step["replace"]), self.text(step, "names", "{result}"));
        // the pattern's own tokens stay for rename_plan; other references are filled in
        let mut vars = self.ctx.vars.clone();
        for k in ["name", "n", "date", "ext"] {
            vars.remove(k);
        }
        let pattern = Some(field(&step["pattern"])).filter(|p| !p.is_empty()).unwrap_or_else(|| "{name}".into());
        let pattern = text::expand_vars(&pattern, &vars, false);
        let pattern_way = matches!(step["how"].as_str(), None | Some(""));
        let start = if pattern_way && pattern.contains("{n}") {
            let Some(n) = self.number(step, "start", ("Rename files", "Start at"), (0.0, 1e9), 1.0, 1.0) else { return false };
            n.round() as u64
        } else {
            1
        };
        let how = match step["how"].as_str() {
            None | Some("") => text::Renaming::Pattern(&pattern, start),
            Some("replace") => text::Renaming::Replace { find: &find, with: &with, regex: truthy(&step["regex"]) },
            Some("ai") => text::Renaming::Names(&names),
            Some(_) => {
                self.step_hud("Rename files: unknown way to rename", 2500);
                return false;
            }
        };
        let (pairs, names) = match text::rename_plan(&files, &how, &self.var("date"), &|p: &std::path::Path| p.exists()) {
            Ok(plan) => plan,
            Err(e) => {
                self.step_hud(&e, 3000);
                return false;
            }
        };
        let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let files_n = |n: usize| format!("{n} file{}", if n == 1 { "" } else { "s" });
        if self.ctx.dry {
            if pairs.is_empty() {
                self.note("Would rename no files");
            } else {
                let shown: Vec<String> = pairs.iter().take(2).map(|(old, new)| format!("{} → {}", name(old), name(new))).collect();
                let more = if pairs.len() > 2 { ", …" } else { "" };
                self.note(&format!("Would rename {}: {}{more}", files_n(pairs.len()), shown.join(", ")));
            }
            self.give(step, json!({"names": names.join("\n")}), None);
            return true;
        }
        let mut done = Vec::new();
        for (old, new) in &pairs {
            if launch::rename(old, new).is_err() {
                break;
            }
            done.push((old.clone(), new.clone()));
        }
        let renamed = done.len();
        if renamed > 0 {
            *last_rename() = done;
        }
        if renamed < pairs.len() {
            self.step_hud(&format!("Rename files: {} couldn't be renamed", name(&pairs[renamed].0)), 3000);
            return false;
        }
        self.step_hud(&if renamed == 0 { "Renamed no files".to_string() } else { format!("Renamed {}", files_n(renamed)) }, 1100);
        self.give(step, json!({"names": names.join("\n")}), None);
        true
    }

    // Rename files' undo: the last rename back (launch::undo_renames), then forgotten
    fn undo_rename(&mut self) -> bool {
        let n = last_rename().len();
        if n == 0 {
            self.step_hud("Rename files: nothing to undo", 1100);
            return false;
        }
        let files_n = format!("{n} file{}", if n == 1 { "" } else { "s" });
        if self.ctx.dry {
            self.note(&format!("Would undo the last rename ({files_n})"));
            return true;
        }
        let back = launch::undo_renames(&std::mem::take(&mut *last_rename()));
        if back < n {
            self.step_hud(&format!("Rename files: {back} of {files_n} went back"), 3000);
            return false;
        }
        self.step_hud(&format!("Undid the last rename ({files_n})"), 1100);
        true
    }

    // Convert images: each picture of the files (step_paths) as a PNG or JPEG (`format`; `quality` 1-100), its size kept,
    // its longest side at most `px` (`resize` "long", 16-10000), `pct` % (`resize` "pct", 1-400): pure::resized, or the
    // size of the picture `like` names, its edges cut (`resize` "same"). Written beside it as "name (converted).png", never
    // over a file; a file that isn't a picture is skipped. Gives `paths`. `files` that is one picture alone (lone) instead
    // gives a picture, as a generating step's, in memory (N42): a PNG whatever `format` says.
    fn convert_step(&mut self, step: &Value) -> bool {
        let dry = self.ctx.dry;
        let held = match self.lone(&field(&step["files"]), "Convert images") {
            Some(Held::Missing(why)) if !dry => {
                self.step_hud(&why, generate::ERROR_MS);
                return false;
            }
            Some(h @ (Held::File(..) | Held::Would(_))) if h.what() != "a picture" => {
                self.step_hud(&format!("Convert images: {} isn't a picture", h.what()), generate::ERROR_MS);
                return false;
            }
            held => held,
        };
        if held.is_none() && self.words_of_a_maker(&field(&step["files"])) {
            self.step_hud("Convert images: the model made no picture", generate::ERROR_MS);
            return false;
        }
        let files = match held {
            Some(_) => Vec::new(),
            None => match self.step_paths(step, "Convert images") {
                Some(files) => files,
                None => return false,
            },
        };
        // its numbers: a number or a value from data (Exec::number), clamped
        let num = |x: &mut Self, k: &str, label: &str, (min, max): (f64, f64), def: f64| {
            x.number(step, k, ("Convert images", label), (min, max), def, 1.0).map(|n| n.round() as u32)
        };
        let resize = match step["resize"].as_str() {
            Some("same") => {
                let size = self.like_size(step);
                if size.is_none() && !(dry && self.like_would(step)) {
                    self.step_hud("Convert images: the picture it should match didn't run", generate::ERROR_MS);
                    return false;
                }
                // (none: Try it, which only names the picture)
                let (w, h) = size.unwrap_or((1, 1));
                if !pure::pixels_fit(w, h) {
                    self.step_hud("Convert images: the picture it should match is too big", generate::ERROR_MS);
                    return false;
                }
                pure::Resize::Cover(w, h)
            }
            Some("long") => {
                let Some(px) = num(self, "px", "Longest side", (16.0, 10000.0), 1920.0) else { return false };
                pure::Resize::Long(px)
            }
            Some("pct") => {
                let Some(pct) = num(self, "pct", "Scale", (1.0, 400.0), 50.0) else { return false };
                pure::Resize::Pct(pct)
            }
            _ => pure::Resize::Keep,
        };
        let (encoding, ext, shown) = match step["format"].as_str() {
            Some("jpg") if held.is_none() => {
                let Some(q) = num(self, "quality", "Quality", (1.0, 100.0), 90.0) else { return false };
                (screen::Encoding::Jpeg(q as f32 / 100.0), "jpg", "JPG")
            }
            _ => (screen::Encoding::Png, "png", "PNG"),
        };
        let pictures_n = |n: usize| format!("{n} picture{}", if n == 1 { "" } else { "s" });
        let like = matches!(resize, pure::Resize::Cover(..)).then(|| self.like_named(step));
        if dry {
            if held.is_some() {
                self.note(
                    &like.map_or(format!("Would convert {} to {shown}", pictures_n(1)), |name| format!("Would resize the picture to the size of {name}")),
                );
                let id = field(&step["id"]);
                self.would.insert(id.clone(), "a picture");
                self.last_made = Some(id);
                return true;
            }
            let n = files.iter().filter(|f| screen::is_picture(f)).count();
            if n == 0 {
                self.step_hud("Convert images: none of the files is a picture", 3000);
                return false;
            }
            self.note(
                &like.map_or(format!("Would convert {} to {shown}", pictures_n(n)), |name| format!("Would resize {} to the size of {name}", pictures_n(n))),
            );
            return true;
        }
        if let Some(held) = held {
            return self.convert_held(step, held, resize);
        }
        let (mut paths, mut too_big) = (Vec::new(), None);
        for file in &files {
            if self.ctx.cancel.is_cancelled() {
                return false;
            }
            let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let made = match resize {
                pure::Resize::Cover(w, h) => screen::convert_cover(file, encoding, (w, h)),
                _ => screen::convert(file, encoding, |w, h| pure::resized(w, h, resize)),
            };
            let bytes = match made {
                Ok(screen::Converted::Bytes(bytes)) => bytes,
                Ok(screen::Converted::NotPicture) => continue,
                Ok(screen::Converted::TooBig) => {
                    too_big.get_or_insert(name);
                    continue;
                }
                Err(_) => {
                    self.step_hud(&format!("Convert images: {name} couldn't be converted"), 3000);
                    return false;
                }
            };
            let (Some(dir), Some(stem)) = (file.parent(), file.file_stem()) else { continue };
            let out = dir.join(pure::free_name(&format!("{} (converted).{ext}", stem.to_string_lossy()), |n| dir.join(n).exists()));
            if let Err(e) = launch::write_new(&out, &bytes) {
                self.step_hud(&format!("Convert images: {}", first(&e, 50)), 3000);
                return false;
            }
            paths.push(launch::display(&out));
        }
        if paths.is_empty() {
            self.step_hud(&too_big.map_or("Convert images: none of the files is a picture".into(), |n| format!("Convert images: {n} is too big")), 3000);
            return false;
        }
        self.step_hud(&format!("Converted {}", pictures_n(paths.len())), 1100);
        self.give(step, json!({"paths": paths.join("\n")}), None);
        true
    }

    // Convert images of one picture alone: what comes out goes where a generating step's picture does (take_made), so every
    // reader of a lone reference takes it; {result} stands for it. It stays a model's only if it was one: a Screenshot's
    // stays out of an answer page (N42).
    fn convert_held(&mut self, step: &Value, held: Held, resize: pure::Resize) -> bool {
        let made = matches!(held, Held::Picture { made: true, .. });
        let (png, jpeg) = match held.into_png().and_then(|png| screen::convert_picture(&png, resize)) {
            Ok(screen::Converted::Bytes(png)) => match generate::picture_datum(png) {
                Ok(datum) => datum,
                Err(_) => {
                    self.step_hud("Convert images: the picture couldn't be converted", generate::ERROR_MS);
                    return false;
                }
            },
            Ok(_) => {
                self.step_hud("Convert images: the picture is too big", generate::ERROR_MS);
                return false;
            }
            Err(_) => {
                self.step_hud("Convert images: the picture couldn't be converted", generate::ERROR_MS);
                return false;
            }
        };
        let id = field(&step["id"]);
        self.shot_bmps.insert(id.clone(), png);
        self.shot_jpegs.insert(id.clone(), jpeg);
        if made {
            self.made.insert(id.clone());
        }
        self.last_made = Some(id);
        self.step_hud("Converted 1 picture", 1100);
        true
    }

    // The px of the picture Convert images' `like` names: a Screenshot's area (its JPEG is scaled into Jev's limits), a
    // made picture's own; empty, the latest Screenshot. None: there's no such picture (yet).
    fn like_size(&self, step: &Value) -> Option<(u32, u32)> {
        let like = field(&step["like"]);
        let area = match lone_ref(&like) {
            Some(LoneRef::Picture("")) => self.ctx.shot.as_ref().map(|s| s.area),
            Some(LoneRef::Picture(id)) => self.shots.get(id).copied(),
            None if like.trim().is_empty() => self.ctx.shot.as_ref().map(|s| s.area),
            _ => None,
        };
        let size = match area {
            Some([left, top, right, bottom]) => Some(((right - left) as u32, (bottom - top) as u32)),
            None => match self.lone(&like, "") {
                Some(Held::Picture { png: Some(png), .. }) => screen::picture_size(&png),
                _ => None,
            },
        };
        size.filter(|&(w, h)| w > 0 && h > 0)
    }

    // Try it: `like` names what it won't make, a region it won't drag or a picture it won't generate
    fn like_would(&self, step: &Value) -> bool {
        let like = field(&step["like"]);
        let steps = pill_steps(&self.ctx.pill);
        let before = || steps.iter().take_while(|s| s["id"] != step["id"]);
        let region = |s: &&&Value| s["type"] == "screenshot" && s["capture"] == "region";
        match lone_ref(&like) {
            Some(LoneRef::Picture("")) => before().any(|s| region(&s)),
            None if like.trim().is_empty() => before().any(|s| region(&s)),
            Some(LoneRef::Picture(id)) if before().any(|s| s["id"] == id && region(&s)) => true,
            Some(_) => matches!(self.lone(&like, ""), Some(Held::Would("a picture"))),
            None => false,
        }
    }

    // Try it's name for that picture, as the editor's data say it: two Screenshots are told apart by a number (base.js dataNo)
    fn like_named(&self, step: &Value) -> String {
        let like = field(&step["like"]);
        let id = match lone_ref(&like) {
            Some(LoneRef::Picture(id) | LoneRef::Answer(id)) => id.to_string(),
            Some(LoneRef::Result) => self.last_made.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let steps = pill_steps(&self.ctx.pill);
        match steps.iter().find(|s| s["id"] == id.as_str()).and_then(|s| s["type"].as_str()) {
            Some("ai") => "Generated picture".into(),
            Some("convert") => "Converted picture".into(),
            _ => {
                let shots: Vec<_> = steps.iter().filter(|s| s["type"] == "screenshot").collect();
                let no = shots
                    .iter()
                    .position(|s| s["id"] == id.as_str())
                    .map_or_else(|| steps.iter().take_while(|s| s["id"] != step["id"]).filter(|s| s["type"] == "screenshot").count(), |i| i + 1);
                if shots.len() > 1 {
                    format!("Screenshot {no}")
                } else {
                    "Screenshot".into()
                }
            }
        }
    }

    // --- Jev ---

    // An Ask AI question from before it (id "", Ask Jev's Check): {decision} and {confidence} as Jev says them ("Not sure",
    // "97%"), and the fields it gives, its decision as Yes or No (unsure counts as no, as its lanes do) and how sure it
    // was of its verdict, a whole percent (pure::percent); None: no answer
    fn jev_fields(&mut self, vars: &Map<String, Value>, answer: Option<&Value>) -> Option<Value> {
        for (k, v) in vars {
            self.ctx.vars.insert(k.clone(), field(v));
        }
        let a = answer.filter(|a| a.is_object())?;
        let decision = if a["text"] == "Yes" { "Yes" } else { "No" };
        Some(json!({"decision": decision, "confidence": pure::percent(a["p"].as_f64().unwrap_or(0.0))}))
    }

    // Jev's verdict in the status pill: its answer, how sure, its tone. Try it shows nothing: its line
    // says it.
    fn jev_show(&mut self, a: &Value) {
        if self.ctx.cancel.is_cancelled() || self.ctx.dry {
            return;
        }
        let (text, pct, tone) = (field(&a["text"]), field(&a["pct"]), field(&a["tone"]));
        self.hud = text.clone();
        self.command(json!({"cmd": "hud", "text": "Jev:", "ms": 4000, "verdict": text, "pct": pct, "tone": tone, "pill": self.ctx.pill["id"]}));
    }

    // A prompt bar still waiting for Jev, or showing a message no Stop waited on, turns into the waiting answer panel (after
    // Enter on Jev's answer it already has)
    fn jev_bar_pass(&mut self) {
        if self.jev_bar || std::mem::take(&mut self.in_bar) {
            self.jev_bar = false;
            self.command(json!({"cmd": "jev-pass"}));
        }
    }

    // A chat panel Ask AI (shows_answer; once the answer step): answers::answer_step's turn in the chat panel (the prompt
    // bar's waiting panel, else one at the cursor), then, once its answer is in, the steps after it with it as `answer`.
    // A turn that ends without one (an error or Stop: the panel says so) or a stopped run ends the pill quietly.
    fn panel_ai_step(&mut self, step: &Value) -> Flow {
        self.answered = true;
        self.jev_bar_pass(); // e.g. a lane that skipped the Jev step: the bar becomes the answer panel first
        let checked = self.step_model(step).and_then(|p| {
            let makes = generate::makes(provider::provider_of(&p), p["model"].as_str().unwrap_or(""));
            Some((self.panel_shots(step, &p, &makes)?, makes))
        });
        let Some((shots, makes)) = checked else {
            self.command(json!({"cmd": "cancel-search"})); // the bar may have become the waiting panel
            return Ok(false);
        };
        let generates = makes.route.generates();
        let done = answers::answer_step(&mut self.ctx, step, shots, makes)?;
        // the panel shows the turn: no busy status pill beside it while it runs
        self.hud.clear();
        self.show_hud("", 1100);
        let took = self.took_answer(step, &done)?;
        if took && generates {
            self.note_only_wrote(step);
        }
        Ok(took)
    }

    // A chat panel turn's checks (its files, as they're sent by answers::answer_step), and the Screenshots that go with it:
    // a generating model's (step_shots), which also needs something to make; a writing model's turn sends none. None: the
    // status pill says why.
    fn panel_shots(&mut self, step: &Value, preset: &Value, makes: &generate::Makes) -> Option<Vec<Vec<u8>>> {
        if let generate::Route::Refused(why) = makes.route {
            self.step_hud(why, generate::ERROR_MS);
            return None;
        }
        if !makes.route.generates() {
            return self.step_files(step, preset).map(|_| Vec::new());
        }
        let shots: Vec<Vec<u8>> = self.step_shots(makes).into_iter().map(<[u8]>::to_vec).collect();
        let files = self.files_with_shots(step, preset, shots.iter().map(Vec::len).collect())?;
        let a = answers::asking(step, &self.ctx.vars, !files.is_empty(), !self.ctx.press.files.is_empty());
        if generate::nothing_to_send(&self.text(step, "instruction", ""), &answers::making_message(&a), &files, shots.len()) {
            self.step_hud("No text selected", 1100);
            return None;
        }
        Some(shots)
    }

    // The chat panel turn's answer as `answer` and what it made, as a generating step gives them, so a Paste after it takes
    // the picture with the panel on; none (an error or Stop: the panel says so, the turn tells them apart only there) ends
    // the pill quietly, with no end sound
    fn took_answer(&mut self, step: &Value, done: &mpsc::Receiver<answers::Answered>) -> Flow {
        let Some(answered) = answer_text(done, &self.ctx.cancel) else {
            self.quiet = true;
            return Ok(false);
        };
        if let Err(e) = self.take_made(step, model::Reply { text: answered.text, outputs: answered.made, ..Default::default() }) {
            self.step_hud(&first(&e, 60), 3000);
            return Ok(false);
        }
        Ok(true)
    }

    // --- Ask AI that decides: an ai step with questions (docs/jev-and-find-on-screen.md) ---

    // Every question about what it looks at (its `input`: a text, or a Screenshot's picture) in one request to Jev, the
    // only model that answers questions. Each answered question gives its answer (new ids: `q`, `q_confidence`; a
    // question from before Ask AI, id "", the old keys); one that fails gives nothing and the pill goes on, unless every
    // one failed (the status pill says why, the pill ends). With exactly one question, a yes/no one, its answer's lane runs,
    // then the pill goes on. A quick one (Answer it, before the AI's answer) passes to the AI instead, past the If after it
    // that reads only its answers (run_steps): with nothing typed or selected, in a follow-up of a recent conversation (Jev
    // hasn't the conversation) and when it can't answer. A Find by text is answered on this PC (text_find) and gives what
    // Jev's Find would; a step with only those sends nothing to Jev.
    fn ask_ai_step(&mut self, step: &Value, depth: u32) -> Flow {
        struct Asked {
            id: String,
            key: String, // its id in the request ("q" for "")
            name: String,
            levels: Vec<String>,
            answer: Option<Result<jev::Answer, String>>, // None: in the request
        }
        if quick(step) {
            if !self.ctx.dry {
                drop_pending(); // a newer question: Enter on an older answer doesn't count
            }
            // a follow-up runs its If's no lane first, as Answer it ran its "not sure" one
            let why = if format!("{}{}", self.var("prompt"), self.var("selection")).trim_matches(WS).is_empty() {
                Some("nothing was typed or selected")
            } else {
                self.ctx.cont.as_ref().map(|_| "a follow-up")
            };
            if let Some(why) = why {
                self.note(&format!("Didn't ask ({why}), so the pill went on"));
                self.passed = Some((field(&step["id"]), why == "a follow-up"));
                return Ok(true);
            }
        }
        let model = field(&step["model"]);
        let list = text::questions(step).cloned().unwrap_or_default();
        if model.is_empty() {
            return self.ask_ai_fails(step, "Ask AI: choose a model");
        }
        // a model on this PC answered yes/no questions once; only Jev does now (store.rs from_check_model)
        if model != "jev" {
            return self.ask_ai_fails(step, "Ask AI: only Jev answers questions; pick Jev as the Model");
        }
        if list.is_empty() {
            return self.ask_ai_fails(step, "Ask AI: add a question");
        }
        let settings = self.ctx.settings.clone();
        let own = if list.iter().any(by_text) {
            match self.find_picture(step) {
                Ok(p) => p,
                Err(e) => return self.ask_ai_fails(step, &e),
            }
        } else {
            None
        };
        let (input, area, shot) = if list.iter().all(by_text) {
            // nothing goes to Jev: no input to send
            let (area, shot) = own.as_ref().map_or((None, None), |(_, area, shot)| (*area, shot.clone()));
            (jev::Input::Text(String::new()), area, shot)
        } else {
            match self.ai_input(step) {
                Ok(i) => i,
                Err(e) => return self.ask_ai_fails(step, &e),
            }
        };
        let mut words = None; // the picture's words and size, read once for every Find by text
        let lanes = text::one_yes_no(step);
        // Sure at, the one yes/no question's (a percent)
        let sure = &step["sure"];
        let sure = if lanes { sure.as_f64().or_else(|| sure.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(80.0) / 100.0 } else { 0.5 };
        let mut ask = jev::Ask { input, questions: Vec::new(), assets: Vec::new() };
        let mut asked = Vec::new();
        for (i, q) in list.iter().enumerate() {
            let id = field(&q["id"]);
            let key = if id.is_empty() { "q".to_string() } else { id.clone() };
            let name = Some(field(&q["name"]).trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Question {}", i + 1));
            let (levels, answer) = if by_text(q) {
                (Vec::new(), Some(self.text_find(q, &name, own.as_ref().map(|o| o.0.as_slice()), &mut words)))
            } else {
                match self.ai_question(q, &key, &name, &ask.input) {
                    Ok(question) => {
                        let levels = if let jev::Kind::Rate(l) = &question.kind { l.clone() } else { Vec::new() };
                        ask.questions.push(question);
                        (levels, None)
                    }
                    Err(e) => (Vec::new(), Some(Err(e))),
                }
            };
            asked.push(Asked { id, key, name, levels, answer });
        }
        ask.assets = match ai_pictures(step, &ask.questions) {
            Ok(a) => a,
            Err(e) => return self.ask_ai_fails(step, &e),
        };
        let cancel = self.ctx.cancel.clone();
        let mut answers: std::collections::BTreeMap<String, Result<jev::Answer, String>> = Default::default();
        // every question refused: nothing to send
        if !ask.questions.is_empty() {
            // a prompt bar that waits for the answer shows Jev at work itself
            if !self.jev_bar {
                self.step_hud("Jev...", 1100);
            }
            // a picture takes longer to send and read; text alone (Answer it's) has Jev's own 15 s
            let budget = if matches!(ask.input, jev::Input::Picture(_)) || !ask.assets.is_empty() { jev::BOX_BUDGET } else { jev::BUDGET };
            let deadline = self.deadline().map_or(Instant::now() + budget, |d| d.min(Instant::now() + budget));
            answers = match jev::ask_ai(&settings, &ask, deadline, Some(&cancel)) {
                Ok(a) => a,
                Err(e) => return self.ask_ai_fails(step, &e),
            };
        }
        if self.ctx.cancel.is_cancelled() {
            return Ok(false);
        }
        let (mut fields, mut lines, mut errors) = (Map::new(), Vec::new(), Vec::new());
        let (mut read, mut of, mut lost, mut found_line) = (None, None, false, None);
        for a in &mut asked {
            let answer = a.answer.take().unwrap_or_else(|| answers.remove(&a.key).unwrap_or_else(|| Err("Jev: no answer to this question".into())));
            // a question from before Ask AI keeps its step's old keys ({sN.decision}, {sN.spot}, sN.confidence)
            let (value_key, conf_key) =
                if a.id.is_empty() { ("decision".to_string(), "confidence".to_string()) } else { (a.id.clone(), format!("{}_confidence", a.id)) };
            let mut put = |value: &str, conf: u32| {
                fields.insert(value_key.clone(), value.into());
                fields.insert(conf_key.clone(), conf.into());
                lines.push(format!("{} · {value} {conf}%", a.name));
            };
            match answer {
                Ok(jev::Answer::YesNo { p_yes, .. }) => {
                    let r = jev::yes_no(p_yes, sure);
                    if a.id.is_empty() {
                        let vars: Map<String, Value> =
                            [("decision".to_string(), r["text"].clone()), ("confidence".to_string(), r["pct"].clone())].into_iter().collect();
                        fields.extend(self.jev_fields(&vars, Some(&r)).and_then(|f| f.as_object().cloned()).unwrap_or_default());
                        lines.push(format!("{} · {} {}", a.name, field(&r["text"]), field(&r["pct"])));
                    } else {
                        put(if r["text"] == "Yes" { "Yes" } else { "No" }, pure::percent(r["p"].as_f64().unwrap_or(0.0)) as u32);
                    }
                    read = Some(r);
                }
                Ok(jev::Answer::SortInto { choice, confidence, .. }) => put(&choice, confidence),
                Ok(jev::Answer::Rate { level, confidence, .. }) => put(a.levels.get(level).map_or("", String::as_str), confidence),
                Ok(jev::Answer::Find { found: true, edges: Some(edges), confidence }) => {
                    let found = jev::Found { edges, confidence: f64::from(confidence.unwrap_or(0)) / 100.0 };
                    let conf = pure::percent(found.confidence);
                    let spot = found_spot(&found, area);
                    if a.id.is_empty() {
                        fields.extend(found_fields(&found, area).as_object().cloned().unwrap_or_default());
                    } else {
                        let mut f = json!({});
                        f[format!("{}_found", a.id)] = "Yes".into();
                        f[conf_key.as_str()] = conf.into();
                        if let Some(spot) = spot {
                            give_spot(&mut f, &a.id, spot);
                        }
                        fields.extend(f.as_object().cloned().unwrap_or_default());
                    }
                    self.ctx.vars.insert("box".into(), found.var());
                    of = Some(shot.clone().filter(|_| area.is_some()).map_or(Value::Null, Value::from));
                    lines.push(match spot {
                        Some([x, y, w, h]) => format!("{} · {w}×{h} at {x}, {y}", a.name),
                        None => format!("{} · Found {conf}%", a.name),
                    });
                    found_line = Some(format!("Found · Confidence {conf}%"));
                }
                Ok(jev::Answer::Find { .. }) => {
                    fields.insert(if a.id.is_empty() { "found".into() } else { format!("{}_found", a.id) }, "No".into());
                    of = of.or_else(|| Some(shot.clone().filter(|_| area.is_some()).map_or(Value::Null, Value::from)));
                    lines.push(format!("{} · Not found", a.name));
                    lost = true;
                }
                Err(e) => {
                    let line = if e.starts_with("Ask AI") { e } else { format!("{} · {e}", a.name) };
                    lines.push(line.clone());
                    errors.push(line);
                }
            }
        }
        // a quick one answers only with every answer (its Ifs read them all), as Answer it read a missing one as no
        if errors.len() == asked.len() || (quick(step) && !errors.is_empty()) {
            return self.ask_ai_fails(step, &errors[0]);
        }
        self.give(step, Value::Object(fields), of);
        if let Some(r) = read.filter(|_| lanes) {
            // its lane runs, then the pill goes on (a Stop in the lane ends it); not sure goes the no way
            let lane = field(&r["lane"]);
            if self.ctx.dry {
                let then = self.then_line(step, &lane, depth);
                self.note(&format!("{}, {then}", jev::try_line(&r)));
            }
            return self.run_lane(step, &lane, depth);
        }
        if asked.len() > 1 {
            let n = asked.len();
            let head = if errors.is_empty() { format!("Answered {n} questions") } else { format!("Answered {} of {n} questions", n - errors.len()) };
            self.note(&format!("{head}\n{}", lines.join("\n")));
        } else if let Some(line) = found_line.or_else(|| (!lost).then(|| lines.concat())) {
            self.note(&line);
        }
        if lost {
            // not found: the pill ends (ifNotFound "stop", the default) or goes on ("continue"), as Find on screen's
            if step["ifNotFound"] == "continue" {
                if asked.len() == 1 {
                    self.note("Not found on screen");
                }
                return Ok(true);
            }
            self.fail();
            self.step_hud("Not found on screen", 2500);
            return Ok(false);
        }
        Ok(true)
    }

    // An Ask AI step that couldn't ask, or got no answer: the status pill says why (Try it: its line) and the pill ends;
    // a quick one gives nothing and the pill goes on past its If to the AI (the bar becomes its panel), as Answer it's
    // error did
    fn ask_ai_fails(&mut self, step: &Value, e: &str) -> Flow {
        self.fail();
        self.step_hud(&first(e, 80), 3000);
        if !quick(step) {
            return Ok(false);
        }
        self.passed = Some((field(&step["id"]), false));
        if let Some(i) = self.entry.filter(|_| self.ctx.dry) {
            self.ctx.trace[i].text.push_str(", so the pill went on");
        }
        self.jev_bar_pass();
        Ok(true)
    }

    // What an Ask AI step looks at: its `input` (empty: {selection}, and with nothing selected what was typed, as Ask
    // Jev read it) as text, or a picture: {sN.picture}, that Screenshot's; {picture} (Find on screen's before Ask AI),
    // the run's Screenshot, else an attached image. With the Screenshot's area and id (a Find's spot is on it). Several
    // inputs (a list of templates) are texts only, each a field by its name (input_name); the empty ones are left out (a
    // quick one's selection with nothing typed is `typed_text`).
    fn ai_input(&self, step: &Value) -> Result<(jev::Input, Option<[i32; 4]>, Option<String>), String> {
        if let Some(list) = step["input"].as_array().filter(|l| l.len() > 1) {
            let mut fields: Vec<(String, String)> = Vec::new();
            for (i, t) in list.iter().map(field).enumerate() {
                let t = t.trim();
                if t == "{picture}" || t.strip_prefix('{').and_then(|r| r.strip_suffix(".picture}")).is_some() {
                    return Err("Ask AI: a picture is looked at on its own".into());
                }
                let (name, looked) = (input_name(t, i), text::expand_vars(t, &self.ctx.vars, false));
                if !looked.trim_matches(WS).is_empty() && !fields.iter().any(|(k, _)| *k == name) {
                    fields.push((name, looked));
                }
            }
            if fields.is_empty() {
                return Err("Ask AI: no text to look at".into());
            }
            // a quick one with nothing typed asks about the selection: it goes as `typed_text`, which its wording names
            if quick(step) && !fields.iter().any(|(k, _)| k == "typed_text") {
                if let Some(f) = fields.iter_mut().find(|(k, _)| k == "selected_text") {
                    f.0 = "typed_text".into();
                }
            }
            return Ok((jev::Input::Fields(fields), None, None));
        }
        let t = one_input(step);
        let t = t.as_str();
        let picture = |bytes: Vec<u8>| jev::Input::Picture(jev::Picture { bytes, format: jev::Format::Jpeg });
        if let Some(id) = t.strip_prefix('{').and_then(|r| r.strip_suffix(".picture}")).filter(|id| text::is_step_id(id)) {
            let jpeg = self.shot_jpegs.get(id).ok_or("Ask AI: its Screenshot didn't run")?;
            let area = self.shots.get(id).copied();
            if too_thin(jpeg, area) {
                return Err(THIN.into());
            }
            return Ok((picture(jpeg.clone()), area, Some(id.to_string())));
        }
        if t == "{picture}" {
            if let Some(shot) = &self.ctx.shot {
                if too_thin(&shot.jpeg, Some(shot.area)) {
                    return Err(THIN.into());
                }
                return Ok((picture(shot.jpeg.clone()), Some(shot.area), self.shot_id.clone()));
            }
            let path = self.attached_image().ok_or("Ask AI: add a Screenshot action first")?;
            return Ok((picture(screen::image_jpeg(&path).map_err(|e| format!("Ask AI: {e}"))?), None, None));
        }
        let mut looked = text::expand_vars(t, &self.ctx.vars, false);
        if t == "{selection}" && looked.trim_matches(WS).is_empty() {
            looked = self.var("prompt");
        } else if t == "{prompt}" && looked.trim_matches(WS).is_empty() {
            looked = self.var("selection"); // nothing typed: the selection, as Answer it read it
        }
        if looked.trim_matches(WS).is_empty() {
            return Err("Ask AI: no text to look at".into());
        }
        Ok((jev::Input::Text(looked), None, None))
    }

    // A Find by text's picture: the one ai_input looks at, at its own size (a Screenshot's pixels, Shot::bmp, else its
    // JPEG; the attached image's file), with that Screenshot's area and id. None: the step looks at text.
    fn find_picture(&self, step: &Value) -> Result<Option<(Vec<u8>, Option<[i32; 4]>, Option<String>)>, String> {
        if step["input"].as_array().is_some_and(|l| l.len() > 1) {
            return Ok(None);
        }
        let t = one_input(step);
        if let Some(id) = t.strip_prefix('{').and_then(|r| r.strip_suffix(".picture}")).filter(|id| text::is_step_id(id)) {
            let bytes = self.shot_bmps.get(id).or_else(|| self.shot_jpegs.get(id)).ok_or("Ask AI: its Screenshot didn't run")?;
            return Ok(Some((bytes.clone(), self.shots.get(id).copied(), Some(id.to_string()))));
        }
        if t == "{picture}" {
            if let Some(shot) = &self.ctx.shot {
                return Ok(Some((shot.bmp.clone().unwrap_or_else(|| shot.jpeg.clone()), Some(shot.area), self.shot_id.clone())));
            }
            let path = self.attached_image().ok_or("Ask AI: add a Screenshot action first")?;
            return read_picture(&path, PICTURE_MAX).map(|bytes| Some((bytes, None, None))).map_err(|e| format!("Ask AI: {e}"));
        }
        Ok(None)
    }

    // A Find by text's answer: its wording (as Jev's Find reads it) among the words Windows' OCR reads in the picture, in
    // the user's languages (`words`: read once a step, with the picture's size); found, its box as the picture's
    // fractions, sure. OCR runs in the helper, the picture over its pipe (N53, N42); no word or wording is logged (N3).
    fn text_find(
        &self,
        q: &Value,
        name: &str,
        picture: Option<&[u8]>,
        words: &mut Option<Result<(Vec<pure::OcrWord>, (u32, u32)), String>>,
    ) -> Result<jev::Answer, String> {
        let picture = picture.ok_or_else(|| format!("Ask AI · {name}: Find needs a picture to look at"))?;
        let what = self.wording(q, true);
        if what.is_empty() {
            return Err(format!("Ask AI · {name}: no question"));
        }
        let read = words.get_or_insert_with(|| {
            let langs = crate::core::route::user_languages(&self.ctx.settings);
            let read = files::picture_words(picture, &langs, &self.ctx.cancel).map_err(|e| match e {
                files::PictureError::NoRecognizer => "Find: Windows has no text recognition for your languages",
                files::PictureError::Unreadable => "Find: the picture couldn't be read",
                files::PictureError::NoAnswer => "Find: text recognition didn't answer",
            });
            read.and_then(|w| screen::picture_size(picture).map(|size| (w, size)).ok_or("Find: the picture couldn't be read")).map_err(String::from)
        });
        let (found, (w, h)) = match read {
            Ok((words, size)) => (pure::find_words(words, &what), *size),
            Err(e) => return Err(e.clone()),
        };
        let at = |v: f32, of: u32| (f64::from(v) / f64::from(of)).clamp(0.0, 1.0);
        Ok(match found {
            Some([x, y, bw, bh]) => jev::Answer::Find { found: true, edges: Some([at(y, h), at(y + bh, h), at(x, w), at(x + bw, w)]), confidence: Some(100) },
            None => jev::Answer::Find { found: false, edges: None, confidence: None },
        })
    }

    // One question of an Ask AI step as Jev gets it (`key`: its id in the request), its wording, yes / no means, choices'
    // descriptions and levels filled in. Err: why it isn't asked, naming it.
    fn ai_question(&self, q: &Value, key: &str, name: &str, input: &jev::Input) -> Result<jev::Question, String> {
        let fill = |v: &Value| text::expand_vars(&field(v), &self.ctx.vars, false).trim_matches(WS).to_string();
        let some = |s: String| Some(s).filter(|s| !s.is_empty());
        let list = |k: &str| q[k].as_array().cloned().unwrap_or_default();
        let kind = match q["kind"].as_str() {
            Some("yesno") => jev::Kind::YesNo { yes_means: some(fill(&q["yes"])), no_means: some(fill(&q["no"])) },
            Some("sort") => jev::Kind::SortInto(
                list("choices")
                    .iter()
                    .filter_map(|c| some(field(&c["name"]).trim().to_string()).map(|name| jev::Choice { name, description: some(fill(&c["about"])) }))
                    .collect(),
            ),
            Some("rate") => jev::Kind::Rate(list("levels").iter().map(fill).filter(|l| !l.is_empty()).collect()),
            Some("find") => jev::Kind::Find,
            _ => return Err(format!("Ask AI · {name}: not a kind of question it asks")),
        };
        let wording = self.wording(q, matches!(kind, jev::Kind::Find));
        if wording.is_empty() {
            return Err(format!("Ask AI · {name}: no question"));
        }
        let question = jev::Question { id: key.into(), wording, kind };
        match jev::question_problem(&question, input) {
            Some(why) => Err(format!("Ask AI · {name}: {why}")),
            None => Ok(question),
        }
    }

    // A question's wording, its data filled in; a Find's empty one (from before Ask AI, {prompt}) looks for what was
    // typed, else the selection, as Find on screen did
    fn wording(&self, q: &Value, find: bool) -> String {
        let wording = text::expand_vars(&field(&q["text"]), &self.ctx.vars, false).trim_matches(WS).to_string();
        if !wording.is_empty() || !find {
            return wording;
        }
        [self.var("prompt"), self.var("selection")].iter().map(|t| t.trim_matches(WS)).find(|t| !t.is_empty()).unwrap_or_default().to_string()
    }

    // --- Find on screen: Screenshot, Find on screen, Render element (docs/jev-and-find-on-screen.md) ---

    // Screenshot: what its "capture" says (missing: the monitor under the cursor; "window": the window that was active at
    // the press; "all": every screen), kept in memory for the steps after it (StepCtx::shot): Find on screen, an
    // ai step, Render element's fractions. Rondell's status pill and red box go first, so neither is in it. Try it takes it
    // too, with the Settings window out of the picture (SettingsAway), and gives its thumbnail.
    fn screenshot_step(&mut self, step: &Value) -> bool {
        let _late = LateHold::new(); // to the step's end: a second Screenshot right after it shows no pill between them
        let region = step["capture"] == "region";
        let (area, what) = match step["capture"].as_str() {
            Some("window") => (screen::Area::Window(self.ctx.press.target), "the active window"),
            Some("all") => (screen::Area::All, "all screens"),
            Some("region") => (screen::Area::All, "the region you dragged"),
            _ => (screen::Area::Cursor, "the screen under the cursor"),
        };
        // A region I drag: the screen picker; Try it never opens it (N31)
        if region && self.ctx.dry {
            self.note("Would let you drag a region");
            return true;
        }
        // Read text, a Find by text and a Copy, Paste, Save or Convert of the picture take the pixels at their own size
        let finds_text = pill_steps(&self.ctx.pill).iter().any(|s| text::questions(s).is_some_and(|qs| qs.iter().any(by_text)));
        let copies = pill_steps(&self.ctx.pill).iter().any(|s| takes_own_size(s));
        let keep = finds_text || copies || pill_has_step(&self.ctx.pill, "readtext");
        let shot = if region {
            match self.pick(crate::picker::Mode::Region) {
                Some(crate::picker::Picked::Region { area, bgra }) => screen::region_of(area, &bgra, keep),
                _ => {
                    self.quiet = true; // cancelled: the pill ends quietly
                    return false;
                }
            }
        } else {
            send(CoreMsg::Command(json!({"cmd": "unmark"})));
            self.show_hud("", 0);
            let _away = self.ctx.dry.then(SettingsAway::new); // (held to the end of the block)
            if !self.ctx.cancel.sleep(SHOT_WAIT) {
                return false;
            }
            screen::capture(area, keep)
        };
        match shot {
            Ok(shot) => {
                self.note(&format!("Took a screenshot of {what}"));
                let [left, top, right, bottom] = shot.area;
                let mut fields = json!({"x": left, "y": top, "width": right - left, "height": bottom - top, "screen": screen::number(shot.area)});
                give_spot(&mut fields, "area", [left, top, right - left, bottom - top].map(i64::from));
                if let Some(picture) = self.ctx.dry.then(|| shot_picture(&shot)).flatten() {
                    fields["picture"] = picture;
                }
                self.give(step, fields, None);
                self.shot_id = Some(field(&step["id"])).filter(|id| !id.is_empty());
                if let Some(id) = &self.shot_id {
                    self.shots.insert(id.clone(), shot.area);
                    self.shot_order.push(id.clone());
                    self.shot_jpegs.insert(id.clone(), shot.jpeg.clone());
                    if let Some(bmp) = shot.bmp.as_ref().filter(|_| finds_text || copies) {
                        self.shot_bmps.insert(id.clone(), bmp.clone());
                    }
                }
                self.ctx.shot = Some(shot);
                true
            }
            Err(e) => {
                self.step_hud(&format!("Screenshot: {e}"), 3000);
                false
            }
        }
    }

    // The screen picker (picker.rs) for a region or a pixel: the screens are copied here first (the status pill and a
    // red box gone, as for a Screenshot) and shown frozen under it; the core opens it (cmd pick) and this worker waits for
    // the pick (pick_answer), the run's stop or PICK_WAIT. None: no pick, and the picker goes.
    fn pick(&mut self, mode: crate::picker::Mode) -> Option<crate::picker::Picked> {
        let _late = LateHold::new();
        send(CoreMsg::Command(json!({"cmd": "unmark"})));
        self.show_hud("", 0);
        if !self.ctx.cancel.sleep(SHOT_WAIT) {
            return None;
        }
        let Some(frame) = screen::grab_screens() else {
            self.step_hud("The screen couldn't be copied", 3000);
            return None;
        };
        let id = PICK_N.fetch_add(1, Ordering::Relaxed) + 1;
        crate::picker::stage(id, frame);
        let (tx, rx) = mpsc::channel();
        if let Some(old) = picking().replace(Picking { id, tx: tx.clone() }) {
            let _ = old.tx.send(None);
        }
        let stop = move || {
            let _ = tx.send(None);
        };
        let mode_name = if mode == crate::picker::Mode::Region { "region" } else { "point" };
        let picked = self.ctx.cancel.on_cancel(stop).and_then(|hook| {
            send(CoreMsg::Command(json!({"cmd": "pick", "mode": mode_name, "id": id})));
            let picked = rx.recv_timeout(PICK_WAIT).ok().flatten();
            self.ctx.cancel.remove(hook);
            picked
        });
        picking().take_if(|p| p.id == id);
        if picked.is_none() {
            send(CoreMsg::Command(json!({"cmd": "pick-close", "id": id})));
        }
        picked
    }

    // Read text: the text in a picture, by Windows' OCR in the user's languages, as `text`. The picture: the latest
    // Screenshot's (missing "picture"), the attached image ("attached") or the copied one ("copied"); handed to the
    // extraction helper over its pipe (N53, N42). Try it reads it too: it touches nothing outside Rondell.
    fn readtext_step(&mut self, step: &Value) -> bool {
        // Try it skipped a region Screenshot (N31): nothing to read, and nothing wrong
        let dragged = || pill_steps(&self.ctx.pill).iter().any(|s| s["type"] == "screenshot" && s["capture"] == "region");
        if self.ctx.dry && self.ctx.shot.is_none() && step["picture"].is_null() && dragged() {
            self.note("Would read the region you drag");
            return true;
        }
        let picture = match step["picture"].as_str() {
            Some("attached") => self.attached_image().ok_or_else(|| "no image is attached".to_string()).and_then(|p| read_picture(&p, PICTURE_MAX)),
            Some("copied") => screen::clipboard_picture(),
            _ => self.ctx.shot.as_ref().map(|s| s.bmp.clone().unwrap_or_else(|| s.jpeg.clone())).ok_or_else(|| "no Screenshot before it".to_string()),
        };
        let langs = crate::core::route::user_languages(&self.ctx.settings);
        let read = picture.and_then(|p| {
            crate::core::files::picture_text(&p, &langs, &self.ctx.cancel).map_err(|e| match e {
                crate::core::files::PictureError::NoRecognizer => {
                    "Windows has no text recognition for your languages: add a language in Settings › Time & language › Language & region".to_string()
                }
                crate::core::files::PictureError::Unreadable => "the picture couldn't be read".into(),
                crate::core::files::PictureError::NoAnswer => "text recognition didn't answer".into(),
            })
        });
        match read {
            Ok(text) => {
                let text = text.trim_end().to_string();
                self.note(&format!("Read {} characters", text.chars().count()));
                self.give(step, json!({"text": text}), None);
                true
            }
            Err(e) => {
                if !self.ctx.cancel.is_cancelled() {
                    self.step_hud(&format!("Read text: {e}"), 4000);
                }
                false
            }
        }
    }

    // Pick a color: a pixel clicked in the screen picker's loupe, as `hex`, `rgb` and `hsl`. Try it never opens the
    // picker (N31).
    fn pickcolor_step(&mut self, step: &Value) -> bool {
        if self.ctx.dry {
            self.note("Would let you pick a color on the screen");
            return true;
        }
        let Some(crate::picker::Picked::Point { rgb }) = self.pick(crate::picker::Mode::Point) else {
            self.quiet = true; // cancelled: the pill ends quietly
            return false;
        };
        let (hex, rgb, hsl) = pure::color_texts(rgb);
        self.note(&format!("Picked {hex}"));
        self.give(step, json!({"hex": hex, "rgb": rgb, "hsl": hsl}), None);
        true
    }

    // The last image file attached in the prompt bar, else copied in Explorer: what Find on screen sends without a
    // Screenshot step
    fn attached_image(&self) -> Option<std::path::PathBuf> {
        let image = |f: &&std::path::PathBuf| provider::file_type(f).0 == "image";
        self.ctx.files.iter().rev().find(image).or_else(|| self.ctx.press.files.iter().rev().find(image)).cloned()
    }

    // Render element (type "box"): a red box on the screen (mark.rs) where box_target says. Try it draws it too.
    fn show_box_step(&mut self, step: &Value) -> bool {
        let (b, area) = match self.box_target(step) {
            Ok(t) => t,
            Err(e) => {
                self.step_hud(e, 3000);
                return false;
            }
        };
        // Its look (pure::BoxStyle: missing = the defaults); the stroke and corners in logical px, scaled by the monitor's DPI
        let num = |k: &str| step[k].as_f64();
        let style = pure::BoxStyle::read(step["color"].as_str(), num("thickness"), num("radius"), step["animation"].as_str(), num("stays"));
        // The target, grown by the stroke's width: the stroke lies outside what it points at (pure::box_frame)
        let grow = |scale: f32| (style.thickness * scale).ceil() as i32;
        let min = |scale: f32| (crate::mark::MIN * scale).round() as i32;
        let placed = match area {
            None => {
                let (cx, cy) = (((b[0] + b[2]) / 2.0) as i32, ((b[1] + b[3]) / 2.0) as i32);
                screen::monitor_at(cx, cy).and_then(|(mon, scale)| pure::pixel_box(b, mon, min(scale), grow(scale)).map(|r| (r, scale)))
            }
            // the monitor the box's centre falls on (a window's, or one of every screen's) keeps it and gives its DPI
            Some(a) => {
                let at = |lo: f64, hi: f64, from: i32, to: i32| from + (((lo + hi) / 2.0).clamp(0.0, 1.0) * (to - from) as f64) as i32;
                screen::monitor_at(at(b[0], b[2], a[0], a[2]), at(b[1], b[3], a[1], a[3]))
                    .and_then(|(mon, scale)| pure::screen_box(b, a, mon, min(scale), grow(scale)).map(|r| (r, scale)))
            }
        };
        let Some((rect, scale)) = placed else {
            self.step_hud("Render element: not a box", 3000);
            return false;
        };
        let (r, g, bl) = style.color;
        send(CoreMsg::Command(json!({"cmd": "mark", "rect": rect, "color": [r, g, bl], "thickness": style.thickness * scale, "radius": style.radius * scale,
            "anim": style.anim.name(), "ms": style.stays_ms})));
        self.boxed = true;
        if self.ctx.dry {
            let what = if step["color"].as_str().is_some_and(|c| !c.is_empty()) { "a box" } else { "a red box" };
            if let Some([x, y, w, h]) = pure::px_rect(area.map_or(b, |a| pure::shot_px(b, a))) {
                self.note(&format!("Drew {what} at {x}, {y} ({w}×{h})"));
            }
        }
        true
    }

    // Where Render element draws: [left, top, right, bottom] and, for fractions, the area of the Screenshot they're of
    // (None: screen px). Its `where`: a spot (a template, normally a Find on screen's {sN.spot}, or a fixed one,
    // pure::parse_spot) in screen px. A step without one (not migrated, store.rs migrate_boxes) reads its X, Y, Width and
    // Height (templates, pure::xywh_box) in screen px (units "px", the default) or as fractions of a Screenshot ("shot":
    // `of`, that step's id, else the latest); one from before those (no `x`) its value (default {box}, pure::box_value) as
    // fractions of the run's Screenshot, or in screen px with units "px". Err: the status pill's text.
    fn box_target(&self, step: &Value) -> Result<([f64; 4], Option<[i32; 4]>), &'static str> {
        if step.get("where").is_some_and(|w| !w.is_null()) {
            let [l, t, w, h] = pure::parse_spot(&self.text(step, "where", "")).ok_or("Render element: no place to draw")?.map(|v| v as f64);
            return Ok(([l, t, l + w, t + h], None));
        }
        let fields = step.get("x").is_some_and(|x| !x.is_null());
        let (b, px) = if fields {
            let t = |k: &str| self.text(step, k, "");
            (pure::xywh_box(&t("x"), &t("y"), &t("width"), &t("height")), step["units"] != "shot")
        } else {
            (pure::box_value(&self.text(step, "value", "{box}")), step["units"] == "px")
        };
        let b = b.ok_or("Render element: not a box")?;
        if px {
            return Ok((b, None));
        }
        let area = match field(&step["of"]) {
            of if fields && !of.is_empty() => self.shots.get(&of).copied().ok_or("Render element: its Screenshot didn't run")?,
            _ => self.ctx.shot.as_ref().map(|s| s.area).ok_or("Render element: add a Screenshot action first")?,
        };
        Ok((b, Some(area)))
    }

    // Click: a point of its spot (`where`, as Render element's; `part`, moved `dx` right and `dy` down: pure::spot_point)
    // clicked with the left or right button, or double-clicked (button "double"). Try it only says where (N31). It gives
    // nothing.
    fn click_step(&mut self, step: &Value) -> bool {
        let Some(dx) = self.number(step, "dx", ("Click", "Move right"), (-1e4, 1e4), 0.0, 1.0) else { return false };
        let Some(dy) = self.number(step, "dy", ("Click", "Move down"), (-1e4, 1e4), 0.0, 1.0) else { return false };
        let at = pure::parse_spot(&self.text(step, "where", ""))
            .map(|s| pure::spot_point(s, step["part"].as_str().unwrap_or(""), dx.round() as i64, dy.round() as i64));
        let Some((x, y)) = at.and_then(|(x, y)| Some((i32::try_from(x).ok()?, i32::try_from(y).ok()?))) else {
            self.step_hud("Click: no place to click", 3000);
            return false;
        };
        let (button, count, how) = match step["button"].as_str() {
            Some("right") => (1, 1, "right"),
            Some("double") => (0, 2, "double"),
            _ => (0, 1, "left"),
        };
        if self.ctx.dry {
            self.note(&format!("Would {how} click at {x}, {y}"));
            return true;
        }
        // the status pill and a red box go first, so the click lands on what they covered
        send(CoreMsg::Command(json!({"cmd": "unmark"})));
        self.show_hud("", 0);
        if !self.ctx.cancel.sleep(SHOT_WAIT) {
            return false;
        }
        if let Err(e) = capture::click_at(x, y, button, count, keys::Mods::default()) {
            self.step_hud(&format!("Click: {e}"), 3000);
            return false;
        }
        true
    }

    // Note (notes.rs Notes::step): Add puts its `what` (note_add) at the end of the current note, a new one or a picked
    // one, shown as the sticky note, the panel or not at all; Open shows that note; Close closes the note window. The App
    // closes the note instead when the press was in it (the pill's hotkey again), and says in the status pill how it went.
    // The rows and the picture's copy are made here, on the worker (note_command). Try it only says what it would do
    // (N31). It gives nothing.
    fn note_step(&mut self, step: &Value) -> bool {
        let n = NoteStep::of(step);
        let add = if n.act == "add" {
            match self.note_add(&n.what) {
                Ok(a) => a,
                Err(e) => {
                    self.step_hud(&e, 3000);
                    return false;
                }
            }
        } else {
            NoteAdd::Nothing
        };
        if n.show == "none" && matches!(add, NoteAdd::Nothing) {
            self.step_hud("Note: nothing to add", 2500);
            return false;
        }
        if self.ctx.dry {
            let line = self.note_line(&n);
            self.note(&line);
            return true;
        }
        self.hud = "note".into(); // the App's status pill, not cleared here
        self.command(note_command(&n, add, &self.ctx.press));
        true
    }

    // What a note step's `what` adds (empty: the selection): the selected files (Explorer's), else the selected text as a
    // quote (Nothing: none); a Screenshot's picture ({sN.picture}; {picture}: the run's) or a model's (lone); else the
    // template's text as it is filled in (Nothing: blank). Err: the status pill's text.
    fn note_add(&self, what: &str) -> Result<NoteAdd, String> {
        let t = match what.trim() {
            "" => "{selection}",
            t => t,
        };
        if t == "{selection}" {
            if !self.ctx.press.files.is_empty() {
                return Ok(NoteAdd::Files(self.ctx.press.files.clone()));
            }
            let s = self.var("selection");
            return Ok(if s.trim_matches(WS).is_empty() { NoteAdd::Nothing } else { NoteAdd::Quote(s) });
        }
        match self.lone(t, "Note") {
            Some(Held::Picture { png: Some(png), converted: true, .. }) => return Ok(NoteAdd::Converted(png)),
            Some(Held::Picture { png: Some(png), made: true, .. }) => return Ok(NoteAdd::MadePicture(png)),
            Some(Held::Picture { jpeg, .. }) => return Ok(NoteAdd::Picture(jpeg)),
            Some(Held::File(file, mime)) => return Ok(NoteAdd::MadeFile(file, mime)),
            // Try it only says so (note_line): never made into a row
            Some(Held::Would(_)) => return Ok(NoteAdd::MadePicture(Vec::new())),
            Some(Held::Missing(why)) => return Err(why),
            None => {}
        }
        let text = text::expand_vars(t, &self.ctx.vars, false);
        Ok(if text.trim_matches(WS).is_empty() { NoteAdd::Nothing } else { NoteAdd::Text(text) })
    }

    // Try it's line: "Would add the selection to the current note", "Would add the AI answer to “Groceries” without
    // showing it", "Would open a new note in the panel", "Would close the note"
    fn note_line(&self, n: &NoteStep) -> String {
        if n.act == "close" {
            return "Would close the note".into();
        }
        let which = match n.note.as_str() {
            "current" => "the current note".to_string(),
            "new" => "a new note".to_string(),
            _ => match n.title.trim() {
                "" => "the note you picked".to_string(),
                t => format!("“{}”", clip(t, 40)),
            },
        };
        let how = match n.show {
            "panel" => " in the panel",
            "none" => " without showing it",
            _ => "",
        };
        match n.act {
            "open" => format!("Would open {which}{how}"),
            _ => format!("Would add {} to {which}{how}", self.named_what(&n.what)),
        }
    }

    // What a note step adds, said plainly: "the selection", a step's field as the editor's GIVES say it ("the AI
    // answer"), an Ask AI question's or a Set a value's name, else "the text"
    fn named_what(&self, what: &str) -> String {
        let t = what.trim();
        if t.is_empty() {
            return "the selection".into();
        }
        if !matches!(lone_ref(t), Some(LoneRef::Picture(_))) {
            if let Some(held) = self.lone(t, "Note") {
                return format!("the {}", held.what().trim_start_matches("a "));
            }
        }
        let Some(name) = t.strip_prefix('{').and_then(|r| r.strip_suffix('}')) else { return "the text".into() };
        let plain = match name {
            "selection" => Some("the selection"),
            "picture" => Some("the screenshot"),
            "prompt" => Some("what you typed"),
            "clipboard" => Some("the clipboard"),
            "result" => Some("the result"),
            _ => None,
        };
        if let Some(p) = plain {
            return p.into();
        }
        if let Some(named) = self.set_named(name).or_else(|| self.question_named(name)) {
            return named;
        }
        let given = name.split_once('.').filter(|(id, _)| text::is_step_id(id)).and_then(|(id, key)| {
            let st = pill_steps(&self.ctx.pill).into_iter().find(|s| s["id"] == id)?;
            let plain = match (st["type"].as_str()?, key) {
                ("ai", "answer") => "the AI answer",
                ("ai", "picture") => "the picture",
                ("screenshot", "picture") => "the screenshot",
                ("transform", "text") => "the changed text",
                ("readfile", "text") => "the file’s text",
                ("ask", "choice") => "your choice",
                ("window", "window") => "the window",
                ("set", "value") => return Some(field(&st["name"]).trim().to_string()).filter(|n| !n.is_empty()),
                _ => return None,
            };
            Some(plain.to_string())
        });
        given.unwrap_or_else(|| "the text".into())
    }

    // Waits on this worker for Enter on Jev's answer (true) or anything that drops it (false)
    fn park(&mut self) -> bool {
        let wake = CancelToken::new();
        let go = Arc::new(AtomicBool::new(false));
        if let Some(old) = pending().replace(Pending { wake: wake.clone(), go: go.clone() }) {
            old.wake.cancel();
        }
        let w = wake.clone();
        let hook = self.ctx.cancel.on_cancel(move || w.cancel());
        if let Some(id) = hook {
            wake.sleep(PARK_MAX);
            self.ctx.cancel.remove(id);
        }
        let mut p = pending();
        if p.as_ref().is_some_and(|p| Arc::ptr_eq(&p.go, &go)) {
            *p = None;
        }
        go.load(Ordering::Acquire)
    }
}

// --- The Settings page ---

// Settings → Rings → Build with agent. req: {id, preset: {provider, model}, system: [stable, volatile],
// message, schema, timeout}; the text goes back as it came, at low effort. A schema the provider rejects (a 400 about
// it) gets one more try as plain JSON within the same timeout. The reply is the page's agentBuilt.
pub fn agent_build(req: &Value, settings: &Value) -> Value {
    let p = &req["preset"];
    let preset = json!({
        "provider": p.get("provider").map(field).unwrap_or_else(|| "anthropic".into()),
        "model": field(&p["model"]),
        "effort": "low",
        "orDefault": true, // the Antigravity CLI's own default model when it doesn't have this one
    });
    let schema = match field(&req["schema"]) {
        s if s.is_empty() => "json".to_string(),
        s => s,
    };
    let timeout = req["timeout"].as_f64().or_else(|| req["timeout"].as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(100_000.0);
    let deadline = Instant::now() + Duration::from_millis(timeout.max(0.0) as u64);
    let message = field(&req["message"]);
    let mut res = model::request(settings, &preset, &req["system"], &message, &schema, &[], None, Some(deadline), None, &mut || {});
    // Gemini refuses a schema over its size limit with only "Request contains an invalid argument."
    let schema_refused = pattern::matches(r"i)schema|response_format|output_config|grammar|too complex|too many states|invalid argument", &res.detail);
    if res.text.is_empty()
        && schema != "json"
        && res.status == 400
        && deadline.saturating_duration_since(Instant::now()) > Duration::from_secs(5)
        && schema_refused
    {
        res = model::request(settings, &preset, &req["system"], &message, "json", &[], None, Some(deadline), None, &mut || {});
    }
    json!({"op": "agentBuilt", "id": req["id"], "text": res.text, "error": res.error, "status": res.status, "detail": res.detail, "retry": res.retry, "quota": res.quota})
}

// Settings → a pill's Try it. req: {id, pill (as edited), [sample] (the selection; absent: the clipboard,
// as with Settings in front nothing else is selected), [upTo] (a step's path: the run ends after it, and the lane steps
// on the path take its lanes), [prompt], [timeout] (ms for the whole run, a hard limit)}. ai (Ask AI, unless its model makes media: N31) and if steps
// really run, and so do Screenshot, a Find question and Render element (its box shows on screen); the steps that would
// change something only say what they would do, and the clipboard is only read ({clipboard}). The reply is the page's
// pillTried: a trace line per step that ran (lanes included, with what each gave), the final {result}, and the error
// when the run broke off. `kept`: the values Set a value keeps (paths::kept_file; None: none, a test's).
pub fn pill_try(req: &Value, settings: &Value, kept: Option<PathBuf>) -> Value {
    pill_try_on(req, settings, kept, launch::clipboard_text())
}

// A note step as it's saved (docs/notes.md), missing = add · the current note · the selection · the sticky
// note; `selection: false` from before Do (store.rs migrate_steps) is Open
struct NoteStep {
    act: &'static str,  // add | open | close
    note: String,       // current | new | a note's id
    title: String,      // noteTitle: the picked note's name, for Try it
    show: &'static str, // sticky | panel | none (Add only)
    what: String,
}

impl NoteStep {
    fn of(step: &Value) -> Self {
        let act = match step["do"].as_str() {
            Some("open") => "open",
            Some("close") => "close",
            None if step["selection"] == false => "open",
            _ => "add",
        };
        let note = match field(&step["note"]).trim() {
            "new" => "new".to_string(),
            id if pure::note_id_ok(id) => id.to_string(),
            _ => "current".to_string(),
        };
        let show = match step["show"].as_str() {
            Some("panel") => "panel",
            Some("none") if act == "add" => "none",
            _ => "sticky",
        };
        NoteStep { act, note, title: field(&step["noteTitle"]), show, what: field(&step["what"]) }
    }
}

// What a note step adds, found on the run's worker (note_add); files and a picture become rows in note_command
enum NoteAdd {
    Nothing,
    Files(Vec<PathBuf>),                       // the selected files
    Quote(String),                             // the selected text
    Text(String),                              // a step's text
    Picture(Vec<u8>),                          // a Screenshot's JPEG
    MadePicture(Vec<u8>),                      // a model's picture, a PNG
    Converted(Vec<u8>),                        // what a Convert images made, a PNG
    MadeFile(Arc<generate::MadeFile>, String), // a model's other output, and its type
}

// The note step's command (App: notes.rs Notes::step): {cmd, do, target}; but for Close also {note, show} and what it
// adds: `quote` (the selection) with `src` (the page's host, else the app's name), `text`, or `files` made here, on the
// run's worker (the selected files as shortcuts, a picture as a saved copy: notes_files, notes::made_json) with `hud`
// when some couldn't be added
fn note_command(n: &NoteStep, add: NoteAdd, press: &Press) -> Value {
    let mut c = json!({"cmd": "note", "do": n.act, "target": press.target});
    if n.act == "close" {
        return c;
    }
    c["note"] = n.note.clone().into();
    c["show"] = n.show.into();
    let (made, hud) = match add {
        NoteAdd::Nothing => return c,
        NoteAdd::Quote(q) => {
            c["quote"] = q.into();
            c["src"] = press.source.clone().unwrap_or_else(|| launch::app_name(press)).into();
            return c;
        }
        NoteAdd::Text(t) => {
            c["text"] = t.into();
            return c;
        }
        NoteAdd::Files(paths) => crate::notes_files::take(paths),
        NoteAdd::Picture(jpeg) => crate::notes_files::picture(&jpeg),
        NoteAdd::MadePicture(png) => crate::notes_files::picture_as(&png, "Generated.png", "png"),
        NoteAdd::Converted(png) => crate::notes_files::picture_as(&png, "Converted.png", "png"),
        NoteAdd::MadeFile(file, mime) => crate::notes_files::made_file(&file.path, &format!("Generated.{}", generate::ext_of(&mime))),
    };
    c["files"] = made.iter().map(crate::notes::made_json).collect();
    if let Some(h) = hud {
        c["hud"] = h.into();
    }
    c
}

// Try it's and Record's press: the page's sample as the selection, else (null) the clipboard's text, as with Settings in
// front nothing else is selected
fn sample_press(sample: &Value, clipboard: String) -> Press {
    let sample = if sample.is_null() { clipboard.clone() } else { field(sample) };
    let mut press = Press::empty(0);
    press.selection = sample.trim_matches(WS).to_string();
    press.clipboard = clipboard;
    press
}

// pill_try with the clipboard's text given (a test's own)
fn pill_try_on(req: &Value, settings: &Value, kept: Option<PathBuf>, clipboard: String) -> Value {
    let id = req["id"].clone();
    let pill = &req["pill"];
    if !pill.is_object() {
        return json!({"op": "pillTried", "id": id, "trace": [], "result": "", "error": "No pill to try"});
    }
    let mut press = sample_press(&req["sample"], clipboard);
    let link = text::selection_link(&press.selection);
    // what an Active window Screenshot takes: the window that was active before Settings
    press.target = crate::win::last_other_foreground();
    let mut ctx = StepCtx::new(pill.clone(), Arc::new(settings.clone()), press, CancelToken::new());
    ctx.vars.insert("prompt".into(), field(&req["prompt"]));
    ctx.vars.insert("link".into(), link);
    builtins(&mut ctx);
    // a dial tries one notch up
    if let Some(n) = dial_notch(pill) {
        ctx.vars.insert("scroll".into(), pure::plain_number(n));
    }
    let timeout = req["timeout"].as_i64().unwrap_or(100_000).max(0) as u64;
    ctx.dry = true;
    ctx.deadline = Some(Instant::now() + Duration::from_millis(timeout));
    let steps = pill["steps"].as_array().cloned().unwrap_or_default();
    let mut x = Exec::new(ctx, false);
    x.up_to = req["upTo"].as_array().filter(|p| !p.is_empty()).cloned();
    x.start_values(kept); // read only: a dry Set a value never writes
    let _ = x.run_steps(&steps, 1);
    let trace: Vec<Value> = x.ctx.trace.iter().map(trace_line).collect();
    json!({"op": "pillTried", "id": id, "trace": trace, "result": x.var("result"), "error": x.ctx.error})
}

// A trace line for the page: {step, text, ok, ms, path}, and `out` when the step gave something
fn trace_line(e: &TraceEntry) -> Value {
    let mut line = json!({"step": e.step, "text": e.text, "ok": e.ok, "ms": if e.ms == UNSET { 0 } else { e.ms }, "path": e.path});
    if let Some(out) = &e.out {
        line["out"] = out.clone();
    }
    line
}

// What a step gave, as Try it shows it (docs/data-flow.md). Never logged: a thumbnail is the screen, text may
// be the selection.
const OUT_TEXT_MAX: usize = 2000;

// {id, of, fields}: `id` the step's (null without one), `of` only when given, text cut to OUT_TEXT_MAX characters
fn step_out(id: &str, of: Option<Value>, mut fields: Value) -> Value {
    for v in fields.as_object_mut().into_iter().flat_map(|f| f.values_mut()) {
        if let Value::String(s) = v {
            *s = first(s, OUT_TEXT_MAX);
        }
    }
    let mut out = json!({"id": if id.is_empty() { Value::Null } else { id.into() }, "fields": fields});
    if let Some(of) = of {
        out["of"] = of;
    }
    out
}

// The ring an Ask me step shows: its choices as pills of the pill's colour (yes / no with a check and an x), in the look
// of the ring the pill is in (none: the globals'), its id ASK and the ask's number, each pill's that and its place
fn ask_ring(settings: &Value, pill: &Value, id: u64, options: &[String], yesno: bool) -> Value {
    let color = rings::pill_color(settings, pill);
    let items = options
        .iter()
        .enumerate()
        .map(|(i, o)| {
            json!({"id": format!("{ASK}{id}:{i}"), "label": o, "prompt": "", "search": false, "find": false, "icon": if yesno { ["check", "x"][i.min(1)] } else { "" },
                   "iconFile": "", "iconOnly": false, "color": color, "accept": null, "files": [], "jev": false, "route": false, "folder": "", "folderPick": null})
        })
        .collect();
    let ring = rings::ring_of_pill(settings, &field(&pill["id"])).unwrap_or(&Value::Null);
    let mut cmd = rings::ring_command(settings, ring, items);
    cmd["ring"] = format!("{ASK}{id}").into();
    // a question, not that ring: its hover sound, never its On open or On choose
    if let Some(s) = cmd["sound"].as_object_mut() {
        s.remove("open");
        s.remove("choose");
    }
    cmd
}

// A Screenshot's picture field: its thumbnail and the captured area's size. None: the thumbnail couldn't be made (the
// step still worked).
fn shot_picture(shot: &screen::Shot) -> Option<Value> {
    let thumb = screen::thumb(&shot.jpeg).ok().and_then(|t| crate::settings::b64_encode(&t))?;
    let [left, top, right, bottom] = shot.area;
    Some(json!({"thumb": format!("data:image/jpeg;base64,{thumb}"), "w": right - left, "h": bottom - top}))
}

// Find on screen's fields: found, the edges as fractions of the image, the box's confidence as a whole percent
// (pure::percent), and on a Screenshot (`area`) where that is in screen px (pure::px_rect: what Render element drew from
// the fractions) as its spot, and as x, y, width, height, which saved {sN.x} references still read
fn found_fields(found: &jev::Found, area: Option<[i32; 4]>) -> Value {
    let [top, bottom, left, right] = found.edges;
    let r = pure::round4;
    let mut f = json!({"found": "Yes", "left": r(left), "top": r(top), "right": r(right), "bottom": r(bottom), "confidence": pure::percent(found.confidence)});
    if let Some(spot @ [x, y, w, h]) = found_spot(found, area) {
        for (k, v) in [("x", x), ("y", y), ("width", w), ("height", h)] {
            f[k] = v.into();
        }
        give_spot(&mut f, "spot", spot);
    }
    f
}

// At startup and hourly (main.rs): Screenshot files an older Rondell left in %TEMP% (it wrote one for an ai step's
// request). Another copy's younger than 10 minutes may be a live request's (one ends within 300 s)
pub fn sweep_shots() {
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for e in dir.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(600));
        if old && other_shot(&e.file_name().to_string_lossy(), std::process::id()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// Exactly `Rondell.screenshot-<pid>-<n>.jpg` (an older Rondell's name) of a process other than `own`
fn other_shot(name: &str, own: u32) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let Some((pid, n)) = name.strip_prefix(crate::brand::SHOT_PREFIX).and_then(|r| r.strip_suffix(".jpg")).and_then(|r| r.split_once('-')) else {
        return false;
    };
    digits(pid) && digits(n) && pid.parse::<u32>().is_ok_and(|p| p != own)
}

// The largest attached picture read into memory (whole, then base64 in JSON for the helper, or sent to Jev), as file
// search's
const PICTURE_MAX: u64 = 50 << 20;

// An attached picture's bytes (Read text, Find by text); one over `max` isn't read
fn read_picture(path: &std::path::Path, max: u64) -> Result<Vec<u8>, String> {
    let unreadable = |_| "the attached image couldn't be read".to_string();
    if std::fs::metadata(path).map_err(unreadable)?.len() > max {
        return Err(format!("the attached image is over {} MB", max >> 20));
    }
    std::fs::read(path).map_err(unreadable)
}

// The pictures an Ask AI step's questions show (its `pics`, by the token their wording holds: {format, data} in base64),
// fitted into Jev's limits; one no question names is left out (TypeSafe refuses it)
fn ai_pictures(step: &Value, questions: &[jev::Question]) -> Result<Vec<(String, jev::Picture)>, String> {
    let said = |key: &str| {
        questions.iter().any(|q| {
            let mut texts = vec![q.wording.as_str()];
            match &q.kind {
                jev::Kind::YesNo { yes_means, no_means } => texts.extend(yes_means.iter().chain(no_means).map(String::as_str)),
                jev::Kind::SortInto(c) => texts.extend(c.iter().filter_map(|o| o.description.as_deref())),
                jev::Kind::Rate(l) => texts.extend(l.iter().map(String::as_str)),
                jev::Kind::Find => {}
            }
            texts.iter().any(|t| names_pic(t, key))
        })
    };
    let mut out = Vec::new();
    for (key, pic) in step["pics"].as_object().into_iter().flatten().filter(|(k, _)| !k.is_empty() && said(k)) {
        let bytes = qsguard::base64_decode(&field(&pic["data"])).ok_or("Ask AI: a picture in a question couldn't be read")?;
        let bytes = screen::fit_picture(&bytes).map_err(|e| format!("Ask AI: {e}"))?;
        out.push((key.clone(), jev::Picture { bytes, format: jev::Format::Jpeg }));
    }
    Ok(out)
}

// A wording names the picture `key` (rondel-pic-N) as a whole token, not as the start of another (rondel-pic-12 isn't
// rondel-pic-1), as state.js normAsk keeps them
fn names_pic(text: &str, key: &str) -> bool {
    text.match_indices(key).any(|(i, _)| !text[i + key.len()..].starts_with(|c: char| c.is_ascii_digit()))
}

// What an Ask AI step with one input (or a list of one) looks at: its template, empty = {selection}
fn one_input(step: &Value) -> String {
    let template = step["input"].as_array().and_then(|l| l.first()).map_or_else(|| field(&step["input"]), field);
    match template.trim() {
        "" => "{selection}".into(),
        t => t.into(),
    }
}

// An Ask AI input's field name in Jev's state when it looks at several (place `i`): what was typed `typed_text`, the
// selection `selected_text` (the names Answer it's wording uses), a step's datum by its key ({s2.answer}: `s2_answer`),
// another datum by its name, and any other template `text_N` (N its place from 1)
fn input_name(template: &str, i: usize) -> String {
    match template.trim().strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
        Some("prompt") => "typed_text".into(),
        Some("selection") => "selected_text".into(),
        Some(name) if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') => name.replace('.', "_"),
        _ => format!("text_{}", i + 1),
    }
}

// Where that is on a Screenshot (`area`) in screen px: x, y, width, height
fn found_spot(found: &jev::Found, area: Option<[i32; 4]>) -> Option<[i64; 4]> {
    let [top, bottom, left, right] = found.edges;
    area.and_then(|a| pure::px_rect(pure::shot_px([left, top, right, bottom], a)))
}

// Move to's places in Try it: "the left half of its screen"
fn place_words(place: &str) -> &str {
    match place {
        "left-half" => "left half",
        "right-half" => "right half",
        "left-third" => "left third",
        "centre-third" => "centre third",
        "right-third" => "right third",
        "top-left" => "top left quarter",
        "top-right" => "top right quarter",
        "bottom-left" => "bottom left quarter",
        _ => "bottom right quarter",
    }
}

// What Window gives: the window as one text, "Outlook · Inbox - Outlook" (the app alone when the title is empty or its
// name), and its parts beside it, `app` and `title` (the keys saved pills already read)
fn window_fields(app: &str, title: &str) -> Value {
    let whole = match (app.is_empty(), title.is_empty() || title == app) {
        (_, true) => app.to_string(),
        (true, false) => title.to_string(),
        (false, false) => format!("{app} · {title}"),
    };
    json!({"window": whole, "app": app, "title": title})
}

// A Run or Window program on a share or a mapped network drive, told without a connection: Try it doesn't look one up,
// as a look sends this PC's sign-in there
fn remote_program(command: &str) -> bool {
    let c = command.trim();
    files::thumbs::remote(c.strip_prefix('"').unwrap_or(c))
}

// A spot field `key` as a step gives it: its text, and its parts beside it (pure::spot_fields)
fn give_spot(f: &mut Value, key: &str, spot: [i64; 4]) {
    f[key] = pure::spot_text(spot).into();
    for (k, v) in pure::spot_fields(key, spot) {
        f[k.as_str()] = v.into();
    }
}

// Record and replay's Record (docs/actions-step.md): the pill's steps before the recorded one run for real, with Try it's
// sample (null: the clipboard, sample_press) as the selection, so the page or app is where the recording starts. `path` is the step's place in pill.steps ([i],
// [i, "yesSteps", j], …). The If / Jev steps whose lanes lead to it run without their lanes (the lane would run the
// recorded step itself) and their outcome doesn't stop the rest; any other step that stops ends what runs here, and so
// does `cancel` (Esc, the status pill, the page's stop: core::actions::stop). Err: no such step, or a step broke off.
pub fn run_before(pill: &Value, path: &Value, settings: Arc<Value>, sample: &Value, cancel: CancelToken) -> Result<(), String> {
    let steps = steps_before(pill, path).ok_or("That action isn't in the pill any more")?;
    let press = sample_press(sample, launch::clipboard_text());
    let link = text::selection_link(&press.selection);
    let mut ctx = StepCtx::new(pill.clone(), settings, press, cancel);
    ctx.vars.insert("link".into(), link);
    builtins(&mut ctx);
    let mut x = Exec::new(ctx, false);
    x.start_values(Some(paths::kept_file()));
    for (step, owner) in steps {
        if x.ctx.cancel.is_cancelled() {
            break;
        }
        if !x.run_steps(std::slice::from_ref(&step), 1)? && !owner {
            break;
        }
    }
    Ok(())
}

// (step, is the owner of a lane on the way), in run order; the owners without their lanes
fn steps_before(pill: &Value, path: &Value) -> Option<Vec<(Value, bool)>> {
    let parts = path.as_array()?;
    let mut list = pill["steps"].as_array()?;
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        let at = parts.get(i)?.as_u64()? as usize;
        if at >= list.len() {
            return None;
        }
        out.extend(list[..at].iter().map(|s| (s.clone(), false)));
        let Some(lane) = parts.get(i + 1) else { break };
        let lane = lane.as_str().filter(|l| matches!(*l, "yesSteps" | "noSteps"))?;
        let mut owner = list[at].clone();
        if let Some(o) = owner.as_object_mut() {
            o.remove("yesSteps");
            o.remove("noSteps");
        }
        out.push((owner, true));
        list = list[at][lane].as_array()?;
        i += 2;
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_loading_model_then_the_pills_label() {
        assert_eq!(busy_texts(true, "Spelling"), ("Loading model...".into(), Some("Spelling...".into())));
        assert_eq!(busy_texts(true, ""), ("Loading model...".into(), Some("Thinking...".into())));
        assert_eq!(busy_texts(false, "Spelling"), ("Spelling...".into(), None));
        assert_eq!(busy_texts(false, ""), ("Thinking...".into(), None));
    }

    #[test]
    fn steps_before_a_recorded_one() {
        let pill = json!({"steps": [
            {"type": "open", "url": "a"},
            {"type": "if", "yesSteps": [{"type": "copy"}, {"type": "actions"}], "noSteps": [{"type": "notify"}]},
            {"type": "actions"},
        ]});
        let kinds = |path: Value| steps_before(&pill, &path).map(|s| s.iter().map(|(st, owner)| (field(&st["type"]), *owner)).collect::<Vec<_>>());
        assert_eq!(kinds(json!([2])), Some(vec![("open".into(), false), ("if".into(), false)]));
        assert_eq!(kinds(json!([1, "yesSteps", 1])), Some(vec![("open".into(), false), ("if".into(), true), ("copy".into(), false)]));
        let owner = &steps_before(&pill, &json!([1, "yesSteps", 1])).unwrap()[1].0;
        assert!(owner.get("yesSteps").is_none() && owner.get("noSteps").is_none(), "the owner runs without its lanes");
        assert_eq!(kinds(json!([0])), Some(vec![]));
        for bad in [json!([3]), json!([1, "sideSteps", 0]), json!([1, "yesSteps", 5]), json!("1"), json!([])] {
            assert_eq!(kinds(bad.clone()), None, "{bad}");
        }
    }

    fn exec(pill: Value, settings: Value, sample: &str) -> Exec {
        let mut press = Press::empty(1);
        press.selection = sample.into();
        let mut ctx = StepCtx::new(pill, Arc::new(settings), press, CancelToken::new());
        ctx.dry = true;
        ctx.deadline = Some(Instant::now() + Duration::from_secs(5));
        ctx.vars.insert("date".into(), "2026-10-14".into());
        Exec::new(ctx, false)
    }

    // Tests that wait on the one Ask me at a time (ASKING) take turns
    static ASKS: Mutex<()> = Mutex::new(());

    // The welcome practice (ctx.mimic): only steps that touch nothing outside Rondell run; an ai step answers its pill's
    // canned text (else '*') with no request, a chat panel one in the status pill, a deciding one takes its no lane; open
    // and run launch nothing (the pill's canned text in the status pill); the rest does nothing. A real run (dry off), so
    // its steps are ones that would do no harm if mimicking broke: no program or player there is, a temp file, no clipboard.
    #[test]
    fn a_practice_run_is_mimicked() {
        assert!(["paste", "ring", "if", "stop", "set", "transform", "wait", "notify", "ask"].into_iter().all(mimic_runs));
        let effects = [
            "ai",
            "open",
            "run",
            "media",
            "append",
            "panel",
            "note",
            "files",
            "keys",
            "actions",
            "copy",
            "api",
            "system",
            "screenshot",
            "click",
            "window",
            "savefile",
            "readfile",
            "bookmarks",
            "clipboard",
            "",
        ];
        assert!(!effects.into_iter().any(mimic_runs));
        let said = json!({"sel_spelling": "Fixed.", "sel_translate": "Hola.", "*": "Said."});
        assert_eq!((canned(&said, "sel_spelling"), canned(&said, "sel_improve"), canned(&json!({}), "x")), ("Fixed.".into(), "Said.".into(), String::new()));
        let run = |pill: &str, steps: Value| {
            let mut x = exec(json!({"id": pill, "label": "L", "steps": steps.clone()}), json!({}), "Their going");
            x.ctx.dry = false;
            x.ctx.mimic = Some(Arc::new(said.clone()));
            COMMANDS.with(|c| c.take());
            let ok = x.run_steps(steps.as_array().unwrap(), 1);
            (ok, x, COMMANDS.with(|c| c.take()))
        };
        let huds = |cmds: &[Value]| cmds.iter().filter(|c| c["cmd"] == "hud").map(|c| field(&c["text"])).collect::<Vec<_>>();
        // No model in these settings: a request would have failed the step (Model not found)
        let writing = json!([{"type": "ai", "id": "s1", "panel": false, "model": "haiku", "message": "{selection}"}]);
        let (ok, x, cmds) = run("sel_spelling", writing.clone());
        assert_eq!((ok, x.var("result"), x.var("s1.answer"), huds(&cmds)), (Ok(true), "Fixed.".into(), "Fixed.".into(), Vec::<String>::new()));
        assert_eq!(run("sel_improve", writing).1.var("result"), "Said.", "any other pill: '*'");
        let chat = json!([{"type": "ai", "id": "s1", "panel": true, "model": "haiku", "message": "{prompt}"}]);
        let (ok, x, cmds) = run("sel_ask", chat.clone());
        assert_eq!((ok, x.answered, x.var("result"), huds(&cmds)), (Ok(true), false, "Said.".into(), vec!["Said.".to_string()]), "no panel: the status pill");
        assert!(cmds.iter().filter(|c| c["cmd"] == "hud").all(|c| c["pill"] == "sel_ask"), "a notice names its pill: {cmds:?}");
        // From its prompt bar: no turn, the bar (the waiting chat panel it became) closes, the answer stays in the status pill
        let mut x = exec(json!({"id": "sel_ask", "label": "Ask", "steps": chat.clone()}), json!({}), "Their going");
        (x.ctx.dry, x.ctx.mimic, x.ctx.bar) = (false, Some(Arc::new(said.clone())), Some(7));
        x.ctx.vars.insert("prompt".into(), "Why?".into());
        COMMANDS.with(|c| c.take());
        x.finish(chat.as_array().unwrap(), 1);
        let cmds = COMMANDS.with(|c| c.take());
        assert_eq!((x.answered, x.failed, huds(&cmds)), (false, false, vec!["Said.".to_string()]));
        assert!(cmds.iter().any(|c| c["cmd"] == "cancel-search") && !cmds.iter().any(|c| c["cmd"] == "jev-bar"), "{cmds:?}");
        // The stock Ask's quick Jev (it can't answer here): past its If, on to the chat panel step, with no request
        let quick = json!([{"id": "s1", "type": "ai", "input": ["{prompt}"], "model": "jev", "quick": true,
                "questions": [{"id": "q1", "kind": "yesno", "text": "`typed_text` is a yes or no question."}]},
            {"id": "s3", "type": "if", "conds": [{"source": "s1.q1", "test": "is", "values": ["Yes"]}], "match": "all",
                "yesSteps": [{"id": "s4", "type": "notify", "text": "Yes."}, {"id": "s5", "type": "stop"}]},
            {"id": "s2", "type": "ai", "panel": true, "model": "fast", "message": "{prompt}"}]);
        let (ok, x, cmds) = run("empty_ask", quick);
        assert_eq!(
            (ok, x.var("s1.q1"), x.var("s2.answer"), huds(&cmds)),
            (Ok(true), String::new(), "Said.".into(), vec!["Said.".to_string()]),
            "no Yes. shown"
        );
        let deciding = json!([{"type": "ai", "id": "s1", "model": "jev", "questions": [{"id": "q1", "kind": "yesno", "text": "Is it?"}],
            "yesSteps": [{"type": "set", "name": "way", "value": "yes"}], "noSteps": [{"type": "set", "name": "way", "value": "no"}]}]);
        let (ok, x, _) = run("p", deciding);
        assert_eq!((ok, x.var("way"), x.var("s1.q1")), (Ok(true), "no".into(), String::new()), "no request: the no lane");
        let open = json!([{"type": "open", "url": "rondell test none"}]); // (no web link: unmimicked, it opens nothing)
        assert_eq!((huds(&run("sel_translate", open.clone()).2), huds(&run("p", open).2)), (vec!["Hola.".to_string()], vec![]));
        let file = std::env::temp_dir().join(format!("rondell-practice-test-{}.md", std::process::id()));
        let others = json!([{"type": "media", "action": "rondell-test-none"}, {"type": "append", "file": file.to_string_lossy(), "text": "x"},
            {"type": "run", "command": "rondell-test-none.exe", "args": ""}, {"type": "set", "name": "after", "value": "ran"}]);
        let (ok, x, cmds) = run("p", others);
        assert_eq!((ok, x.var("after"), cmds.len()), (Ok(true), "ran".into(), 0), "skipped quietly; a value step still runs");
        assert!(!file.exists(), "nothing appended");
    }

    // The practice's stock pills on a fresh install (the real defaults: no model, no provider key) run to their end with
    // the canned answers, no "Add an AI provider" stop and nothing done outside Rondell. Every mimicked step is checked to
    // be the mimic's before any runs; those that would launch, play or open something are only asked the mimic, and the
    // Spelling paste (real in the practice) isn't run, only what it would paste.
    #[test]
    fn the_stock_practice_pills_run_mimicked_with_no_provider() {
        let d: Value = serde_json::from_str(include_str!("../../../Rondell.defaults.json")).unwrap();
        let mut settings = crate::store::prepare(d.clone(), &d);
        settings["providers"] = json!({});
        assert_eq!((&settings["models"], &settings["apiKeys"]), (&json!([]), &json!([])), "a fresh install's");
        let said = json!({"sel_spelling": "Fixed.", "sel_translate": "Hola.", "prog_notepad": "Notepad.", "*": "Said."});
        let practice = |id: &str| {
            let pill = find_pill(&settings, id).unwrap_or_else(|| panic!("no stock {id}"));
            let mut x = exec(pill, settings.clone(), "Their going");
            (x.ctx.dry, x.ctx.mimic) = (false, Some(Arc::new(said.clone())));
            x.ctx.vars.insert("prompt".into(), "Is it raining?".into());
            COMMANDS.with(|c| c.take());
            x
        };
        let huds = |cmds: &[Value]| cmds.iter().filter(|c| c["cmd"] == "hud").map(|c| field(&c["text"])).collect::<Vec<_>>();
        let shows = |s: &str| if s.is_empty() { vec![] } else { vec![s.to_string()] };
        let launchers = ["empty_playpause", "sel_translate", "prog_explorer", "prog_browser", "prog_notepad", "prog_calc"];
        let runs = ["sel_spelling", "sel_ask", "empty_ask", "empty_notes", "empty_chat"];
        for id in launchers.iter().chain(&runs) {
            let pill = practice(id).ctx.pill.clone();
            for st in pill_steps(&pill).into_iter().filter(|s| !mimic_runs(&field(&s["type"]))) {
                assert!(practice(id).mimic_step(st, 1).is_some(), "{id}: its {} step is the mimic's", st["type"]);
            }
        }
        for (id, shown) in
            [("empty_playpause", ""), ("sel_translate", "Hola."), ("prog_explorer", ""), ("prog_browser", ""), ("prog_notepad", "Notepad."), ("prog_calc", "")]
        {
            let mut x = practice(id);
            let steps = x.ctx.pill["steps"].as_array().cloned().unwrap();
            assert!(steps.iter().all(|st| x.mimic_step(st, 1).is_some_and(|f| f == Ok(true))), "{id}");
            let cmds = COMMANDS.with(|c| c.take());
            assert_eq!((huds(&cmds), cmds.len(), x.after.len()), (shows(shown), shows(shown).len(), 0), "{id}: nothing launched, played or opened");
        }
        for (id, gives, shown) in [
            ("sel_spelling", "s1.answer", ""),
            ("sel_ask", "s1.answer", "Said."),
            ("empty_ask", "s1.answer", "Said."),
            ("empty_notes", "", ""),
            ("empty_chat", "", ""),
        ] {
            let mut x = practice(id);
            let steps: Vec<Value> = x.ctx.pill["steps"].as_array().unwrap().iter().filter(|s| s["type"] != "paste").cloned().collect();
            let ok = x.run_steps(&steps, 1);
            let cmds = COMMANDS.with(|c| c.take());
            assert!(ok.is_ok() && x.end_name() == Some("done") && !x.answered, "{id}: {ok:?}, {:?}", huds(&cmds));
            assert!(cmds.iter().all(|c| c["cmd"] == "hud") && x.after.is_empty(), "{id}: no note, panel or bar: {cmds:?}");
            assert_eq!(huds(&cmds), shows(shown), "{id}: no {NO_PROVIDER:?}, no Jev answer");
            if !gives.is_empty() {
                assert_eq!(x.var(gives), canned(&said, id), "{id}");
            }
            if let Some(paste) = x.ctx.pill["steps"].as_array().unwrap().iter().find(|s| s["type"] == "paste") {
                assert_eq!(x.text(paste, "text", "{result}"), "Fixed.", "{id} pastes its canned fix");
            }
        }
    }

    // What a stock_run did: what its Paste and Copy steps wrote (only recorded: capture::TEXTS), its notices, every command
    // it gave the UI and its run
    struct Ran {
        wrote: Vec<String>,
        said: Vec<String>,
        cmds: Vec<Value>,
        x: Exec,
    }

    // A stock pill's real run on a press: its steps as Rondell.defaults.json has them, on a fresh install (no model, no key).
    // `answer`: what the user picks in its Input ring, or types in its bar
    fn stock_run(id: &str, press: Press, answer: Option<&str>) -> Ran {
        let d: Value = serde_json::from_str(include_str!("../../../Rondell.defaults.json")).unwrap();
        let settings = crate::store::prepare(d.clone(), &d);
        let pill = find_pill(&settings, id).unwrap_or_else(|| panic!("no stock {id}"));
        let steps = pill["steps"].as_array().cloned().unwrap();
        let picks: Vec<String> = steps[0]["options"].as_array().into_iter().flatten().map(field).collect();
        let user = answer.map(str::to_string).map(|a| {
            std::thread::spawn(move || {
                for _ in 0..500 {
                    let typing = TYPING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|t| t.0);
                    if let Some(id) = typing {
                        return ask_typed(id, Some(a));
                    }
                    let ring = asking().as_ref().map(|r| r.id);
                    if let Some(id) = ring {
                        return ask_answer(id, picks.iter().position(|p| *p == a));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
        });
        let mut ctx = StepCtx::new(pill, Arc::new(settings), press, CancelToken::new());
        builtins(&mut ctx);
        let mut x = Exec::new(ctx, false);
        x.start_values(None);
        COMMANDS.with(|c| c.take());
        capture::TEXTS.set(Some(Vec::new()));
        let ok = x.run_steps(&steps, 1);
        let wrote = capture::TEXTS.take().unwrap();
        if let Some(u) = user {
            u.join().unwrap();
        }
        assert!(ok.is_ok(), "{id}: {ok:?}");
        let cmds = COMMANDS.with(|c| c.take());
        let said = cmds.iter().filter(|c| c["cmd"] == "hud").map(|c| field(&c["text"])).filter(|t| !t.is_empty()).collect();
        Ran { wrote, said, cmds, x }
    }

    fn selected(text: &str) -> Press {
        capture::new_press(1, text, "", Vec::new(), None, 0, "")
    }

    // Files as Explorer copies them: their paths, one per line
    fn selected_files(files: &[PathBuf]) -> Press {
        let paths = files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\r\n");
        capture::new_press(1, &paths, "", files.to_vec(), None, 0, "explorer.exe")
    }

    // The stock Clean up pastes tidy text: one space where there were more or a tab, the lines of a paragraph joined, each
    // list item and each paragraph on its own; with either line break, which it keeps
    #[test]
    fn the_stock_clean_up() {
        for (text, want) in [
            ("The   meeting  is at\nten    tomorrow.", "The meeting is at ten tomorrow."),
            ("a\t\tb \t c", "a b c"),
            ("  a line that \nwas wrapped\n  by hand,\t\nthree times", "  a line that was wrapped by hand, three times"),
            ("Buy:\n- oat   milk\n- eggs\n  and\tbread\n* tea\n•\tjam", "Buy:\n- oat milk\n- eggs and bread\n* tea\n• jam"),
            ("1. One\n2.  Two, which\nwraps\n10) Ten", "1. One\n2. Two, which wraps\n10) Ten"),
            ("Первая  строка\nабзаца.\n\nSecond   one\nhere.", "Первая строка абзаца.\n\nSecond one here."),
            ("One \n \t \nTwo", "One\n\nTwo"),
            ("One.\n\n\nTwo.\n", "One.\n\n\nTwo.\n"),
        ] {
            for nl in ["\n", "\r\n"] {
                let ran = stock_run("sel_clean", selected(&text.replace('\n', nl)), None);
                assert_eq!(ran.wrote, [want.replace('\n', nl)], "{text:?} with {nl:?}");
                assert_eq!(ran.said, ["Clean up  •  Done"]);
            }
        }
    }

    // The stock Change case asks which, and pastes the one picked, once, in any script
    #[test]
    fn the_stock_change_case() {
        let _turn = ASKS.lock().unwrap_or_else(|e| e.into_inner());
        for (pick, want) in [
            ("Sentence case", "Ärger über öl. Привет мир! 你好世界 ok"),
            ("lowercase", "ärger über öl. привет мир! 你好世界 ok"),
            ("UPPERCASE", "ÄRGER ÜBER ÖL. ПРИВЕТ МИР! 你好世界 OK"),
            ("Title Case", "Ärger Über Öl. Привет Мир! 你好世界 Ok"),
        ] {
            assert_eq!(stock_run("sel_case", selected("ärger ÜBER öl. ПРИВЕТ мир! 你好世界 OK"), Some(pick)).wrote, [want], "{pick}");
        }
        assert_eq!(stock_run("sel_case", selected("abc"), Some("no such")).wrote, [""; 0], "the ring dismissed: nothing pasted");
    }

    // The stock Copy path and Copy name, on what Explorer copies: one file, several, a folder (no {files}), names with
    // spaces and dots
    #[test]
    fn the_stock_copy_path_and_name() {
        let dir = std::env::temp_dir().join(format!("rondell-stock-copy-{}", std::process::id()));
        let folder = dir.join("My folder v1.2");
        std::fs::create_dir_all(&folder).unwrap();
        let [a, b, c] = ["a.txt", "Bericht für Jörg v2.final.pdf", "Отчёт 3"].map(|n| dir.join(n));
        for (files, names) in [
            (vec![a.clone()], "a.txt"),
            (vec![a.clone(), b.clone(), c.clone()], "a.txt\r\nBericht für Jörg v2.final.pdf\r\nОтчёт 3"),
            (vec![folder.clone()], "My folder v1.2"),
            (vec![b, folder], "Bericht für Jörg v2.final.pdf\r\nMy folder v1.2"),
        ] {
            let paths = files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\r\n");
            for (id, want) in [("file_path", paths.as_str()), ("file_name", names)] {
                let ran = stock_run(id, selected_files(&files), None);
                assert_eq!((ran.wrote, ran.said), (vec![want.to_string()], vec!["Copied".to_string()]), "{id}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The stock Rename asks for the name first: each file keeps its type, one typed with the name isn't doubled, no file is
    // written over, and an empty or a bad name renames nothing
    #[test]
    fn the_stock_rename() {
        let _asks = ASKS.lock().unwrap_or_else(|e| e.into_inner());
        let _turn = RENAMES.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("rondell-stock-rename-{}", std::process::id()));
        for (had, n, typed, want, says) in [
            (&["a.jpg"][..], 1, "Holiday", &["Holiday.jpg"][..], "Renamed 1 file"),
            (&["a.jpg", "b.JPG", "c.pdf"], 3, "Holiday", &["Holiday (2).JPG", "Holiday.jpg", "Holiday.pdf"], "Renamed 3 files"),
            (&["a.jpg"], 1, "holiday.JPG", &["holiday.JPG"], "Renamed 1 file"),
            (&["a.jpg", "b.jpg", "c.jpg"], 3, "v1.2 trip.jpg", &["v1.2 trip (2).jpg", "v1.2 trip (3).jpg", "v1.2 trip.jpg"], "Renamed 3 files"),
            (&["a.jpg", "Holiday.jpg"], 1, "Holiday", &["Holiday (2).jpg", "Holiday.jpg"], "Renamed 1 file"),
            (&["a.jpg"], 1, "what?", &["a.jpg"], "Rename files: not a file name"),
            (&["a.jpg"], 1, "..\\out", &["a.jpg"], "Rename files: not a file name"),
            (&["a.jpg"], 1, "  ", &["a.jpg"], ""),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            for f in had {
                std::fs::write(dir.join(f), f).unwrap();
            }
            let files: Vec<PathBuf> = had[..n].iter().map(|f| dir.join(f)).collect();
            let said = stock_run("file_rename", selected_files(&files), Some(typed)).said;
            let mut now: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect();
            now.sort();
            last_rename().clear();
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!((now, said.last().map_or("", String::as_str)), (want.iter().map(|w| w.to_string()).collect(), says), "{had:?} as {typed:?}");
        }
    }

    // The stock To JPG writes a JPG beside each picture, what was clear on white, and leaves other files alone
    #[test]
    fn the_stock_to_jpg() {
        let dir = std::env::temp_dir().join(format!("rondell-stock-jpg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clear = qsguard::base64_decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=").unwrap();
        let (png, pdf) = (dir.join("My logo.v2.png"), dir.join("Plan.pdf"));
        std::fs::write(&png, &clear).unwrap();
        std::fs::write(&pdf, "%PDF-1.4\n%%EOF\n").unwrap();
        assert_eq!(screen::tests::pixels_of(&clear).2[3], 0, "a clear pixel");
        let run = |files: &[PathBuf]| {
            let ran = stock_run("file_jpg", selected_files(files), None);
            (ran.said.last().cloned().unwrap_or_default(), ran.x.var("s1.paths").lines().map(PathBuf::from).collect::<Vec<_>>())
        };
        let made = dir.join("My logo.v2 (converted).jpg");
        assert_eq!(run(std::slice::from_ref(&png)), ("Converted 1 picture".into(), vec![made.clone()]));
        let (w, h, pixels) = screen::tests::pixels_of(&std::fs::read(&made).unwrap());
        assert!((w, h) == (1, 1) && pixels[..3].iter().all(|&c| c > 240), "clear is white: {pixels:?}");
        assert_eq!(run(std::slice::from_ref(&pdf)), ("Convert images: none of the files is a picture".into(), vec![]));
        assert_eq!(
            run(&[pdf.clone(), png.clone()]),
            ("Converted 1 picture".into(), vec![dir.join("My logo.v2 (converted) (2).jpg")]),
            "the picture of a mix, never over a file"
        );
        assert_eq!((std::fs::read(&png).unwrap(), std::fs::read(&pdf).unwrap().len()), (clear, 15), "the files themselves stay");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The stock Search and Translate open the selection's own words in the address (Translate names no language: Google
    // takes the visitor's), and Note adds the selected text or files
    #[test]
    fn the_stock_links_and_notes() {
        let d: Value = serde_json::from_str(include_str!("../../../Rondell.defaults.json")).unwrap();
        for (id, want) in [
            ("sel_search", "Would open https://www.google.com/search?q=tea%20%26%20%D1%87%D0%B0%D0%B9%3F"),
            ("sel_translate", "Would open https://translate.google.com/?sl=auto&text=tea%20%26%20%D1%87%D0%B0%D0%B9%3F&op=translate"),
        ] {
            let pill = find_pill(&d, id).unwrap();
            let mut x = exec(pill.clone(), d.clone(), "tea & чай?");
            x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            assert_eq!(lines(&x)[0].1, want);
        }
        let note = |id: &str, press: Press| stock_run(id, press, None).cmds.into_iter().find(|c| c["cmd"] == "note").unwrap();
        let text = note("sel_note", selected("Кто там?"));
        assert_eq!((&text["do"], &text["note"], &text["quote"]), (&json!("add"), &json!("current"), &json!("Кто там?")));
        let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let files = note("file_note", selected_files(&[file]));
        assert_eq!((files["files"].as_array().map(Vec::len), &files["quote"]), (Some(1), &Value::Null), "a file as a file, not its path as text: {files}");
    }

    // Without a model or a key every stock pill that isn't an AI one runs on, and the text and the files ring are mostly
    // those: at least four never stop at "Add an AI provider in Settings"
    #[test]
    fn stock_pills_without_a_provider() {
        let d: Value = serde_json::from_str(include_str!("../../../Rondell.defaults.json")).unwrap();
        let mut settings = crate::store::prepare(d.clone(), &d);
        settings["providers"] = json!({});
        for ring in settings["rings"].as_array().unwrap() {
            let id = field(&ring["id"]);
            let runs = ring["pills"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|pill| {
                    let mut x = exec((*pill).clone(), settings.clone(), "hello");
                    x.ctx.vars.insert("prompt".into(), "Why?".into());
                    let _ = x.run_steps(pill["steps"].as_array().unwrap(), 1);
                    let ai = pill_steps(pill).iter().any(|s| s["type"] == "ai");
                    let stopped = lines(&x).iter().any(|l| l.1.contains(NO_PROVIDER));
                    assert_eq!(stopped, ai, "{}: {:?}", pill["id"], lines(&x));
                    !stopped
                })
                .count();
            assert!(id == "ai" || runs >= 4, "{id}: {runs} pills work");
        }
    }

    // A real run's end sound (end_name): error once a step failed, as Try it marks one (a Stop, or an If through its
    // Stop, is none; a failure in a lane is), done once it ran; nothing for a run that ended without its work (an Ask me
    // dismissed, a Type it bar closed, a hand-off to a ring, a chat panel turn with no answer) or was stopped
    #[test]
    fn a_runs_end_sound() {
        let _turn = ASKS.lock().unwrap_or_else(|e| e.into_inner());
        let settings = json!({"rings": [{"id": "r", "pills": []}]});
        let run = |steps: Value| {
            let mut x = exec(json!({"steps": steps.clone()}), settings.clone(), "");
            x.ctx.dry = false;
            let _ = x.run_steps(steps.as_array().unwrap(), 1);
            x
        };
        let end = |steps: Value| run(steps).end_name();
        let no_window = json!({"type": "window", "action": "close"});
        assert_eq!(end(json!([no_window])), Some("error"), "no window in front");
        assert_eq!(end(json!([{"type": "set", "name": "a", "value": "1"}])), Some("done"), "ran to its end");
        assert_eq!(end(json!([{"type": "stop"}, no_window])), Some("done"), "a Stop");
        assert_eq!(
            end(json!([{"type": "if", "source": "selection", "test": "empty", "yesSteps": [{"type": "stop"}]}, no_window])),
            Some("done"),
            "an If through its Stop"
        );
        assert_eq!(end(json!([{"type": "if", "source": "selection", "test": "empty", "yesSteps": [no_window]}])), Some("error"), "a failure in a lane");
        let x = run(json!([{"type": "ring", "ring": "r"}]));
        assert_eq!((x.end_name(), x.after.len()), (None, 1), "a hand-off to a ring: its own On open is heard");
        // Dismissed as the UI does it: the Ask me ring gone (UiEvent::AskGone), the Type it bar closed (AskTyped None)
        let dismiss = |typed: bool| {
            std::thread::spawn(move || {
                for _ in 0..500 {
                    let id = if typed { TYPING.lock().unwrap().as_ref().map(|t| t.0) } else { asking().as_ref().map(|a| a.id) };
                    if let Some(id) = id {
                        if typed {
                            ask_typed(id, None)
                        } else {
                            ask_answer(id, None)
                        }
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                false
            })
        };
        let gone = dismiss(false);
        assert_eq!(end(json!([{"type": "ask", "mode": "yesno"}, no_window])), None, "an Ask me dismissed");
        assert!(gone.join().unwrap());
        let gone = dismiss(true);
        assert_eq!(end(json!([{"type": "ask", "mode": "type"}, no_window])), None, "a Type it bar closed");
        assert!(gone.join().unwrap());
        // A chat panel turn: its answer goes on to done; none (the panel's Stop or its error) is quiet, even counted as
        // the ai step's false
        let step = json!({"type": "ai", "id": "s1", "panel": true});
        let panel = |answer: &str| {
            let mut x = exec(json!({"steps": [step.clone()]}), json!({}), "");
            x.ctx.dry = false;
            let (tx, rx) = mpsc::channel();
            tx.send(answers::Answered { text: answer.to_string(), made: Vec::new() }).unwrap();
            let ok = x.took_answer(&step, &rx).unwrap();
            x.failed |= !ok && !stops_on_purpose(&step);
            (ok, x.end_name())
        };
        assert_eq!((panel(""), panel("The answer")), ((false, None), (true, Some("done"))));
        // A stopped run: nothing
        let x = run(json!([{"type": "set", "name": "a", "value": "1"}]));
        x.ctx.cancel.cancel();
        assert_eq!(x.end_name(), None);
    }

    // Numbers from data: a pill that is only the prompt bar and Keep awake for {prompt} minutes runs on what was typed ("20",
    // "20 min", "٢٠"), kept within 1-1440; no number names the field and stops the pill. Every number field reads it alike.
    #[test]
    fn numbers_from_data() {
        let typed = |prompt: &str, steps: Value| {
            let pill = json!({"label": "P", "input": "prompt", "steps": steps});
            let mut x = exec(pill.clone(), json!({}), "");
            x.ctx.vars.insert("prompt".into(), prompt.into());
            let ok = x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            (ok, x.ctx.trace.iter().map(|e| e.text.clone()).collect::<Vec<_>>())
        };
        let awake = json!([{"type": "system", "id": "s1", "awake": "for", "minutes": "{prompt}"}]);
        for p in ["20", "20 min", "about 20", "٢٠", "２０"] {
            assert_eq!(typed(p, awake.clone()), (true, vec!["Would keep the PC awake for 20 minutes".to_string()]), "{p}");
        }
        assert_eq!(typed("9000", awake.clone()).1, ["Would keep the PC awake for 1440 minutes"], "kept within the field's max");
        assert_eq!(typed("twenty", awake.clone()), (false, vec!["System: no number for Minutes".to_string()]));
        // the same from an earlier step's field, and in other number fields: Wait (seconds), Click's nudge, an If's number
        let x = typed(
            "2,5",
            json!([{"type": "transform", "id": "s1", "op": "trim", "text": "  30 "}, {"type": "system", "action": "brightness", "amount": "{s1.text}"},
                   {"type": "wait", "ms": "{prompt}"}, {"type": "if", "source": "s1.text", "test": "above", "n": "{prompt}", "yes": "continue", "no": "stop"}]),
        );
        assert_eq!(&x.1[1..], ["Would set the brightness of all screens to 30%", "Would wait 2.5 s", "Yes, the text was above 2.5, so the pill went on"]);
        // an If's whole number from data reads whole; a test with no number ignores one left in `n`
        let x = typed(
            "20",
            json!([{"type": "transform", "id": "s1", "op": "trim", "text": "30"}, {"type": "if", "source": "s1.text", "test": "above", "n": "{prompt}", "yes": "continue", "no": "stop"}]),
        );
        assert_eq!(x.1[1], "Yes, the text was above 20, so the pill went on");
        let x = typed(
            "no digits",
            json!([{"type": "if", "source": "prompt", "test": "contains", "values": ["digits"], "n": "{prompt}", "yes": "continue", "no": "stop"}]),
        );
        assert!(x.0, "{:?}", x.1);
        // both nudges from data with no number: one line, Move right's
        assert_eq!(
            typed("none", json!([{"type": "click", "where": "0, 0, 10, 10", "dx": "{prompt}", "dy": "{prompt}"}])).1,
            ["Click: no number for Move right"]
        );
        // a number saved as before still reads as it did
        assert_eq!(
            typed("", json!([{"type": "wait", "ms": "750"}, {"type": "system", "awake": "for", "minutes": 45}])).1,
            ["Would wait 0.75 s", "Would keep the PC awake for 45 minutes"]
        );
    }

    // A dial's lane: {scroll} is the points turned (0: the ring's read), its level what the last step gives (LEVEL_FIELD);
    // a negative change by turns the other way. Dry here, so nothing on this PC changes.
    #[test]
    fn dial_lanes() {
        let dial = |scroll: f64, lane: Value| {
            let pill = json!({"id": "d", "label": "D", "dial": {"notch": 5}, "steps": lane});
            let mut ctx = StepCtx::new(pill, Arc::new(json!({})), Press::empty(1), CancelToken::new());
            ctx.dry = true;
            run_dial(ctx, scroll)
        };
        let to = json!([{"type": "system", "id": "s1", "action": "brightness", "change": "to", "amount": "{scroll}"}]);
        assert_eq!(dial(15.0, to.clone()), Some(15.0), "{{scroll}} = 15: set to 15, the level it gives");
        assert_eq!(dial(500.0, to.clone()), Some(100.0), "kept within the field's range");
        // the ring's read ({scroll} = 0) runs only the last step, as a read: set to 0 % never happens
        assert_eq!(dial_read(&to[0]), Some(json!({"type": "system", "id": "s1", "action": "brightness", "change": "up", "amount": 0})));
        let mute = json!({"type": "media", "id": "s2", "action": "mute", "player": "system"});
        assert_eq!(dial_read(&mute), Some(json!({"type": "media", "id": "s2", "action": "volume", "player": "system", "amount": 0})), "mute never toggles");
        assert_eq!(dial_read(&json!({"type": "media", "action": "next"})), None, "a step that reads no level: no read at all");
        assert_eq!(dial(0.0, json!([{"type": "keys", "keys": "^="}, {"type": "media", "action": "next"}])), None, "nothing runs");
        // a step that gives no level last: none (Try it's up / down and a volume give nothing)
        assert_eq!(dial(5.0, json!([{"type": "system", "id": "s1", "action": "brightness", "change": "up", "amount": "{scroll}"}])), None);
        assert_eq!(dial(5.0, json!([{"type": "media", "id": "s1", "action": "volume", "amount": "{scroll}"}])), None);
        assert_eq!(dial(5.0, json!([])), None);
        // what Try it says: up by a negative turns down; 0 reads
        let said = |lane: Value| {
            let pill = json!({"label": "D", "dial": {}, "steps": lane.clone()});
            let mut x = exec(pill, json!({}), "");
            x.ctx.vars.insert("scroll".into(), "-10".into());
            x.run_steps(lane.as_array().unwrap(), 1).unwrap();
            x.ctx.trace.iter().map(|e| e.text.clone()).collect::<Vec<_>>()
        };
        assert_eq!(
            said(json!([{"type": "system", "action": "brightness", "change": "up", "amount": "{scroll}", "screen": "mouse"},
                        {"type": "media", "action": "volume", "player": "spotify.exe", "amount": "{scroll}"},
                        {"type": "media", "action": "volume", "player": "system", "amount": "0"}])),
            ["Would lower the brightness of the screen under the mouse by 10", "Would turn down Spotify by 10", "Would read the level of the Windows volume"]
        );
        assert_eq!(
            (dial_notch(&json!({"dial": {}})), dial_notch(&json!({"dial": {"notch": 2}})), dial_notch(&json!({"dial": true}))),
            (Some(5.0), Some(2.0), None)
        );
    }

    // A dial's turn that can't act says why (its pill can't show a level): a player that isn't running, a screen that
    // isn't there; the read as its ring opens says nothing. Nothing on this PC changes: neither exists.
    #[test]
    fn a_dial_turn_says_its_miss() {
        let huds = |scroll: f64, lane: Value| {
            let pill = json!({"id": "d", "label": "D", "dial": {"notch": 5}, "steps": lane});
            let settings = Arc::new(json!({"media": {"volumeSound": {"sound": "off"}}}));
            COMMANDS.with(|c| c.take());
            let level = run_dial(StepCtx::new(pill, settings, Press::empty(1), CancelToken::new()), scroll);
            let cmds = COMMANDS.with(|c| c.take());
            (level, cmds.iter().filter(|c| c["cmd"] == "hud").map(|c| (field(&c["text"]), field(&c["pill"]))).collect::<Vec<_>>())
        };
        let volume = json!([{"type": "media", "id": "s1", "action": "volume", "player": "rondell-test-none.exe", "amount": "{scroll}"}]);
        let (level, said) = huds(10.0, volume.clone());
        assert_eq!((level, said.len(), said[0].1.as_str()), (None, 1, "d"), "{said:?}");
        assert!(said[0].0.ends_with("isn't playing") || said[0].0 == "Volume · no audio device", "{said:?}");
        assert_eq!(huds(0.0, volume), (None, vec![]), "the ring's read");
        let bright = json!([{"type": "system", "id": "s1", "action": "brightness", "change": "up", "amount": "{scroll}", "screen": "9"}]);
        assert_eq!(huds(-10.0, bright.clone()), (None, vec![(format!("System: there's no {}", brightness::name(8)), "d".into())]));
        assert_eq!(huds(0.0, bright), (None, vec![]), "the ring's read");
    }

    fn lines(x: &Exec) -> Vec<(String, String, bool)> {
        x.ctx.trace.iter().map(|e| (e.step.clone(), e.text.clone(), e.ok)).collect()
    }

    #[test]
    fn pill_shapes() {
        let quick = json!({"type": "ai", "quick": true, "questions": [{"id": "q1"}], "yesSteps": [{"type": "if", "noSteps": [{"type": "deep"}]}]});
        let panel = json!({"type": "ai", "panel": true});
        let pill = json!({"input": "prompt", "steps": [{"type": "if", "yesSteps": [quick]}, panel]});
        let kinds: Vec<&str> = pill_steps(&pill).iter().map(|s| s["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["if", "ai", "if", "ai"], "lanes to the 3rd level");
        assert!(pill_jev_bar(&pill) && pill_shows_answer(&pill) && !pill_has_step(&pill, "deep"));
        assert!(
            shows_answer(&json!({"type": "ai", "panel": 1})) && !shows_answer(&json!({"type": "ai"})) && !shows_answer(&json!({"type": "ai", "panel": false}))
        );
        assert!(!shows_answer(&json!({"type": "ai", "panel": true, "questions": []})) && !shows_answer(&json!({"type": "answer"})), "a deciding ai ignores it");
        assert!(!pill_jev_bar(&json!({"input": "none", "steps": [quick, panel]})));
        assert!(!pill_jev_bar(&json!({"input": "prompt", "steps": [panel, quick]})));
        assert!(!pill_jev_bar(&json!({"input": "prompt", "steps": [{"type": "jev", "mode": "answer"}, panel]})), "an Ask Jev step left is no step");
        let settings = json!({"models": [{"id": "g", "name": "Gemini", "provider": "google", "model": "gemini-3"}]});
        let pill = json!({"steps": [{"type": "copy"}, {"type": "if", "noSteps": [{"type": "ai", "panel": true, "model": "g", "files": true}]}]});
        assert!(pill_attaches_selection(&pill) && pill_attach(&settings, &pill)["name"] == "Gemini");
        assert!(pill_attach(&settings, &json!({"steps": [{"type": "ai", "model": "gone"}]})).is_null());
    }

    #[test]
    fn files_questions() {
        let settings = json!({"models": [{"id": "g", "provider": "google"}, {"id": "c"}, {"id": "o", "provider": "openai"}]});
        let pill = json!({"steps": [{"type": "ai", "model": "c", "files": true}, {"type": "if", "yesSteps": [{"type": "ai", "panel": true, "model": "g", "files": 1}]}]});
        assert_eq!(files_question(&settings, &pill, 3).as_deref(), Some("Send 3 files to Anthropic and Google?"), "every lane's provider, once");
        assert_eq!(files_question(&settings, &pill, 1).as_deref(), Some("Send 1 file to Anthropic and Google?"));
        assert_eq!(files_question(&settings, &pill, 0), None, "nothing copied");
        // A program on this PC, but what it gets goes to Google
        let s = json!({"models": [{"id": "a", "provider": "antigravity", "model": "m"}, {"id": "g", "provider": "google", "model": "m"}]});
        let step = |model: &str| json!({"type": "ai", "files": true, "model": model});
        assert_eq!(files_question(&s, &json!({"steps": [step("a"), step("g")]}), 2).as_deref(), Some("Send 2 files to Google?"));
        let three = json!({"steps": [{"type": "ai", "model": "o", "files": true}, {"type": "ai", "model": "c", "files": true}, {"type": "ai", "panel": true, "model": "g", "files": true}]});
        assert_eq!(files_question(&settings, &three, 2).as_deref(), Some("Send 2 files to OpenAI, Anthropic and Google?"));
        let mut quiet = pill.clone();
        quiet["dontAskFiles"] = json!(true);
        assert_eq!(files_question(&settings, &quiet, 3), None, "Don't ask");
        quiet["dontAskFiles"] = json!("true");
        assert!(files_question(&settings, &quiet, 3).is_some(), "only true turns it off");
        let no_files =
            json!({"steps": [{"type": "ai", "model": "c"}, {"type": "ai", "model": "jev", "questions": []}, {"type": "ai", "model": "gone", "files": true}]});
        assert_eq!(files_question(&settings, &no_files, 3), None, "no step sends them (a missing model fails before)");
        let settings = json!({"models": [{"id": "l", "provider": "local"}, {"id": "c"}]});
        let local = json!({"steps": [{"type": "ai", "model": "l", "files": true}]});
        assert_eq!(files_question(&settings, &local, 3), None, "a local model's files stay on this PC");
        let both = json!({"steps": [{"type": "ai", "model": "l", "files": true}, {"type": "ai", "panel": true, "model": "c", "files": true}]});
        assert_eq!(files_question(&settings, &both, 1).as_deref(), Some("Send 1 file to Anthropic?"));
        let settings = json!({"models": [{"id": "r", "provider": "groq"}]});
        assert_eq!(
            files_question(&settings, &json!({"steps": [{"type": "ai", "model": "r", "files": true}]}), 2).as_deref(),
            Some("Send 2 files to Groq?"),
            "a cloud provider's own name"
        );
    }

    // Try it's lines for steps that only say what they'd do, with the lanes after their if step
    #[test]
    fn dry_runs() {
        let settings = json!({"models": [], "rings": [{"id": "r2", "name": "Folder", "pills": []}]});
        let pill = json!({"label": "P", "steps": [
            {"type": "if", "test": "contains", "values": ["cat"], "yes": "continue", "yesSteps": [{"type": "copy", "text": "<{selection}>"}]},
            {"type": "open", "url": "https://x.test/?q={selection}"},
            {"type": "run", "command": "notepad.exe", "args": "{selection}"},
            {"type": "run", "command": "cmd", "args": "/c {selection}"},
            {"type": "wait", "ms": 1500},
            {"type": "media", "action": "next"},
            {"type": "keys", "keys": "^v"},
            {"type": "paste"},
        ]});
        let mut x = exec(pill.clone(), settings.clone(), "a cat");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let l = lines(&x);
        assert_eq!(l[0], ("if".into(), "Yes, the selected text contained “cat”, so the yes actions ran".into(), true));
        assert_eq!(l[1], ("copy".into(), "Would copy: <a cat>".into(), true));
        assert_eq!(l[2], ("open".into(), "Would open https://x.test/?q=a%20cat".into(), true));
        assert_eq!(l[3].1, "Would run notepad.exe \"a cat\"");
        assert_eq!(l[4], ("run".into(), "Run: no {variables} for a shell".into(), false));
        assert_eq!(l.len(), 5, "a failed step ends the run");
        // A program on a share isn't looked up in Try it: the step as filled in
        let pill = json!({"label": "P", "steps": [{"type": "run", "command": r#""\\rondell-no-such-host\s\my tool.exe" -a"#, "args": "{selection}"}]});
        let mut x = exec(pill.clone(), settings.clone(), "a cat");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("run".into(), r#"Would run "\\rondell-no-such-host\s\my tool.exe" -a "a cat""#.into(), true)]);
        // ...and gated as the run is, by its name: no {variables} for a shell or a batch file, PowerShell's -File form's dashes
        for (command, args, selection, want) in [
            (r"\\rondell-no-such-host\t\cmd.exe", "/c {selection}", "a cat", "Run: no {variables} for a shell"),
            (r"\\rondell-no-such-host\t\x.bat", "{selection}", "a cat", "Run: no {variables} for a shell"),
            (r"\\rondell-no-such-host\t\pwsh.exe", r"-File C:\s.ps1 -- {selection}", "\u{2013}Delete", text::DASHED),
        ] {
            let pill = json!({"label": "P", "steps": [{"type": "run", "command": command, "args": args}]});
            let mut x = exec(pill.clone(), settings.clone(), selection);
            x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            assert_eq!(lines(&x), [("run".into(), want.into(), false)], "{command}");
        }
        assert!(remote_program(r#" "\\host\s\x.exe" -a"#) && remote_program("//host/s/x.exe") && remote_program(r"\\?\UNC\host\s\x.exe"));
        assert!(!remote_program("notepad.exe") && !remote_program(r#""C:\Windows\notepad.exe""#));

        let pill = json!({"label": "P", "steps": [
            {"type": "wait", "ms": "1500"}, {"type": "media", "action": "next"}, {"type": "keys", "keys": "^v"}, {"type": "paste"},
            {"type": "notify", "text": "hi {selection}"}, {"type": "panel", "action": "open", "what": "history"}, {"type": "append", "file": "Notes.md", "stamp": false},
            {"type": "if", "test": "empty", "noSteps": [{"type": "notify", "text": "Not empty: {selection}"}]}, {"type": "note"}, {"type": "ring", "ring": "r2"}]});
        let mut x = exec(pill.clone(), settings.clone(), "https://www.youtube.com/watch?v=1");
        x.ctx.vars.insert("link".into(), "https://www.youtube.com/watch?v=1".into());
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let l = lines(&x);
        let texts: Vec<&str> = l.iter().map(|(_, t, _)| t.as_str()).collect();
        assert_eq!(
            texts[..6],
            [
                "Would wait 1.5 s",
                "Would skip to the next track in the playing app",
                "Would press Ctrl + V",
                "Would replace the selection with: ",
                "Would show: hi https://www.youtube.com/watch?v=1",
                "Would show the answer history"
            ]
        );
        assert!(texts[6].starts_with("Would add the text to ") && texts[6].ends_with("Notes.md: https://www.youtube.com/watch?v=1"), "{}", texts[6]);
        assert_eq!(texts[7..9], ["No, the selected text wasn't empty, so the no actions ran", "Would show: Not empty: https://www.youtube.com/watch?v=1"]);
        assert_eq!(l[9], ("note".into(), "Would add the selection to the current note".into(), true));
        assert_eq!(l[10], ("ring".into(), "Would open the ring Folder".into(), true), "a folder ends the pill on purpose");
        assert!(x.after.is_empty(), "nothing opens in a dry run");
        assert!(x.ctx.trace.iter().all(|e| e.out.is_none()), "a step that's only described gives nothing");
    }

    // Clipboard history in Try it: not listening (no ring that's on holds the pill, as in a test) it says so and ends the
    // pill, opening nothing; listening it would only count the copies (clipboard::ring::found)
    #[test]
    fn clipboard_history_is_counted_not_shown() {
        let pill = json!({"id": "clip", "label": "Clips", "steps": [{"type": "clipboard"}, {"type": "notify", "text": "after"}]});
        let mut x = exec(pill.clone(), json!({}), "");
        let _ = x.run_steps(pill["steps"].as_array().unwrap(), 1);
        assert_eq!(lines(&x), [("clipboard".into(), "Clipboard history is off".into(), false)], "it ends the pill");
        assert!(x.after.is_empty(), "nothing opens in a dry run");
        assert!(stops_on_purpose(&pill["steps"][0]) && !mimic_runs("clipboard"));
    }

    // A run step's own %VARS% are filled in; a value's stay as they are
    #[test]
    fn run_fills_in_its_own_env_vars() {
        let pill =
            json!({"label": "P", "steps": [{"type": "run", "command": r"%SystemRoot%\notepad.exe", "args": r#""%USERPROFILE%\Documents\x.txt" {selection}"#}]});
        let mut x = exec(pill.clone(), json!({}), "%USERPROFILE%");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let (root, home) = (std::env::var("SystemRoot").unwrap(), std::env::var("USERPROFILE").unwrap());
        assert_eq!(lines(&x), [("run".into(), format!(r#"Would run {root}\notepad.exe "{home}\Documents\x.txt" "%USERPROFILE%""#), true)]);
    }

    // A plain program comes to the front; arguments, a new copy, a document or a batch file start as written
    #[test]
    fn run_says_it_brings_a_plain_program_to_the_front() {
        let dir = std::env::temp_dir();
        let bat = dir.join(format!("rondell-run-{}.bat", std::process::id()));
        std::fs::write(&bat, "@echo off").unwrap();
        let bat = bat.display().to_string();
        let line = |st: Value| {
            let pill = json!({"label": "P", "steps": [st]});
            let mut x = exec(pill.clone(), json!({}), "a cat");
            x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            assert!(x.after.is_empty(), "nothing opens in a dry run");
            lines(&x)[0].1.clone()
        };
        let front = |what: &str| format!("Would bring {what} to the front, or start it");
        assert_eq!(line(json!({"type": "run", "command": "notepad.exe", "args": ""})), front("notepad.exe"));
        assert_eq!(line(json!({"type": "run", "command": "notepad"})), front("notepad"));
        assert_eq!(line(json!({"type": "run", "command": "notepad.exe", "newCopy": false})), front("notepad.exe"));
        let store = r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(line(json!({"type": "run", "command": store})), front(store));
        let share = r"\\rondell-no-such-host\s\tool.exe";
        assert_eq!(line(json!({"type": "run", "command": share})), front(share));
        assert_eq!(line(json!({"type": "run", "command": "notepad.exe", "newCopy": true})), "Would run notepad.exe");
        assert_eq!(line(json!({"type": "run", "command": "notepad.exe", "args": "-x"})), "Would run notepad.exe -x");
        assert_eq!(line(json!({"type": "run", "command": "notepad.exe -x"})), "Would run notepad.exe -x");
        assert_eq!(line(json!({"type": "run", "command": bat})), format!("Would run {bat}"));
        assert_eq!(line(json!({"type": "run", "command": r"C:\rondell-no-such\notes.txt"})), r"Would run C:\rondell-no-such\notes.txt");
        let help = r"shell:AppsFolder\{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\Tool\help.chm";
        assert_eq!(line(json!({"type": "run", "command": help})), format!("Would run {help}"));
        let _ = std::fs::remove_file(&bat);
    }

    // Read a file reads the path Save as a file gave, whole; the same path in the selection or an API call's reply
    // still can't pick the folder. A real run: the file is saved in Documents, then removed.
    #[test]
    fn a_saved_files_path_is_read_whole() {
        let name = format!("rondell-saved-path-test-{}.txt", std::process::id());
        let steps = json!([{"type": "savefile", "id": "s1", "folder": "documents", "name": name, "text": "ZQXDF0009-SAVED"},
            {"type": "readfile", "id": "s2", "file": "{s1.path}"}]);
        let mut x = exec(json!({"steps": steps.clone()}), json!({}), "");
        x.ctx.dry = false;
        let ok = x.run_steps(steps.as_array().unwrap(), 1);
        let saved = x.var("s1.path");
        let read = |file: &str, x: &mut Exec| {
            x.ctx.vars.insert("selection".into(), saved.clone());
            let ok = x.readfile_step(&json!({"type": "readfile", "id": "s9", "file": file}));
            (ok, x.hud.clone())
        };
        x.give(&json!({"type": "api", "id": "s3"}), json!({"path": saved}), None);
        let (selected, replied) = (read("{selection}", &mut x), read("{s3.path}", &mut x));
        let _ = std::fs::remove_file(&saved);
        assert_eq!((ok, x.var("s2.text")), (Ok(true), "ZQXDF0009-SAVED".into()), "{saved}");
        assert!(saved.ends_with(&name) && saved.contains('\\'), "{saved}");
        assert_eq!(selected, (false, "Read a file: not found".into()));
        assert_eq!(replied, (false, "Read a file: not found".into()));
    }

    // Tests that rename for real (LAST_RENAME) or read that there is nothing to undo take turns
    static RENAMES: Mutex<()> = Mutex::new(());

    // An Ask AI's answer, a name a line, renames the selected files in order, each keeping its extension
    #[test]
    fn renamed_by_an_ai_answer() {
        let _turn = RENAMES.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("rondell-ai-names-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<PathBuf> = ["ZQXST006Ax.txt", "ZQXST006Ay.txt"].iter().map(|f| dir.join(f)).collect();
        for f in &files {
            std::fs::write(f, "x").unwrap();
        }
        let steps = json!([{"type": "rename", "id": "s2", "how": "ai", "names": "{s1.answer}"}]);
        let mut x = exec(json!({"steps": steps.clone()}), json!({}), "");
        x.ctx.dry = false;
        x.ctx.vars.insert("files".into(), files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\n"));
        x.give(&json!({"type": "ai", "id": "s1"}), json!({"answer": "ZQXST006A-ONE\nZQXST006A-TWO"}), None);
        let ok = x.run_steps(steps.as_array().unwrap(), 1);
        let renamed = (dir.join("ZQXST006A-ONE.txt").exists(), dir.join("ZQXST006A-TWO.txt").exists(), files.iter().any(|f| f.exists()));
        last_rename().clear();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((ok, x.hud.as_str(), x.var("s2.names")), (Ok(true), "Renamed 2 files", "ZQXST006A-ONE.txt\nZQXST006A-TWO.txt".into()));
        assert_eq!(renamed, (true, true, false));
    }

    // Save as a file, Rename files and Convert images in Try it: what they'd do, nothing written; Rename's planned names given
    #[test]
    fn file_steps_dry() {
        let _turn = RENAMES.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("rondell-file-steps-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["a.png", "b.png", "c.png", "n.txt"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/settings.png"), dir.join("p.png")).unwrap();
        let list = |names: &[&str]| names.iter().map(|n| dir.join(n).display().to_string()).collect::<Vec<_>>().join("\n");
        let pill = json!({"steps": [
            {"type": "savefile", "folder": "documents"},
            {"type": "savefile", "name": "Plan"},
            {"type": "rename", "id": "s3", "files": list(&["a.png", "b.png", "c.png"]), "pattern": "Trip {n}"},
            {"type": "rename", "files": list(&["a.png"]), "how": "replace", "find": "a", "replace": "A"},
            {"type": "convert", "files": list(&["n.txt", "a.png", "p.png"]), "format": "jpg"},
            {"type": "rename", "action": "undo"},
        ]});
        let mut x = exec(pill.clone(), json!({}), "some text");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let l = lines(&x);
        assert_eq!(l[0].1, "Would save Note.txt in Documents");
        assert_eq!(l[1].1, "Would save Plan.txt in the folder open in Explorer");
        assert_eq!(l[2].1, "Would rename 3 files: a.png → Trip 1.png, b.png → Trip 2.png, …");
        assert_eq!(x.ctx.trace[2].out.as_ref().unwrap()["fields"]["names"], "Trip 1.png\nTrip 2.png\nTrip 3.png", "the planned names");
        assert_eq!(l[3].1, "Would rename 1 file: a.png → A.png", "a change of case");
        assert_eq!(l[4].1, "Would convert 1 picture to JPG", "n.txt and a.png (it holds x) aren't pictures");
        assert_eq!(l[5], ("rename".into(), "Rename files: nothing to undo".into(), false));
        assert!(dir.join("a.png").exists() && !dir.join("Trip 1.png").exists(), "nothing renamed");
        assert!(x.ctx.trace[..2].iter().all(|e| e.out.is_none()));
        // Errors: an empty name, no files, no pictures, an AI's names that don't add up
        let pill = json!({"steps": [{"type": "savefile", "name": "{nothing}"}]});
        let mut x = exec(pill.clone(), json!({}), "t");
        x.ctx.vars.insert("nothing".into(), " ".into());
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x)[0], ("savefile".into(), "Save as a file: no name".into(), false));
        for (step, want) in [
            (json!({"type": "savefile"}), "Save as a file: nothing to save"),
            (json!({"type": "rename"}), "Rename files: no files selected"),
            (json!({"type": "rename", "files": list(&["a.png", "b.png"]), "how": "ai", "names": "One"}), "Rename files: 1 name for 2 files"),
            (json!({"type": "convert", "files": list(&["n.txt"])}), "Convert images: none of the files is a picture"),
            (json!({"type": "convert", "files": format!("{}\n\\\\server\\share\\p.png", list(&["p.png"]))}), "Convert images: not on a network share"),
            (json!({"type": "rename", "files": "relative.png\nx"}), "Rename files: no files selected"),
        ] {
            let pill = json!({"steps": [step]});
            let mut x = exec(pill.clone(), json!({}), "");
            x.ctx.vars.insert("files".into(), String::new()); // nothing selected
            x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            assert_eq!(lines(&x)[0].1, want);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A note step as saved: missing = add · the current note · the selection · sticky; `selection: false` not migrated is
    // Open; Don't show is an Add's only; a note is current, new or a note's id
    #[test]
    fn note_step_settings() {
        let of = |v: Value| {
            let n = NoteStep::of(&v);
            (n.act, n.note, n.show, n.what)
        };
        assert_eq!(of(json!({"type": "note"})), ("add", "current".into(), "sticky", String::new()));
        assert_eq!(of(json!({"type": "note", "selection": false})).0, "open");
        assert_eq!(of(json!({"type": "note", "selection": false, "do": "add"})).0, "add", "Do decides");
        assert_eq!(of(json!({"type": "note", "do": "open", "show": "none", "note": "new"})), ("open", "new".into(), "sticky", String::new()));
        assert_eq!(
            of(json!({"type": "note", "show": "none", "note": "00000000000000a1", "what": "{s1.answer}"})),
            ("add", "00000000000000a1".into(), "none", "{s1.answer}".into())
        );
        assert_eq!(of(json!({"type": "note", "note": "../x", "show": "panel", "do": "shred"})), ("add", "current".into(), "panel", String::new()));
        assert_eq!(of(json!({"type": "note", "do": "close", "show": "none"})).0, "close");
    }

    // A note step's command, made on the run's worker: the selection as a quote from the page's host (else the app's name),
    // a step's text, Explorer's files as shortcut rows (never their paths as text), a Screenshot as a saved copy
    #[test]
    fn note_step_command() {
        let mut press = Press::empty(1);
        press.app = "notepad.exe".into();
        let n = |v: Value| NoteStep::of(&v);
        let add = n(json!({"type": "note"}));
        let quote = note_command(&add, NoteAdd::Quote("Кто там? 日本".into()), &press);
        assert_eq!(
            quote,
            json!({"cmd": "note", "do": "add", "note": "current", "show": "sticky", "quote": "Кто там? 日本", "src": "notepad", "target": 0}),
            "no window: the exe's name"
        );
        (press.source, press.target) = (Some("en.wikipedia.org".into()), 42);
        let c = note_command(&add, NoteAdd::Quote("x".into()), &press);
        assert_eq!((&c["src"], &c["target"]), (&json!("en.wikipedia.org"), &json!(42)));
        assert_eq!(
            note_command(&add, NoteAdd::Nothing, &press),
            json!({"cmd": "note", "do": "add", "note": "current", "show": "sticky", "target": 42}),
            "nothing selected: the note opens"
        );
        let quiet = n(json!({"type": "note", "note": "00000000000000a1", "show": "none", "what": "{s1.answer}"}));
        let text = json!({"cmd": "note", "do": "add", "note": "00000000000000a1", "show": "none", "text": "Summary\nline", "target": 42});
        assert_eq!(note_command(&quiet, NoteAdd::Text("Summary\nline".into()), &press), text);
        let open = n(json!({"type": "note", "do": "open", "note": "new", "show": "panel"}));
        assert_eq!(note_command(&open, NoteAdd::Nothing, &press), json!({"cmd": "note", "do": "open", "note": "new", "show": "panel", "target": 42}));
        let close = n(json!({"type": "note", "do": "close", "note": "new"}));
        assert_eq!(note_command(&close, NoteAdd::Nothing, &press), json!({"cmd": "note", "do": "close", "target": 42}), "Close: nothing else");
        // Explorer's selection: a shortcut each (a folder's marked), one that isn't there left out
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("rondell-note-step-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Отчёт.txt");
        std::fs::write(&file, "x").unwrap();
        let c = note_command(&add, NoteAdd::Files(vec![file.clone(), dir.clone(), dir.join("gone.txt")]), &press);
        let files = c["files"].as_array().unwrap();
        assert_eq!((files.len(), files[0]["name"].as_str(), files[1]["ref"]["dir"].as_bool()), (2, Some("Отчёт.txt"), Some(true)));
        assert!(files[0]["ref"]["path"] == json!(file.to_string_lossy()) && c.get("quote").is_none() && c.get("hud").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
        // A Screenshot's picture: a saved copy of its JPEG as it is; bytes that aren't a picture aren't added, and that's said
        let jpeg = screen::image_jpeg(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/rondell.png")).unwrap();
        let c = note_command(&quiet, NoteAdd::Picture(jpeg.clone()), &press);
        let copy = &c["files"][0];
        assert_eq!((copy["name"].as_str(), copy["copy"]["bytes"].as_u64()), (Some("Screenshot.jpg"), Some(jpeg.len() as u64)));
        let blob = copy["copy"]["blob"].as_str().unwrap();
        assert!(pure::blob_ok(blob) && blob.ends_with(".jpg") && copy["meta"].as_str().unwrap().contains(" × "), "{copy}");
        assert_eq!(std::fs::read(paths::notes_files_dir().join(blob)).unwrap(), jpeg, "written before the note names it");
        let _ = std::fs::remove_file(paths::notes_files_dir().join(blob));
        let c = note_command(&quiet, NoteAdd::Picture(b"not a picture".to_vec()), &press);
        assert_eq!((c["files"].as_array().map(Vec::len), c["hud"].as_str()), (Some(0), Some("Couldn't add that file")));
    }

    // What a note step adds: Explorer's files before the text, the selected text, a Screenshot's picture, a step's text
    #[test]
    fn note_step_adds() {
        let mut x = exec(json!({"steps": []}), json!({}), "Кто там?");
        assert!(matches!(x.note_add(""), Ok(NoteAdd::Quote(q)) if q == "Кто там?"));
        assert!(matches!(x.note_add(" {selection} "), Ok(NoteAdd::Quote(_))));
        x.ctx.press.files = vec![PathBuf::from(r"C:\a.txt")];
        assert!(matches!(x.note_add(""), Ok(NoteAdd::Files(f)) if f == [PathBuf::from(r"C:\a.txt")]), "files, never their paths as text");
        x.ctx.press.files.clear();
        x.ctx.vars.insert("selection".into(), " \r\n".into());
        assert!(matches!(x.note_add(""), Ok(NoteAdd::Nothing)));
        x.ctx.vars.insert("s2.answer".into(), "Summary".into());
        assert!(matches!(x.note_add("{s2.answer}"), Ok(NoteAdd::Text(t)) if t == "Summary"));
        assert!(matches!(x.note_add("{s9.answer}"), Ok(NoteAdd::Nothing)), "a step that gave nothing");
        assert!(matches!(x.note_add("{s1.picture}"), Err(e) if e == "Note: its Screenshot didn't run"));
        assert!(matches!(x.note_add("{picture}"), Err(e) if e == "Note: add a Screenshot action first"));
        x.shot_jpegs.insert("s1".into(), b"JPG".to_vec());
        assert!(matches!(x.note_add("{s1.picture}"), Ok(NoteAdd::Picture(p)) if p == b"JPG"));
        x.ctx.shot = Some(screen::Shot { jpeg: b"RUN".to_vec(), area: [0, 0, 1, 1], bmp: None });
        assert!(matches!(x.note_add("{picture}"), Ok(NoteAdd::Picture(p)) if p == b"RUN"));
    }

    // Try it's lines for note steps (N31): what, to which note, how it shows; Don't show with nothing to add fails
    #[test]
    fn note_step_dry() {
        let pill = json!({"steps": [{"type": "ai", "id": "s1"}, {"type": "screenshot", "id": "s2"}, {"type": "set", "id": "s3", "name": "Email subject"}]});
        let notes = json!([
            {"type": "note"},
            {"type": "note", "what": "{s1.answer}", "note": "00000000000000a1", "noteTitle": "Groceries", "show": "none"},
            {"type": "note", "do": "open", "note": "new", "show": "panel"},
            {"type": "note", "do": "close", "note": "new"},
            {"type": "note", "what": "{s2.picture}"},
            {"type": "note", "what": "{email_subject}", "note": "new"},
            {"type": "note", "what": "Done: {date}", "note": "00000000000000b2", "show": "panel"},
            {"type": "note", "selection": false},
            {"type": "note", "note": "00000000000000c3", "noteTitle": "A very long name for a note that keeps on going"},
        ]);
        let mut x = exec(pill, json!({}), "a cat");
        x.shot_jpegs.insert("s2".into(), b"JPG".to_vec());
        x.ctx.vars.insert("s1.answer".into(), "Milk".into());
        x.run_steps(notes.as_array().unwrap(), 1).unwrap();
        let texts: Vec<String> = lines(&x).into_iter().map(|(_, t, ok)| format!("{t}{}", if ok { "" } else { " ✗" })).collect();
        assert_eq!(
            texts,
            [
                "Would add the selection to the current note",
                "Would add the AI answer to “Groceries” without showing it",
                "Would open a new note in the panel",
                "Would close the note",
                "Would add the screenshot to the current note",
                "Would add Email subject to a new note",
                "Would add the text to the note you picked in the panel",
                "Would open the current note",
                "Would add the selection to “A very long name for a note that keeps o…”",
            ]
        );
        let mut x = exec(json!({"steps": []}), json!({}), "");
        x.run_steps(json!([{"type": "note", "show": "none"}, {"type": "copy"}]).as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("note".into(), "Note: nothing to add".into(), false)], "the pill ends there");
        let mut x = exec(json!({"steps": []}), json!({}), "");
        x.run_steps(json!([{"type": "note", "what": "{s4.picture}"}]).as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("note".into(), "Note: its Screenshot didn't run".into(), false)]);
    }

    // Copy to clipboard: Text that is just one picture reference copies the picture (Try it says so, never shows it); a
    // field mixing it with other text copies that text, the picture as nothing; text copies as before
    #[test]
    fn copy_a_picture() {
        assert_eq!((lone_ref(" {s1.picture}\n"), lone_ref("{picture}")), (Some(LoneRef::Picture("s1")), Some(LoneRef::Picture(""))));
        for t in ["Look: {s1.picture}", "{s1.picture}{s2.picture}", "{s1.screen}", "{s01.picture}", ""] {
            assert_eq!(lone_ref(t), None, "{t}");
        }
        let pill = json!({"steps": [{"type": "screenshot", "id": "s1"}]});
        let mut x = exec(pill.clone(), json!({}), "a cat");
        x.ctx.vars.insert("s2.answer".into(), "Milk".into());
        let copies =
            json!([{"type": "copy", "text": "{s1.picture}"}, {"type": "copy", "text": "Look: {s1.picture}!"}, {"type": "copy", "text": "{s2.answer}"}]);
        x.run_steps(copies.as_array().unwrap(), 1).unwrap();
        let l: Vec<(String, bool)> = lines(&x).into_iter().map(|(_, t, ok)| (t, ok)).collect();
        assert_eq!(l, [("Would copy a picture".into(), true), ("Would copy: Look: !".into(), true), ("Would copy: Milk".into(), true)]);
        // a run: the picture's Screenshot must have run (nothing goes on the clipboard here)
        for (text, hud) in [("{s1.picture}", "Copy: its Screenshot didn't run"), ("{picture}", "Copy: add a Screenshot action first")] {
            let mut x = exec(pill.clone(), json!({}), "");
            x.ctx.dry = false;
            assert_eq!(x.run_steps(&[json!({"type": "copy", "text": text})], 1), Ok(false));
            assert_eq!(x.hud, hud);
        }
    }

    // --- Models that make things (generate.rs) ---

    // A real little PNG, and a run of the steps with a server as a test's
    fn little_png() -> Vec<u8> {
        screen::shot_of([0, 0, 40, 30], &[200u8; 4 * 40 * 30], true).unwrap().bmp.unwrap()
    }

    fn images_reply(png: &[u8]) -> String {
        json!({"data": [{"b64_json": crate::settings::b64_encode(png).unwrap(), "media_type": "image/png"}]}).to_string()
    }

    fn gen_edit() -> (Value, Value) {
        let file: Value = serde_json::from_str(include_str!("../../../tests/fixtures/generate/gen-edit.json")).unwrap();
        (file["pill"].clone(), file["preset"].clone())
    }

    fn gen_settings(preset: &Value) -> Value {
        json!({"providers": {"openai": {"keySource": "paste", "key": crate::settings::protect("k").unwrap()}}, "models": [preset]})
    }

    // `f` with this thread's generate.rs on a server at `port`, and its paste_made recording
    fn generating<T>(port: u16, f: impl FnOnce() -> T) -> (T, Vec<Vec<(u32, Vec<u8>)>>) {
        generate::BASE.with(|b| *b.borrow_mut() = Some(format!("http://127.0.0.1:{port}/v1")));
        capture::MADE_PASTES.with(|p| *p.borrow_mut() = Some(Vec::new()));
        let out = f();
        generate::BASE.with(|b| *b.borrow_mut() = None);
        (out, capture::MADE_PASTES.with(|p| p.borrow_mut().take()).unwrap_or_default())
    }

    // Two Screenshots and a prompt: both go, whole screen first, with what was typed; what comes back is pasted
    // as a picture
    #[test]
    fn gen_edit_end_to_end() {
        let (pill, preset) = gen_edit();
        let png = little_png();
        let (port, server) = fake_server(vec![(200, images_reply(&png))]);
        let mut x = exec(pill.clone(), gen_settings(&preset), "");
        x.ctx.dry = false;
        for (id, jpeg) in [("s1", b"WHOLE".as_slice()), ("s2", b"CROP".as_slice())] {
            x.shot_jpegs.insert(id.into(), jpeg.to_vec());
            x.shot_order.push(id.into());
        }
        x.ctx.vars.insert("s3.text".into(), "Make the sky пурпурный".into());
        let (ran, pastes) = generating(port, || x.run_steps(&pill["steps"].as_array().unwrap()[3..], 1));
        assert_eq!(ran, Ok(true));
        let sent = &server.join().unwrap()[0];
        assert!(sent.starts_with("POST /v1/images/edits HTTP"), "{sent}");
        let body: Value = serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
        let refs: Vec<&str> = body["images"].as_array().unwrap().iter().map(|r| r["image_url"].as_str().unwrap()).collect();
        let data = |b: &[u8]| format!("data:image/jpeg;base64,{}", crate::settings::b64_encode(b).unwrap());
        assert_eq!(refs, [data(b"WHOLE"), data(b"CROP")], "whole screen, then the crop");
        assert_eq!(body["model"], "gpt-image-2.5-sunburst");
        assert_eq!(body["prompt"], "Modify the cropped region based on this instruction: Make the sky пурпурный. Use the full screen screenshot for context.");
        assert_eq!(pastes.len(), 1);
        let want: Vec<(u32, Vec<u8>)> = clipboard::image_formats(&png).unwrap().into_iter().map(|(f, b)| (f, b.into_owned())).collect();
        assert_eq!(pastes[0][..want.len()], want[..], "the PNG's own bytes, as a DIB and a PNG");
        let formats: Vec<(u32, &[u8])> = pastes[0].iter().map(|(f, b)| (*f, &b[..])).collect();
        assert!(clipboard::write_skipped(&formats), "marked: it's passing through (N113)");
        assert_eq!(x.hud, "Gen Edit  •  Done");
        assert_eq!(x.shot_bmps["s4"], png);
        assert_eq!(x.var("s4.answer"), "", "nothing written");
        assert!(!x.shots.contains_key("s4") && x.ctx.shot.is_none() && x.shot_order == ["s1", "s2"], "not a Screenshot: no place on a screen (T21)");
    }

    fn sized_png(w: u32, h: u32) -> Vec<u8> {
        screen::shot_of([0, 0, w as i32, h as i32], &vec![200u8; (4 * w * h) as usize], true).unwrap().bmp.unwrap()
    }

    // A chain: a model returns the dragged area at 1467 x 1072, and what's pasted is exactly the 440 x 320 dragged
    #[test]
    fn gen_edit_convert_end_to_end() {
        let file: Value = serde_json::from_str(include_str!("../../../tests/fixtures/generate/gen-edit-convert.json")).unwrap();
        let (pill, preset) = (file["pill"].clone(), file["preset"].clone());
        let steps = pill["steps"].as_array().unwrap();
        assert_eq!(steps.iter().map(|s| s["type"].as_str().unwrap()).collect::<Vec<_>>(), ["screenshot", "screenshot", "ask", "ai", "convert", "paste"]);
        let (port, server) = fake_server(vec![(200, images_reply(&sized_png(1467, 1072)))]);
        let mut x = exec(pill.clone(), gen_settings(&preset), "");
        x.ctx.dry = false;
        for (id, jpeg, area) in [("s1", b"WHOLE".as_slice(), [0, 0, 1920, 1080]), ("s2", b"CROP".as_slice(), [100, 200, 540, 520])] {
            x.shot_jpegs.insert(id.into(), jpeg.to_vec());
            x.shot_order.push(id.into());
            x.shots.insert(id.into(), area);
        }
        x.ctx.vars.insert("s3.text".into(), "Make the sky пурпурный".into());
        let (ran, pastes) = generating(port, || x.run_steps(&steps[3..], 1));
        assert_eq!(ran, Ok(true));
        server.join().unwrap();
        assert_eq!(pastes.len(), 1);
        let png = pastes[0].iter().find(|(_, b)| b.starts_with(b"\x89PNG")).map(|(_, b)| b).expect("a PNG on the clipboard");
        assert_eq!(screen::picture_size(png), Some((440, 320)));
        assert_eq!(screen::picture_size(&x.shot_bmps["s4"]), Some((1467, 1072)), "the model's own stays as it came");
        assert_eq!(x.hud, "Gen Edit  •  Done");
    }

    // A picture alone in, for real: each way of naming it, Format aside, a PNG out in the datum every lone reader takes,
    // sized as `resize` says; nothing written, no paths
    #[test]
    fn convert_takes_one_picture() {
        let ai = json!({"type": "ai", "id": "s1"});
        let pill = json!({"steps": [{"type": "screenshot", "id": "s9"}, ai.clone()]});
        let start = || {
            let mut x = exec(pill.clone(), json!({}), "");
            x.ctx.dry = false;
            x.take_made(&ai, made_reply("image/png", &sized_png(300, 200), "")).unwrap();
            x
        };
        for files in ["{s1.answer}", " {s1.picture} ", "{result}"] {
            let mut x = start();
            x.shots.insert("s9".into(), [10, 20, 110, 70]);
            let step =
                json!({"type": "convert", "id": "s2", "files": files, "resize": "same", "like": "{s9.picture}", "format": "jpg", "quality": "{nothing}"});
            assert_eq!(x.run_steps(&[step], 1), Ok(true), "{files}: {}", x.hud);
            assert!(x.shot_bmps["s2"].starts_with(b"\x89PNG"), "always a PNG");
            assert!(!x.shot_jpegs["s2"].is_empty() && x.var("s2.paths").is_empty());
            assert_eq!(x.last_made.as_deref(), Some("s2"));
            for t in ["{s2.picture}", "{result}"] {
                let Some(Held::Picture { png: Some(png), made: true, .. }) = x.lone(t, "Paste") else { panic!("{t}") };
                assert_eq!(screen::picture_size(&png), Some((100, 50)), "{t}");
            }
            assert!(x.ctx.shot.is_none() && !x.shots.contains_key("s2") && !x.shot_order.contains(&"s2".to_string()), "not a Screenshot (T21)");
        }
        for (resize, size) in [(json!({"resize": "long", "px": 150}), (150, 100)), (json!({"resize": "pct", "pct": 10}), (30, 20)), (json!({}), (300, 200))] {
            let mut x = start();
            let mut step = json!({"type": "convert", "id": "s2", "files": "{s1.picture}"});
            step.as_object_mut().unwrap().extend(resize.as_object().unwrap().clone());
            assert_eq!(x.run_steps(&[step], 1), Ok(true));
            assert_eq!(screen::picture_size(&x.shot_bmps["s2"]), Some(size));
        }
        // A Screenshot's own-size pixels in: not a model's, so no answer page keeps it (N42)
        let mut x = exec(pill.clone(), json!({}), "");
        x.ctx.dry = false;
        x.shot_bmps.insert("s9".into(), sized_png(300, 200));
        let step = json!({"type": "convert", "id": "s2", "files": "{s9.picture}", "resize": "pct", "pct": 50});
        assert_eq!(x.run_steps(&[step], 1), Ok(true));
        let Some(Held::Picture { png: Some(png), made: false, .. }) = x.lone("{result}", "Paste") else { panic!() };
        assert_eq!(screen::picture_size(&png), Some((150, 100)));
    }

    // What `like` names, by its own px: a Screenshot's area, never its scaled JPEG; a made picture's real size; empty, the latest
    // Screenshot
    #[test]
    fn convert_sizes_like_its_source() {
        let shot = screen::shot_of([0, 0, 2000, 1000], &vec![90u8; 4 * 2000 * 1000], false).unwrap();
        assert_eq!(screen::picture_size(&shot.jpeg), Some((1568, 784)), "the JPEG is another size");
        let ai = json!({"type": "ai", "id": "s1"});
        let run = |like: Value, shot_at: Option<[i32; 4]>| {
            let mut x = exec(json!({"steps": [ai.clone()]}), json!({}), "");
            x.ctx.dry = false;
            x.take_made(&ai, made_reply("image/png", &sized_png(300, 200), "")).unwrap();
            x.shots.insert("s9".into(), [0, 0, 2000, 1000]);
            x.shot_jpegs.insert("s9".into(), shot.jpeg.clone());
            x.ctx.shot = shot_at.map(|area| screen::Shot { jpeg: shot.jpeg.clone(), area, bmp: None });
            let mut step = json!({"type": "convert", "id": "s2", "files": "{s1.picture}", "resize": "same"});
            if !like.is_null() {
                step["like"] = like;
            }
            assert_eq!(x.run_steps(&[step], 1), Ok(true), "{}", x.hud);
            screen::picture_size(&x.shot_bmps["s2"]).unwrap()
        };
        assert_eq!(run(json!("{s9.picture}"), None), (2000, 1000));
        assert_eq!(run(Value::Null, Some([5, 5, 505, 405])), (500, 400), "empty: the latest Screenshot");
        assert_eq!(run(json!(""), Some([5, 5, 505, 405])), (500, 400));
        assert_eq!(run(json!("{picture}"), Some([5, 5, 505, 405])), (500, 400));
        assert_eq!(run(json!("{s1.answer}"), None), (300, 200), "what a model made: its PNG's own");
        assert_eq!(run(json!("{result}"), None), (300, 200));
    }

    // What can't run says so in plain words and ends the pill
    #[test]
    fn convert_says_what_is_missing() {
        let pill = json!({"steps": [{"type": "ai", "id": "s1"}, {"type": "screenshot", "id": "s9"}, {"type": "convert", "id": "s5"}]});
        let ended = |x: &mut Exec, step: Value, hud: &str| {
            assert_eq!(x.run_steps(&[step, json!({"type": "notify", "text": "after"})], 1), Ok(false));
            assert_eq!(x.hud, hud);
        };
        let start = |outputs: bool| {
            let mut x = exec(pill.clone(), json!({}), "");
            x.ctx.dry = false;
            if outputs {
                x.take_made(&json!({"type": "ai", "id": "s1"}), made_reply("image/png", &sized_png(30, 20), "")).unwrap();
            }
            x
        };
        const MISSING: &str = "Convert images: the picture it should match didn't run";
        for like in [json!(null), json!(""), json!("{picture}"), json!("{s9.picture}"), json!("{s7.answer}"), json!("words")] {
            ended(&mut start(true), json!({"type": "convert", "files": "{s1.picture}", "resize": "same", "like": like}), MISSING);
        }
        let mut x = start(true);
        x.shots.insert("s9".into(), [0, 0, 6000, 6000]);
        ended(
            &mut x,
            json!({"type": "convert", "files": "{s1.picture}", "resize": "same", "like": "{s9.picture}"}),
            "Convert images: the picture it should match is too big",
        );
        let big = json!({"type": "convert", "files": "{s1.picture}", "resize": "pct", "pct": 400});
        let mut x = exec(pill.clone(), json!({}), "");
        x.ctx.dry = false;
        x.take_made(&json!({"type": "ai", "id": "s1"}), made_reply("image/png", &sized_png(3000, 2000), "")).unwrap();
        ended(&mut x, big, "Convert images: the picture is too big");
        ended(&mut start(false), json!({"type": "convert", "files": "{s1.picture}"}), "Convert images: its AI step didn't run");
        ended(&mut start(false), json!({"type": "convert", "files": "{s9.picture}"}), "Convert images: its Screenshot didn't run");
        ended(&mut start(false), json!({"type": "paste", "text": "{s5.picture}"}), "Paste: its Convert images step didn't run");
        for (mime, word) in [("video/mp4", "a video"), ("audio/mpeg", "a sound")] {
            let mut x = start(false);
            x.take_made(&json!({"type": "ai", "id": "s1"}), made_reply(mime, b"bytes", "")).unwrap();
            for files in ["{s1.answer}", "{s1.file}", "{result}"] {
                ended(&mut x, json!({"type": "convert", "files": files}), &format!("Convert images: {word} isn't a picture"));
            }
        }
    }

    // A file resized to a picture's size: each file, written beside it as ever, `paths` given, no picture
    #[test]
    fn convert_files_like_a_picture() {
        let dir = std::env::temp_dir().join(format!("rondell-convert-same-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, w, h) in [("wide.png", 400, 100), ("tall.png", 100, 400)] {
            std::fs::write(dir.join(name), sized_png(w, h)).unwrap();
        }
        std::fs::write(dir.join("n.txt"), "x").unwrap();
        let list = ["wide.png", "tall.png", "n.txt"].map(|n| dir.join(n).display().to_string()).join("\n");
        let mut x = exec(json!({"steps": []}), json!({}), "");
        x.ctx.dry = false;
        x.shots.insert("s1".into(), [0, 0, 64, 48]);
        let step = json!({"type": "convert", "id": "s2", "files": list, "format": "jpg", "resize": "same", "like": "{s1.picture}"});
        assert_eq!(x.run_steps(&[step], 1), Ok(true), "{}", x.hud);
        let paths = x.var("s2.paths");
        let written: Vec<&str> = paths.lines().collect();
        assert_eq!(written.len(), 2, "{paths}");
        for path in &written {
            assert!(path.ends_with("(converted).jpg"), "{path}");
            assert_eq!(screen::picture_size(&std::fs::read(path).unwrap()), Some((64, 48)), "{path}");
        }
        assert_eq!(screen::picture_size(&std::fs::read(dir.join("wide.png")).unwrap()), Some((400, 100)), "its source stays");
        assert!(!x.shot_bmps.contains_key("s2") && x.last_made.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A model that makes pictures can answer in words (generate.rs gemini_reply). That text is no list of files, whatever
    // it names, so the Convert after it stops: the paste review (agent.js riskOf) tells it writes nothing
    #[test]
    fn convert_takes_no_files_from_a_model_that_only_wrote() {
        let dir = std::env::temp_dir().join(format!("rondell-convert-words-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let named = dir.join("mine.png");
        std::fs::write(&named, sized_png(40, 20)).unwrap();
        let written = || std::fs::read_dir(&dir).unwrap().count() - 1;
        let said = named.display().to_string();
        let preset = json!({"id": "g", "provider": "google", "model": "gemini-3-pro-image", "name": "G"});
        let settings = json!({"providers": {"google": {"keySource": "paste", "key": crate::settings::protect("k").unwrap()}}, "models": [preset]});
        let ai = json!({"type": "ai", "id": "s1", "model": "g", "message": "Draw"});
        let reply = json!({"candidates": [{"content": {"parts": [{"text": said}]}, "finishReason": "STOP"}]}).to_string();
        let makes = generate::makes("google", "gemini-3-pro-image");
        let start = || {
            let (port, server) = fake_server(vec![(200, reply.clone())]);
            let mut x = exec(json!({"steps": [ai.clone()]}), settings.clone(), "");
            x.ctx.dry = false;
            let (ran, _) = generating(port, || x.generate_step(&ai, &preset, &makes));
            assert_eq!(ran, Ok(true), "{}", x.hud);
            server.join().unwrap();
            assert_eq!((x.var("result"), x.last_made.as_deref()), (said.clone(), None));
            x
        };
        let convert = |files: &str| json!({"type": "convert", "id": "s2", "files": files, "format": "png"});
        for files in ["{result}", "{s1.answer}", " {result} "] {
            let mut x = start();
            assert_eq!(x.run_steps(&[convert(files)], 1), Ok(false), "{files}");
            assert_eq!(x.hud, "Convert images: the model made no picture", "{files}");
            assert_eq!(written(), 0, "{files}: no copy beside the file it named");
        }
        // A text since: {result} is that text, a list of files as ever, and {s1.answer} is still the model's words
        let mut x = start();
        x.give(&json!({"type": "transform", "id": "s5"}), json!({"text": said}), None);
        assert_eq!(x.run_steps(&[convert("{s1.answer}")], 1), Ok(false));
        assert_eq!((x.hud.as_str(), written()), ("Convert images: the model made no picture", 0));
        let mut x = start();
        x.give(&json!({"type": "transform", "id": "s5"}), json!({"text": said}), None);
        assert_eq!(x.run_steps(&[convert("{result}")], 1), Ok(true), "{}", x.hud);
        assert_eq!(written(), 1);
        // A model that only writes: its answer is a list of files as ever
        let mut x = exec(json!({"steps": [ai.clone()]}), json!({}), "");
        x.ctx.dry = false;
        x.give(&ai, json!({"answer": said}), None);
        assert_eq!(x.run_steps(&[convert("{result}")], 1), Ok(true), "{}", x.hud);
        assert_eq!(written(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Try it never makes anything (N31): what it would do, and the steps after it say so too
    #[test]
    fn convert_says_what_it_would_do() {
        let pill = json!({"steps": [{"type": "screenshot", "id": "s1", "capture": "region"}, {"type": "ai", "id": "s2"}, {"type": "convert", "id": "s3"}]});
        let run = |steps: Value| {
            let mut x = exec(pill.clone(), json!({}), "");
            x.would.insert("s2".into(), "a picture");
            x.last_made = Some("s2".into());
            x.run_steps(steps.as_array().unwrap(), 1).unwrap();
            assert!(!x.shot_bmps.contains_key("s3") && !x.made.contains("s3"), "nothing made");
            lines(&x).into_iter().map(|(_, t, ok)| format!("{t}{}", if ok { "" } else { " ✗" })).collect::<Vec<_>>()
        };
        let same = |files: &str, like: &str| json!({"type": "convert", "id": "s3", "files": files, "resize": "same", "like": like});
        for files in ["{s2.answer}", "{s2.picture}", "{result}", "{s1.picture}"] {
            assert_eq!(
                run(
                    json!([same(files, "{s1.picture}"), {"type": "paste", "text": "{s3.picture}"}, {"type": "copy", "text": "{result}"}, {"type": "savefile", "text": "{s3.picture}", "name": "Fox"}])
                ),
                [
                    "Would resize the picture to the size of Screenshot",
                    "Would paste a picture",
                    "Would copy a picture",
                    "Would save Fox.png in the folder open in Explorer"
                ],
                "{files}"
            );
        }
        assert_eq!(run(json!([same("{s2.answer}", "{s2.picture}")])), ["Would resize the picture to the size of Generated picture"]);
        assert_eq!(
            run(json!([{"type": "convert", "id": "s3", "files": "{s2.answer}", "resize": "same"}])),
            ["Would resize the picture to the size of Screenshot"],
            "empty: a region it won't drag"
        );
        assert_eq!(
            run(json!([{"type": "convert", "id": "s3", "files": "{s2.answer}", "resize": "long", "format": "jpg"}])),
            ["Would convert 1 picture to PNG"]
        );
        assert_eq!(run(json!([same("{s2.answer}", "{s7.picture}")])), ["Convert images: the picture it should match didn't run ✗"]);
        // Two Screenshots go by their numbers; empty is the latest before it, and a region dragged after it is no source
        let two = json!({"steps": [{"type": "screenshot", "id": "s1", "capture": "region"}, {"type": "screenshot", "id": "s4", "capture": "region"}, {"type": "ai", "id": "s2"}, {"type": "convert", "id": "s3"}, {"type": "screenshot", "id": "s5", "capture": "region"}]});
        for (like, name) in [("{s4.picture}", "Screenshot 2"), ("{s1.picture}", "Screenshot 1"), ("", "Screenshot 2"), ("{s2.picture}", "Generated picture")] {
            let mut x = exec(two.clone(), json!({}), "");
            x.would.insert("s2".into(), "a picture");
            x.run_steps(&[same("{s2.answer}", like)], 1).unwrap();
            assert_eq!(lines(&x)[0].1, format!("Would resize the picture to the size of {name}"), "{like}");
        }
        let mut x = exec(
            json!({"steps": [{"type": "ai", "id": "s2"}, {"type": "convert", "id": "s3"}, {"type": "screenshot", "id": "s5", "capture": "region"}]}),
            json!({}),
            "",
        );
        x.would.insert("s2".into(), "a picture");
        x.run_steps(&[same("{s2.answer}", "")], 1).unwrap();
        assert_eq!(lines(&x)[0].1, "Convert images: the picture it should match didn't run");
        // No Screenshot at all, and a would-be video
        let mut x = exec(json!({"steps": [{"type": "ai", "id": "s2"}]}), json!({}), "");
        x.would.insert("s2".into(), "a picture");
        x.run_steps(&[json!({"type": "convert", "files": "{s2.picture}", "resize": "same"})], 1).unwrap();
        assert_eq!(lines(&x)[0], ("convert".into(), "Convert images: the picture it should match didn't run".into(), false));
        let mut x = exec(json!({"steps": [{"type": "ai", "id": "s2"}]}), json!({}), "");
        x.would.insert("s2".into(), "a video");
        x.run_steps(&[json!({"type": "convert", "files": "{s2.answer}"})], 1).unwrap();
        assert_eq!(lines(&x)[0], ("convert".into(), "Convert images: a video isn't a picture".into(), false));
        // Files, as before, and to a picture's size
        let mut x = exec(json!({"steps": []}), json!({}), "");
        x.ctx.shot = Some(screen::Shot { jpeg: Vec::new(), area: [0, 0, 64, 48], bmp: None });
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/settings.png").display().to_string();
        x.run_steps(&[json!({"type": "convert", "files": file, "resize": "same"})], 1).unwrap();
        assert_eq!(lines(&x)[0].1, "Would resize 1 picture to the size of Screenshot");
    }

    // Note keeps what a Convert made: its own PNG, whatever its shape, never the Screenshot's scaled JPEG
    #[test]
    fn note_takes_a_converted_picture() {
        let pill = json!({"steps": [{"type": "screenshot", "id": "s1"}, {"type": "screenshot", "id": "s9"}, {"type": "convert", "id": "s2"}, {"type": "convert", "id": "s3"}, {"type": "note", "id": "s4"}]});
        let mut x = exec(pill, json!({}), "");
        x.ctx.dry = false;
        let shot = screen::shot_of([0, 0, 1920, 1080], &vec![200u8; 4 * 1920 * 1080], true).unwrap();
        assert!(screen::picture_size(&shot.jpeg).is_some_and(|(w, _)| w <= 1568), "its JPEG is scaled");
        x.shot_jpegs.insert("s1".into(), shot.jpeg.clone());
        x.shot_bmps.insert("s1".into(), shot.bmp.unwrap());
        x.run_steps(&[json!({"type": "convert", "id": "s2", "files": "{s1.picture}"})], 1).unwrap();
        for t in ["{s2.picture}", "{result}"] {
            let Ok(NoteAdd::Converted(png)) = x.note_add(t) else { panic!("{t}") };
            assert_eq!(screen::picture_size(&png), Some((1920, 1080)), "{t}");
        }
        assert!(matches!(x.note_add("{s1.picture}"), Ok(NoteAdd::Picture(p)) if p == shot.jpeg), "a Screenshot's own stays as it is");
        // Too thin to send on, so no JPEG: added all the same
        x.shots.insert("s9".into(), [0, 0, 1200, 100]);
        x.run_steps(&[json!({"type": "convert", "id": "s3", "files": "{s1.picture}", "resize": "same", "like": "{s9.picture}"})], 1).unwrap();
        assert!(x.shot_jpegs["s3"].is_empty());
        let add = x.note_add("{s3.picture}").map_err(|_| ()).unwrap();
        let c = note_command(&NoteStep::of(&json!({"type": "note", "show": "none"})), add, &Press::empty(1));
        assert!(c.get("hud").is_none(), "{c}");
        assert_eq!(c["files"][0]["name"].as_str(), Some("Converted.png"));
        let blob = paths::notes_files_dir().join(c["files"][0]["copy"]["blob"].as_str().unwrap());
        assert_eq!(screen::picture_size(&std::fs::read(&blob).unwrap()), Some((1200, 100)));
        let _ = std::fs::remove_file(blob);
    }

    // A dragged region of any shape: a Note gets a real picture, a writing and a generating model get it to send, a Copy of
    // it beside other words copies them; only asking Jev about it says so, in plain words. A shape Jev takes is asked as ever
    #[test]
    fn a_thin_region_reaches_all_but_jev() {
        let shot = || screen::region_of([0, 0, 861, 71], &vec![200u8; 4 * 861 * 71], false).unwrap();
        let jpeg = shot().jpeg;
        assert_eq!(screen::picture_size(&jpeg), Some((861, 71)));
        let copy = json!({"type": "copy", "id": "s2", "text": "See {s1.picture} there"});
        let mut x = exec(json!({"steps": [{"type": "screenshot", "id": "s1", "capture": "region"}, copy.clone()]}), json!({}), "");
        x.shot_jpegs.insert("s1".into(), jpeg.clone());
        x.shot_order.push("s1".into());
        x.shots.insert("s1".into(), shot().area);
        x.ctx.shot = Some(shot());
        assert!(matches!(x.note_add("{s1.picture}"), Ok(NoteAdd::Picture(p)) if p == jpeg));
        assert!(matches!(x.note_add("{picture}"), Ok(NoteAdd::Picture(p)) if p == jpeg));
        let claude = json!({"name": "Claude", "provider": "anthropic", "model": "claude-x"});
        assert_eq!(x.step_files(&json!({"type": "ai"}), &claude), Some(vec![]));
        assert_eq!(x.step_shot(&json!({"type": "ai"})), Some(jpeg.as_slice()));
        let images = generate::makes("openai", "gpt-image-2.5-sunburst");
        assert_eq!(x.step_shots(&images), [jpeg.as_slice()]);
        let (_, preset) = gen_edit();
        x.ctx.vars.insert("prompt".into(), "A fox".into());
        let panel = json!({"type": "ai", "id": "s3", "panel": true, "model": preset["id"]});
        let (shots, _) = generating(1, || x.panel_shots(&panel, &preset, &images));
        assert_eq!(shots, Some(vec![jpeg.clone()]), "a chat panel's");
        assert!(x.lone(&field(&copy["text"]), "Copy").is_none(), "beside other words: text");
        assert_eq!(x.run_step(&copy, 1), Ok(true));
        assert!(x.hud.is_empty(), "{}", x.hud);
        for input in ["{s1.picture}", "{picture}"] {
            let got = x.ai_input(&json!({"type": "ai", "input": input})).err();
            assert_eq!(got.as_deref(), Some("Ask AI: too narrow for Jev. Drag a less narrow area"), "{input}");
        }
        let fits = screen::region_of([0, 0, 800, 200], &vec![200u8; 4 * 800 * 200], false).unwrap();
        x.shots.insert("s1".into(), fits.area);
        x.shot_jpegs.insert("s1".into(), fits.jpeg.clone());
        x.ctx.shot = Some(fits);
        assert!(x.ai_input(&json!({"type": "ai", "input": "{s1.picture}"})).is_ok() && x.ai_input(&json!({"type": "ai", "input": "{picture}"})).is_ok());
    }

    // A Pick one right after a Render element holds the box and takes it away, picked or not; after another step, or in Try
    // it, it leaves the box to its own time
    #[test]
    fn a_pick_one_holds_the_box_before_it() {
        let _turn = ASKS.lock().unwrap_or_else(|e| e.into_inner());
        let boxed = json!({"type": "box", "where": "100, 100, 40, 40"});
        let ask = json!({"type": "ask", "id": "s4", "options": ["Click it", "Cancel"]});
        let marks = |steps: Value, answer: Option<usize>, dry: bool| {
            let mut x = exec(json!({"steps": steps.clone()}), json!({}), "");
            x.ctx.dry = dry;
            let answered = std::thread::spawn(move || {
                for _ in 0..if dry { 0 } else { 500 } {
                    let id = asking().as_ref().map(|a| a.id);
                    if let Some(id) = id {
                        ask_answer(id, answer);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
            COMMANDS.with(|c| c.take());
            x.run_steps(steps.as_array().unwrap(), 1).unwrap();
            answered.join().unwrap();
            let cmds = COMMANDS.with(|c| c.take());
            cmds.iter().filter_map(|c| c["cmd"].as_str().filter(|c| c.contains("mark")).map(String::from)).collect::<Vec<_>>()
        };
        let both = ["mark-hold", "unmark"];
        assert_eq!(marks(json!([boxed, ask]), Some(0), false), both, "Click it");
        assert_eq!(marks(json!([boxed, ask]), Some(1), false), both, "Cancel");
        assert_eq!(marks(json!([boxed, ask]), None, false), both, "Esc, a click elsewhere, the time up: the ring gone");
        assert_eq!(marks(json!([boxed, {"type": "ask", "mode": "yesno"}]), Some(0), false), both, "a yes or no too");
        let other: [&str; 0] = [];
        assert_eq!(marks(json!([boxed, {"type": "set", "name": "a", "value": "1"}, ask]), Some(0), false), other, "not right after it");
        assert_eq!(marks(json!([ask]), Some(0), false), other, "no box");
        assert_eq!(marks(json!([boxed, ask]), None, true), other, "Try it doesn't ask");
    }

    // A thin window kept only because a Convert asks for its own pixels has no JPEG: the model is never sent an empty
    // picture, and the status pill says why
    #[test]
    fn a_thin_kept_screenshot_is_not_sent() {
        let file: Value = serde_json::from_str(include_str!("../../../tests/fixtures/generate/gen-edit-convert.json")).unwrap();
        let (pill, preset) = (file["pill"].clone(), file["preset"].clone());
        let steps = pill["steps"].as_array().unwrap();
        assert!(takes_own_size(&steps[4]), "a Convert of what the AI made");
        let thin = screen::shot_of([0, 0, 1200, 100], &vec![200u8; 4 * 1200 * 100], true).unwrap();
        assert!(thin.jpeg.is_empty() && thin.bmp.is_some(), "kept, and nothing to send");
        let (port, server) = fake_server(vec![]);
        let mut x = exec(pill.clone(), gen_settings(&preset), "");
        x.ctx.dry = false;
        x.shot_jpegs.insert("s2".into(), thin.jpeg.clone());
        x.shot_order.push("s2".into());
        x.shots.insert("s2".into(), thin.area);
        x.ctx.shot = Some(thin);
        x.ctx.vars.insert("s3.text".into(), "Make it blue".into());
        let (ran, pastes) = generating(port, || x.run_steps(&steps[3..], 1));
        assert_eq!(ran, Ok(false));
        assert_eq!(x.hud, "Screenshot: its shape can't be sent");
        assert!(pastes.is_empty() && server.join().unwrap().is_empty(), "nothing sent, nothing pasted");
    }

    // Only a Screenshot's picture alone asks for its own-size pixels
    #[test]
    fn who_keeps_a_shot_at_its_own_size() {
        for s in [
            json!({"type": "convert", "files": "{s2.picture}"}),
            json!({"type": "convert", "files": " {picture} "}),
            json!({"type": "paste", "text": "{s2.picture}"}),
            json!({"type": "savefile", "text": "{picture}"}),
        ] {
            assert!(takes_own_size(&s), "{s}");
        }
        for s in [
            json!({"type": "convert", "files": "{files}"}),
            json!({"type": "convert", "files": "{s4.answer}", "like": "{s2.picture}"}),
            json!({"type": "convert"}),
            json!({"type": "paste", "text": "{s2.answer}"}),
            json!({"type": "note", "what": "{s2.picture}"}),
        ] {
            assert!(!takes_own_size(&s), "{s}");
        }
    }

    // What a lone reference stands for: only what a step made changes; {sN.answer} and {result} after a writing model stay
    // text, mixed text stays text, {result} follows the last made until a text comes
    #[test]
    fn lone_refs() {
        assert_eq!((lone_ref(" {s4.answer}\n"), lone_ref("{result}")), (Some(LoneRef::Answer("s4")), Some(LoneRef::Result)));
        for t in ["{s4.answer} now", "{s4.answer}{result}", "{s01.answer}", "{s4.text}", "{answer}"] {
            assert_eq!(lone_ref(t), None, "{t}");
        }
        let pill = json!({"steps": [{"type": "ai", "id": "s4"}, {"type": "screenshot", "id": "s1"}, {"type": "ai", "id": "s6"}]});
        let mut x = exec(pill, json!({}), "");
        assert!(matches!(x.lone("{s6.picture}", "Copy"), Some(Held::Missing(why)) if why == "Copy: its AI step didn't run"));
        x.give(&json!({"type": "ai", "id": "s6"}), json!({"answer": "Words"}), None);
        assert!(x.lone("{s6.answer}", "Copy").is_none() && x.lone("{result}", "Copy").is_none(), "a text model's stays text");
        assert!(matches!(x.lone("{s6.picture}", "Copy"), Some(Held::Missing(why)) if why == "Copy: its AI step made no picture"));
        assert!(matches!(x.lone("{s1.picture}", "Copy"), Some(Held::Missing(why)) if why == "Copy: its Screenshot didn't run"));
        let png = little_png();
        let step = json!({"type": "ai", "id": "s4"});
        let reply = model::Reply {
            text: "A caption".into(),
            outputs: vec![model::Output { mime: "image/png".into(), bytes: png.clone(), file: None }],
            ..Default::default()
        };
        x.take_made(&step, reply).unwrap();
        for t in ["{s4.answer}", " {s4.picture} ", "{result}"] {
            assert!(matches!(x.lone(t, "Copy"), Some(Held::Picture { png: Some(p), made: true, .. }) if p == png), "{t}");
        }
        assert_eq!((x.var("s4.answer"), x.var("result")), ("A caption".into(), "A caption".into()), "mixed text reads its text");
        assert_eq!(text::expand_vars("Look: {s4.answer} {s4.picture}", &x.ctx.vars, false), "Look: A caption ");
        x.give(&json!({"type": "transform", "id": "s5"}), json!({"text": "Newer"}), None);
        assert!(x.lone("{result}", "Copy").is_none(), "a later text takes {{result}}");
        assert!(x.lone("{s4.answer}", "Copy").is_some(), "the step's own stays");
        // A model that wrote only text, with no output: nothing changes
        let mut x = exec(json!({}), json!({}), "");
        x.take_made(&step, model::Reply { text: "Words".into(), ..Default::default() }).unwrap();
        assert!(x.lone("{s4.answer}", "Copy").is_none() && x.var("s4.answer") == "Words");
        // A picture that can't be read says so
        let cut = model::Reply { outputs: vec![model::Output { mime: "image/png".into(), bytes: b"\x89PNG".to_vec(), file: None }], ..Default::default() };
        assert_eq!(x.take_made(&step, cut), Err("No picture came back".into()));
    }

    // N33: every key the editor lists for a model (tests/fixtures/generate/gives.json, read by tests/generate-editor.test.js)
    // is one the engine holds after that model's reply
    #[test]
    fn gives_fixture_is_what_a_step_holds() {
        let cases: Value =
            serde_json::from_str(&std::fs::read_to_string(format!("{}/tests/fixtures/generate/gives.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap();
        for c in cases.as_array().unwrap() {
            let step = json!({"type": "ai", "id": "s1"});
            let mut x = exec(json!({"steps": [step.clone()]}), json!({}), "");
            let reply = match c["outs"][0].as_str() {
                Some("picture") => made_reply("image/png", &little_png(), "Words"),
                Some("audio") => made_reply("audio/mpeg", b"ID3 sound", "Words"),
                Some(_) => made_reply("video/mp4", b"video", "Words"),
                None => model::Reply { text: "Words".into(), ..Default::default() },
            };
            x.take_made(&step, reply).unwrap();
            let gives: Vec<&str> = c["gives"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            assert!(gives.contains(&"answer") && x.var("s1.answer") == "Words", "{c}");
            assert_eq!(matches!(x.lone("{s1.picture}", "Copy"), Some(Held::Picture { .. })), gives.contains(&"picture"), "{c}");
            assert_eq!(matches!(x.lone("{s1.file}", "Copy"), Some(Held::File(..))), gives.contains(&"file"), "{c}");
            // and a Convert images after it: a picture alone gives a picture, else paths
            let Some(convert) = c.get("convert") else { continue };
            let dir = std::env::temp_dir().join(format!("rondell-gives-fixture-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let src = dir.join("a.png");
            std::fs::write(&src, little_png()).unwrap();
            let reply = if c["outs"][0] == "picture" {
                made_reply("image/png", &little_png(), "")
            } else {
                model::Reply { text: src.display().to_string(), ..Default::default() }
            };
            let mut x = exec(json!({"steps": [step.clone()]}), json!({}), "");
            x.ctx.dry = false;
            x.take_made(&step, reply).unwrap();
            assert_eq!(x.run_steps(&[json!({"type": "convert", "id": "s2", "files": convert["files"]})], 1), Ok(true), "{c}");
            let gives: Vec<&str> = convert["gives"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            assert_eq!(matches!(x.lone("{s2.picture}", "Copy"), Some(Held::Picture { .. })), gives.contains(&"picture"), "{c}");
            assert_eq!(!x.var("s2.paths").is_empty(), gives.contains(&"paths"), "{c}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    // What isn't a picture is a file: the lone references stand for it, mixed text has no trace of its path, the other kind
    // says it wasn't made; an SVG is a file too, as WIC can't read it
    #[test]
    fn lone_refs_take_a_file() {
        let step = json!({"type": "ai", "id": "s4"});
        let mut x = exec(json!({"steps": [step.clone()]}), json!({}), "");
        assert!(matches!(x.lone("{s4.file}", "Copy"), Some(Held::Missing(why)) if why == "Copy: its AI step didn't run"));
        x.take_made(&step, made_reply("audio/mpeg", b"ID3 sound", "Hello")).unwrap();
        for t in ["{s4.answer}", "{s4.file}", " {s4.file} ", "{result}"] {
            assert!(matches!(x.lone(t, "Copy"), Some(Held::File(f, mime)) if mime == "audio/mpeg" && std::fs::read(&f.path).unwrap() == b"ID3 sound"), "{t}");
        }
        let path = x.made_files["s4"].0.path.to_string_lossy().into_owned();
        assert!(path.ends_with(".mp3") && path.contains(brand::MADE_PREFIX), "{path}");
        assert!(matches!(x.lone("{s4.picture}", "Copy"), Some(Held::Missing(why)) if why == "Copy: its AI step made no picture"));
        assert_eq!(x.var("s4.answer"), "Hello", "mixed text reads its text");
        assert_eq!(text::expand_vars("Look: {s4.answer} {s4.file}", &x.ctx.vars, false), "Look: Hello ");
        assert!(!x.ctx.vars.values().any(|v| v.contains(brand::MADE_PREFIX)), "a path never reaches a template");
        assert_eq!(x.lone("{s4.file}", "Copy").unwrap().what(), "a sound");

        let svg = json!({"type": "ai", "id": "s5"});
        let mut x = exec(json!({"steps": [svg.clone()]}), json!({}), "");
        x.take_made(&svg, made_reply("image/svg+xml", b"<svg/>", "")).unwrap();
        assert!(matches!(x.lone("{s5.answer}", "Copy"), Some(Held::File(f, _)) if f.path.extension().unwrap() == "svg"));

        let pic = json!({"type": "ai", "id": "s6"});
        let mut x = exec(json!({"steps": [pic.clone()]}), json!({}), "");
        x.take_made(&pic, made_reply("image/png", &little_png(), "")).unwrap();
        assert!(matches!(x.lone("{s6.file}", "Copy"), Some(Held::Missing(why)) if why == "Copy: its AI step made no file"));
        assert!(matches!(x.lone("{s6.answer}", "Copy"), Some(Held::Picture { .. })), "a picture stays its answer");
        assert!(x.lone("{s9.file}", "Copy").is_none(), "no such step: plain text");
    }

    fn made_reply(mime: &str, bytes: &[u8], text: &str) -> model::Reply {
        model::Reply { text: text.into(), outputs: vec![model::Output { mime: mime.into(), bytes: bytes.to_vec(), file: None }], ..Default::default() }
    }

    fn speaking() -> (Value, Value) {
        let preset = json!({"id": "t", "provider": "openai", "model": "tts-1", "name": "TTS"});
        (json!([{"type": "ai", "id": "s1", "model": "t"}, {"type": "paste", "text": "{s1.answer}"}]), preset)
    }

    fn sound_reply() -> Vec<u8> {
        b"HTTP/1.1 200 X\r\nContent-Type: audio/mpeg\r\nContent-Length: 9\r\n\r\nID3 sound".to_vec()
    }

    // A run's temp file is gone with the run when nothing outside holds it
    #[test]
    fn made_files_go_with_the_run() {
        let (steps, preset) = speaking();
        let (port, server) = raw_server(vec![sound_reply()]);
        let mut x = exec(json!({"label": "Say", "steps": steps}), gen_settings(&preset), "Hello");
        x.ctx.dry = false;
        let (ran, _) = generating(port, || x.run_steps(&steps.as_array().unwrap()[..1], 1));
        assert_eq!(ran, Ok(true));
        assert!(server.join().unwrap()[0].starts_with("POST /v1/audio/speech "));
        let path = x.made_files["s1"].0.path.clone();
        assert_eq!(std::fs::read(&path).unwrap(), b"ID3 sound");
        drop(x);
        assert!(!path.exists());
    }

    // A Paste's clipboard names the file, so it outlives the run, for sweep_made to take; as a file, the way Explorer copies one
    #[test]
    fn pasted_file_stays() {
        let (steps, preset) = speaking();
        let (port, server) = raw_server(vec![sound_reply()]);
        let mut x = exec(json!({"label": "Say", "steps": steps}), gen_settings(&preset), "Hello");
        x.ctx.dry = false;
        let (ran, pastes) = generating(port, || x.run_steps(steps.as_array().unwrap(), 1));
        assert_eq!(ran, Ok(true));
        server.join().unwrap();
        let path = x.made_files["s1"].0.path.clone();
        assert_eq!(pastes.len(), 1);
        assert_eq!(pastes[0][..2], rowacts::file_formats(&path), "before the formats that keep it out of the histories");
        assert_eq!(pastes[0][0].0, 15, "CF_HDROP");
        drop(x);
        assert!(path.exists());
        let _ = std::fs::remove_file(&path);
    }

    // A panel turn's file is the page's: the run only borrows it
    #[test]
    fn a_panels_file_stays_with_its_page() {
        let path = std::env::temp_dir().join(format!("rondell-panel-made-{}.mp4", std::process::id()));
        std::fs::write(&path, b"V").unwrap();
        let step = json!({"type": "ai", "id": "s1"});
        let mut x = exec(json!({"steps": [step.clone()]}), json!({}), "");
        let file = Some(generate::MadeFile::kept(path.clone()));
        x.take_made(&step, model::Reply { outputs: vec![model::Output { mime: "video/mp4".into(), bytes: Vec::new(), file }], ..Default::default() }).unwrap();
        assert!(matches!(x.lone("{s1.answer}", "Copy"), Some(Held::File(f, _)) if f.path == path));
        drop(x);
        assert!(path.exists());
        let _ = std::fs::remove_file(&path);
    }

    // Save as a file: a copy by the type's own extension, marked as from the web, never over a file (N54); the run's own goes
    // with the run. Note: a row of the file's own kind
    #[test]
    fn a_file_saves_and_notes() {
        let name = format!("rondell-made-save-{}", std::process::id());
        let step = json!({"type": "ai", "id": "s1"});
        let save = json!({"type": "savefile", "id": "s2", "text": "{s1.file}", "folder": "documents", "name": name});
        let mut x = exec(json!({"steps": [step.clone(), save.clone()]}), json!({}), "");
        x.ctx.dry = false;
        x.take_made(&step, made_reply("video/mp4", b"VIDEO", "")).unwrap();
        let saved = x.savefile_step(&save);
        let path = std::path::PathBuf::from(x.var("s2.path"));
        let second = x.savefile_step(&save);
        let other = std::path::PathBuf::from(x.var("s2.path"));
        let mut zone = path.clone().into_os_string();
        zone.push(":Zone.Identifier");
        let (bytes, mark) = (std::fs::read(&path), std::fs::read_to_string(&zone));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&other);
        assert!(saved && path.to_string_lossy().ends_with(&format!("{name}.mp4")), "{path:?}");
        assert_eq!(bytes.unwrap(), b"VIDEO");
        assert!(mark.unwrap().contains("ZoneId=3"));
        assert!(second && other != path, "a name in use takes another: {other:?}");

        assert!(matches!(x.note_add("{s1.file}").unwrap(), NoteAdd::MadeFile(_, mime) if mime == "video/mp4"));
        assert!(x.note_line(&NoteStep::of(&json!({"type": "note", "what": "{s1.answer}"}))).contains("the video"));
    }

    #[test]
    fn save_names_by_mime() {
        let made = |name: &str, ext| text::save_name(name, text::Saving::Made(ext));
        assert_eq!(made("Note.txt", "mp4").as_deref(), Ok("Note.mp4"), "the default name");
        assert_eq!(made("Clip.mp4", "mp4").as_deref(), Ok("Clip.mp4"));
        assert_eq!(made("Clip", "wav").as_deref(), Ok("Clip.wav"));
        assert_eq!(made("Clip.mp3", "wav").as_deref(), Ok("Clip.mp3.wav"), "its own type, whatever it's called");
        assert!(made("run.bat", "mp4").is_err(), "N54: never a type that runs");
    }

    // `open` opens only what's allowed in its app; the rest is shown in its folder (N77)
    #[test]
    fn save_opens_only_allowed_types() {
        for name in ["Generated.mp4", "Generated.mp3", "Generated.wav", "Generated.png"] {
            assert!(!crate::notes_files::shown_in_folder(name), "{name}");
        }
        for name in ["Generated.svg", "Generated.bin", "x.bat", "x.exe"] {
            assert!(crate::notes_files::shown_in_folder(name), "{name}");
        }
    }

    // An instruction alone over an empty {selection} is no call, as a writing step's; a typed message or a file is one
    #[test]
    fn instruction_over_nothing_selected_spends_nothing() {
        let (_, preset) = gen_edit();
        let (port, server) = fake_server(vec![]);
        let step = json!({"type": "ai", "id": "s4", "model": preset["id"], "instruction": "Draw it in ink"});
        let mut x = exec(json!({"label": "Draw", "steps": [step.clone()]}), gen_settings(&preset), "");
        x.ctx.dry = false;
        let makes = generate::makes("openai", "gpt-image-2.5-sunburst");
        let (ran, _) = generating(port, || x.generate_step(&step, &preset, &makes));
        assert_eq!((ran, x.hud.as_str()), (Ok(false), "No text selected"));
        assert!(server.join().unwrap().is_empty());
    }

    // A generating model gets every Screenshot in order, a chat model still only the latest; a model that takes no
    // pictures gets none and no error; an empty one stops the step
    #[test]
    fn every_screenshot_only_for_generators() {
        let (_, preset) = gen_edit();
        let mut x = exec(json!({"steps": []}), json!({}), "");
        for (id, jpeg) in [("s1", b"A"), ("s2", b"B")] {
            x.shot_jpegs.insert(id.into(), jpeg.to_vec());
            x.shot_order.push(id.into());
        }
        x.ctx.shot = Some(screen::Shot { jpeg: b"B".to_vec(), area: [0, 0, 1, 1], bmp: None });
        let images = generate::makes("openai", "gpt-image-2.5-sunburst");
        assert_eq!(x.step_shots(&images), [b"A".as_slice(), b"B".as_slice()]);
        let chat = generate::makes("anthropic", "claude-x");
        assert!(x.step_shots(&chat).is_empty());
        assert_eq!(x.step_shot(&json!({"type": "ai"})), Some(b"B".as_slice()), "chat: the latest only");
        let speech = generate::makes("google", "gemini-3.8-flash-tts");
        assert!(speech.route.generates() && x.step_shots(&speech).is_empty(), "speech: none");
        assert_eq!(x.files_with_shots(&json!({"type": "ai"}), &preset, vec![1, 1]), Some(vec![]));
        assert_eq!(x.files_with_shots(&json!({"type": "ai"}), &preset, vec![1, 0]), None);
        assert_eq!(x.hud, "Screenshot: its shape can't be sent");
    }

    // A model that can't be used: said, with no request, and the pill ends there
    #[test]
    fn sora_is_a_plain_error() {
        let preset = json!({"id": "v", "provider": "openai", "model": "sora-2", "name": "Sora"});
        let steps = json!([{"type": "ai", "id": "s1", "model": "v", "message": "{selection}"}, {"type": "paste"}]);
        let mut x = exec(json!({"label": "Clip", "steps": steps}), gen_settings(&preset), "A cat");
        assert_eq!(x.run_steps(steps.as_array().unwrap(), 1), Ok(false));
        assert_eq!(lines(&x), [("ai".into(), "OpenAI removed Sora from its API".into(), false)]);
    }

    // Try it never makes anything (N31): no request (a closed server would fail the line), every step after it says what it
    // would do, by its lone reference; text around it stays text
    #[test]
    fn try_it_never_generates() {
        let (pill, preset) = gen_edit();
        let all = pill["steps"].as_array().unwrap();
        let (port, server) = fake_server(vec![]);
        let mut steps = vec![all[1].clone(), all[3].clone(), all[4].clone()];
        steps.extend(
            json!([
                {"type": "copy", "text": "{s4.answer}"},
                {"type": "copy", "text": "{s4.picture}"},
                {"type": "savefile", "text": "{s4.answer}", "folder": "documents"},
                {"type": "note", "what": "{s4.answer}"},
                {"type": "note", "what": "{s4.picture}", "note": "new"},
                {"type": "paste"},
                {"type": "copy", "text": "See {s4.answer}"},
            ])
            .as_array()
            .unwrap()
            .iter()
            .cloned(),
        );
        let mut x = exec(pill.clone(), gen_settings(&preset), "");
        x.ctx.vars.insert("s3.text".into(), "Typed".into());
        let (ran, pastes) = generating(port, || x.run_steps(&steps, 1));
        assert_eq!(ran, Ok(true));
        let said: Vec<String> = lines(&x).into_iter().map(|(_, t, ok)| format!("{t}{}", if ok { "" } else { " ✗" })).collect();
        assert_eq!(
            said,
            [
                "Would let you drag a region",
                "Would generate a picture with GPT Image 2.5 Sunburst",
                "Would paste a picture",
                "Would copy a picture",
                "Would copy a picture",
                "Would save Note.png in Documents",
                "Would add the picture to the current note",
                "Would add the picture to a new note",
                "Would paste a picture",
                "Would copy: See ",
            ]
        );
        assert!(server.join().unwrap().is_empty() && pastes.is_empty());
    }

    // Each step takes the picture, in a real run as far as a test may go: the bytes a Copy and a Save would write, the row
    // a Note gets (a generated one's PNG, with its own name), and a Screenshot's as before
    #[test]
    fn paste_copy_save_note_take_the_output() {
        let png = little_png();
        let mut x = exec(json!({"steps": [{"type": "ai", "id": "s4"}]}), json!({}), "");
        x.take_made(
            &json!({"type": "ai", "id": "s4"}),
            model::Reply { outputs: vec![model::Output { mime: "image/png".into(), bytes: png.clone(), file: None }], ..Default::default() },
        )
        .unwrap();
        assert_eq!(x.lone("{s4.answer}", "Copy").unwrap().into_png(), Ok(png.clone()));
        assert_eq!(screen::picture_size(&screen::to_jpeg(&png).unwrap()), Some((40, 30)), "a .jpg name: at its own size");
        let note = NoteStep::of(&json!({"type": "note", "what": "{s4.answer}", "show": "none"}));
        let c = note_command(&note, x.note_add("{s4.answer}").unwrap(), &x.ctx.press);
        let copy = &c["files"][0];
        assert_eq!((copy["name"].as_str(), copy["copy"]["bytes"].as_u64()), (Some("Generated.png"), Some(png.len() as u64)));
        let blob = copy["copy"]["blob"].as_str().unwrap();
        assert!(pure::blob_ok(blob) && blob.ends_with(".png"), "{copy}");
        assert_eq!(std::fs::read(paths::notes_files_dir().join(blob)).unwrap(), png);
        let _ = std::fs::remove_file(paths::notes_files_dir().join(blob));
        // {s1.picture} works in Paste and Save: its Screenshot keeps the pixels for them
        let (port, server) = fake_server(vec![]);
        let steps = json!([{"type": "paste", "text": "{s1.picture}"}]);
        let mut x = exec(json!({"label": "P", "steps": steps}), json!({}), "");
        x.ctx.dry = false;
        x.shot_bmps.insert("s1".into(), png.clone());
        x.shot_jpegs.insert("s1".into(), b"J".to_vec());
        let (ran, pastes) = generating(port, || x.run_steps(steps.as_array().unwrap(), 1));
        assert_eq!((ran, pastes.len(), x.hud.as_str()), (Ok(true), 1, "P  •  Done"));
        assert!(server.join().unwrap().is_empty());
        let mut x = exec(json!({"steps": []}), json!({}), "");
        x.ctx.dry = false;
        assert!(!x.savefile_step(&json!({"type": "savefile", "text": "{s1.picture}", "folder": "documents"})));
        assert_eq!(x.hud, "Save as a file: its Screenshot didn't run");
    }

    #[test]
    fn busy_pill_says_its_time() {
        assert_eq!(busy_elapsed("Gen Edit", 80), "Gen Edit 1:20...");
        assert_eq!(busy_elapsed("", 5), "Thinking 0:05...");
    }

    // A model that makes things takes pictures only, or nothing; every other row is as it was
    #[test]
    fn generating_models_attach_row() {
        let row = |preset: Value| model::model_attach(&preset);
        let image = row(json!({"provider": "openai", "model": "gpt-image-2", "name": "I"}));
        assert_eq!((&image["kinds"], image["imageMb"].as_f64(), image["totalMb"].as_u64()), (&json!(["image"]), Some(0.0), Some(50)));
        assert_eq!(row(json!({"provider": "openai", "model": "tts-1"}))["kinds"], json!([]));
        assert_eq!(row(json!({"provider": "openai", "model": "gpt-5"}))["kinds"], json!(["image", "pdf"]));
    }

    // End to end: an AI summarizes the selection, then a note step adds its answer to a picked note in the panel. Try it runs
    // the AI (a local server here) and says where the answer goes; the step's command carries the answer as plain text
    // (notes.rs note_steps takes the same command on to the note)
    #[test]
    fn summary_into_a_note() {
        let reply = json!({"choices": [{"message": {"content": "Чай: три пункта"}}]}).to_string();
        let (port, server) = fake_server(vec![(200, reply)]);
        let settings = json!({"providers": {"local": {"keySource": "none", "baseUrl": format!("http://127.0.0.1:{port}/v1")}}, "models": [{"id": "l", "provider": "local", "model": "m", "name": "Local"}]});
        let note = json!({"type": "note", "id": "s2", "what": "{s1.answer}", "note": "00000000000000b2", "noteTitle": "Tea", "show": "panel"});
        let pill = json!({"label": "Summarize", "steps": [{"type": "ai", "id": "s1", "model": "l", "instruction": "Summarize it", "message": "{selection}"}, note.clone()]});
        let mut x = exec(pill.clone(), settings, "Long text about tea");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let l = lines(&x);
        assert_eq!(l[1], ("note".into(), "Would add the AI answer to “Tea” in the panel".into(), true), "{l:?}");
        assert!(server.join().unwrap()[0].contains("Long text about tea"), "the selection went to the model");
        let c = note_command(&NoteStep::of(&note), x.note_add("{s1.answer}").unwrap(), &x.ctx.press);
        assert_eq!(c, json!({"cmd": "note", "do": "add", "note": "00000000000000b2", "show": "panel", "text": "Чай: три пункта", "target": 0}));
    }

    // A chat panel Ask AI in Try it: asked as a writing one with what its turn would send (the standard system prompt, the
    // selected text as context, what was typed), no panel; the steps after it run with its answer
    #[test]
    fn panel_ai_dry() {
        let reply = json!({"choices": [{"message": {"content": "About 93 degrees"}}]}).to_string();
        let (port, server) = fake_server(vec![(200, reply)]);
        let settings = json!({"providers": {"local": {"keySource": "none", "baseUrl": format!("http://127.0.0.1:{port}/v1")}}, "models": [{"id": "l", "provider": "local", "model": "m", "name": "Local"}]});
        let pill =
            json!({"label": "Ask", "input": "prompt", "steps": [{"type": "ai", "id": "s1", "panel": true, "model": "l", "web": true}, {"type": "paste"}]});
        let mut x = exec(pill.clone(), settings, "Water at 2000 m");
        x.ctx.vars.insert("prompt".into(), "boiling point?".into());
        assert!(x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap(), "the pill went on");
        assert_eq!(
            lines(&x),
            [
                ("ai".into(), "Local answered: About 93 degrees".into(), true),
                ("paste".into(), "Would replace the selection with: About 93 degrees".into(), true)
            ]
        );
        assert_eq!(x.var("s1.answer"), "About 93 degrees");
        let sent = &server.join().unwrap()[0];
        assert!(
            sent.contains("The current date is 2026-10-14.") && sent.contains("<selected_text>\\nWater at 2000 m\\n</selected_text>\\n\\nboiling point?"),
            "{sent}"
        );
        assert!(!x.answered, "no panel");
    }

    // A chat panel Ask AI waits for its turn's answer; none (an error, Stop, its worker gone) or a stopped run ends the pill
    #[test]
    fn panel_ai_waits_for_its_answer() {
        let cancel = CancelToken::new();
        let (tx, rx) = mpsc::channel();
        let said = answers::Answered { text: "the answer".into(), made: Vec::new() };
        tx.send(answers::Answered { text: said.text.clone(), made: Vec::new() }).unwrap();
        assert_eq!(answer_text(&rx, &cancel), Some(said));
        let made = answers::Answered { text: String::new(), made: vec![model::Output { mime: "image/png".into(), bytes: vec![1], file: None }] };
        tx.send(answers::Answered { text: String::new(), made: made.made.clone() }).unwrap();
        assert_eq!(answer_text(&rx, &cancel), Some(made), "a picture alone is an answer");
        tx.send(answers::Answered::default()).unwrap();
        assert_eq!(answer_text(&rx, &cancel), None, "the turn ended without one");
        drop(tx);
        assert_eq!(answer_text(&rx, &cancel), None, "its worker gone");
        let (_tx, rx) = mpsc::channel::<answers::Answered>();
        cancel.cancel();
        assert_eq!(answer_text(&rx, &cancel), None, "the run stopped");
    }

    // A chat panel turn that made a picture: a Paste of its lone {s4.answer} after it takes the picture, with the panel on
    #[test]
    fn a_panel_turns_picture_goes_on_to_paste() {
        let png = little_png();
        let step = json!({"type": "ai", "id": "s4", "panel": true});
        let paste = json!({"type": "paste", "id": "s5", "text": "{s4.answer}"});
        let mut x = exec(json!({"label": "Draw", "steps": [step.clone(), paste.clone()]}), json!({}), "");
        x.ctx.dry = false;
        let (tx, rx) = mpsc::channel();
        tx.send(answers::Answered { text: String::new(), made: vec![model::Output { mime: "image/png".into(), bytes: png.clone(), file: None }] }).unwrap();
        assert_eq!(x.took_answer(&step, &rx), Ok(true));
        assert_eq!((x.var("s4.answer"), x.last_made.as_deref()), (String::new(), Some("s4")));
        let (ran, pastes) = generating(1, || x.run_step(&paste, 1));
        assert_eq!(ran, Ok(true));
        let want: Vec<(u32, Vec<u8>)> = clipboard::image_formats(&png).unwrap().into_iter().map(|(f, b)| (f, b.into_owned())).collect();
        assert_eq!(pastes[0][..want.len()], want[..]);
    }

    // A chat panel Ask AI on a generating model gets every Screenshot; nothing typed or selected spends nothing; a writing
    // model's turn sends none (its answer_step reads what it sends)
    #[test]
    fn panel_shots_only_for_generators() {
        let (_, preset) = gen_edit();
        let settings = gen_settings(&preset);
        let step = json!({"type": "ai", "id": "s4", "panel": true, "model": preset["id"]});
        let mut x = exec(json!({"label": "Draw", "steps": [step.clone()]}), settings, "");
        x.ctx.dry = false;
        let makes = generate::makes("openai", "gpt-image-2.5-sunburst");
        let (none, _) = generating(1, || x.panel_shots(&step, &preset, &makes));
        assert_eq!(none, None, "nothing to make");
        assert_eq!(x.hud, "No text selected");
        for (id, jpeg) in [("s1", b"WHOLE".as_slice()), ("s2", b"CROP".as_slice())] {
            x.shot_jpegs.insert(id.into(), jpeg.to_vec());
            x.shot_order.push(id.into());
        }
        x.ctx.vars.insert("prompt".into(), "A fox".into());
        let (shots, _) = generating(1, || x.panel_shots(&step, &preset, &makes));
        assert_eq!(shots, Some(vec![b"WHOLE".to_vec(), b"CROP".to_vec()]));
        let chat = json!({"id": "c", "provider": "anthropic", "model": "claude-haiku-5-5"});
        assert_eq!(x.panel_shots(&step, &chat, &generate::makes("anthropic", "claude-haiku-5-5")), Some(Vec::new()));
    }

    // One rule on both paths: an instruction over nothing selected stops, with a Screenshot it's something to send
    #[test]
    fn a_screenshot_with_an_instruction_is_something_to_send() {
        let (_, preset) = gen_edit();
        let makes = generate::makes("openai", "gpt-image-2.5-sunburst");
        let (port, server) = fake_server(vec![(200, images_reply(&little_png()))]);
        let step = json!({"type": "ai", "id": "s4", "model": preset["id"], "instruction": "Make it watercolor"});
        let mut x = exec(json!({"label": "Draw", "steps": [step.clone()]}), gen_settings(&preset), "");
        x.ctx.dry = false;
        x.shot_jpegs.insert("s1".into(), b"SHOT".to_vec());
        x.shot_order.push("s1".into());
        let (ran, _) = generating(port, || x.generate_step(&step, &preset, &makes));
        assert_eq!(ran, Ok(true), "{}", x.hud);
        let sent = &server.join().unwrap()[0];
        let body: Value = serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!((body["prompt"].as_str(), body["images"].as_array().map(Vec::len)), (Some("Make it watercolor"), Some(1)));

        let panel = json!({"type": "ai", "id": "s4", "panel": true, "model": preset["id"], "instruction": "Make it watercolor"});
        let mut x = exec(json!({"label": "Draw", "steps": [panel.clone()]}), gen_settings(&preset), "");
        x.ctx.dry = false;
        let (none, _) = generating(1, || x.panel_shots(&panel, &preset, &makes));
        assert_eq!((none, x.hud.as_str()), (None, "No text selected"), "the instruction alone pays for nothing");
        x.shot_jpegs.insert("s1".into(), b"SHOT".to_vec());
        x.shot_order.push("s1".into());
        let (shots, _) = generating(1, || x.panel_shots(&panel, &preset, &makes));
        assert_eq!(shots, Some(vec![b"SHOT".to_vec()]));
    }

    // A Screenshot with no instruction and nothing selected has no prompt to send, on both paths: no {"prompt":""} is paid for
    #[test]
    fn a_screenshot_alone_is_no_prompt() {
        let (_, preset) = gen_edit();
        let makes = generate::makes("openai", "gpt-image-2.5-sunburst");
        let (port, server) = fake_server(vec![]);
        for panel in [false, true] {
            let step = json!({"type": "ai", "id": "s4", "panel": panel, "model": preset["id"]});
            let mut x = exec(json!({"label": "Draw", "steps": [step.clone()]}), gen_settings(&preset), "");
            x.ctx.dry = false;
            x.shot_jpegs.insert("s1".into(), b"SHOT".to_vec());
            x.shot_order.push("s1".into());
            if panel {
                let (none, _) = generating(port, || x.panel_shots(&step, &preset, &makes));
                assert_eq!(none, None);
            } else {
                let (ran, _) = generating(port, || x.generate_step(&step, &preset, &makes));
                assert_eq!(ran, Ok(false));
            }
            assert_eq!(x.hud, "No text selected", "panel: {panel}");
        }
        assert!(server.join().unwrap().is_empty());
    }

    // Try it's Input gives no text, so Make with AI's Prompt is empty there: it still says what a run would do, as mockTryStep
    #[test]
    fn try_it_makes_from_an_input_that_gave_nothing() {
        let (_, preset) = gen_edit();
        let steps = json!([
            {"type": "ask", "id": "s1", "mode": "type", "question": "What should it make?"},
            {"type": "ai", "id": "s2", "model": preset["id"], "instruction": "", "message": "{s1.text}"},
            {"type": "paste", "text": "{s2.answer}"},
        ]);
        let mut x = exec(json!({"label": "Make", "steps": steps}), gen_settings(&preset), "");
        let (ran, _) = generating(1, || x.run_steps(steps.as_array().unwrap(), 1));
        assert_eq!(ran, Ok(true));
        let said: Vec<String> = lines(&x).into_iter().map(|(_, t, _)| t).collect();
        assert_eq!(
            said,
            ["Would ask “What should it make?” (Try it doesn't ask)", "Would generate a picture with GPT Image 2.5 Sunburst", "Would paste a picture"]
        );
    }

    // Make with AI starts with no model: the run and Try it say so, not "Model not found: "
    #[test]
    fn no_model_chosen() {
        let (_, preset) = gen_edit();
        let steps = json!([{"type": "ai", "id": "s2", "model": "", "message": "A fox"}, {"type": "paste"}]);
        let mut x = exec(json!({"label": "Make", "steps": steps}), gen_settings(&preset), "");
        assert_eq!(x.run_steps(steps.as_array().unwrap(), 1), Ok(false));
        assert_eq!(lines(&x), [("ai".into(), "No model chosen".into(), false)]);
    }

    // A picture from a download arrives with only its file: read in for every picture reader, the file gone with it. One that
    // won't read is no lost video: a file for the steps after it
    #[test]
    fn a_downloaded_picture_becomes_the_picture() {
        let png = little_png();
        let step = json!({"type": "ai", "id": "s4"});
        let mut x = exec(json!({"steps": [step.clone()]}), json!({}), "");
        let file = generate::MadeFile::write(&png, "image/png").unwrap();
        let path = file.path.clone();
        x.take_made(
            &step,
            model::Reply { outputs: vec![model::Output { mime: "image/png".into(), bytes: Vec::new(), file: Some(file) }], ..Default::default() },
        )
        .unwrap();
        assert_eq!(x.lone("{s4.answer}", "Copy").unwrap().into_png(), Ok(png.clone()));
        assert_eq!(x.lone("{s4.picture}", "Copy").unwrap().into_png(), Ok(png));
        assert!(!path.exists() && !x.made_files.contains_key("s4"), "nothing left over");

        let mut x = exec(json!({"steps": [step.clone()]}), json!({}), "");
        let bad = generate::MadeFile::write(b"GIF8 not one", "image/gif").unwrap();
        x.take_made(
            &step,
            model::Reply { outputs: vec![model::Output { mime: "image/gif".into(), bytes: Vec::new(), file: Some(bad.clone()) }], ..Default::default() },
        )
        .unwrap();
        assert_eq!(x.last_made.as_deref(), Some("s4"));
        assert!(matches!(x.lone("{s4.answer}", "Copy"), Some(Held::File(f, m)) if f == bad && m == "image/gif"));
    }

    // The Chat panel step's Show: a model's picture in Try it says so; a Screenshot's stays out of an answer page (N42)
    #[test]
    fn panel_show_takes_only_what_a_model_made() {
        let step = json!({"type": "panel", "action": "show", "text": "{s4.answer}"});
        let mut x = exec(json!({"label": "Draw"}), json!({}), "");
        x.take_made(
            &json!({"type": "ai", "id": "s4"}),
            model::Reply { outputs: vec![model::Output { mime: "image/png".into(), bytes: little_png(), file: None }], ..Default::default() },
        )
        .unwrap();
        assert_eq!(x.run_steps(&[step], 1), Ok(true));
        assert_eq!(lines(&x).last().map(|l| l.1.as_str()), Some("Would show a picture in the panel"));
        x.shot_jpegs.insert("s1".into(), b"SHOT".to_vec());
        assert_eq!(x.run_steps(&[json!({"type": "panel", "action": "show", "text": "{s1.picture}"})], 1), Ok(false));
        assert_eq!(x.hud, "Chat panel: nothing to show");
    }

    // What a step gave, on its trace line (docs/data-flow.md)
    #[test]
    fn trace_outs() {
        let mut e = TraceEntry { step: "ai".into(), text: "Claude: hi".into(), ok: true, ms: UNSET, path: vec![json!(1)], out: None };
        assert_eq!(trace_line(&e), json!({"step": "ai", "text": "Claude: hi", "ok": true, "ms": 0, "path": [1]}), "no out: none on the line");
        let long = "é".repeat(2500);
        e.out = Some(step_out("s3", None, json!({"answer": long})));
        let line = trace_line(&e);
        assert_eq!((line["out"]["id"].as_str(), line["out"].get("of")), (Some("s3"), None), "of only when given");
        assert_eq!(line["out"]["fields"]["answer"].as_str().unwrap().chars().count(), 2000, "cut to 2,000 characters");
        assert_eq!(step_out("", Some(Value::Null), json!({"found": "No"})), json!({"id": null, "of": null, "fields": {"found": "No"}}));

        // Find on screen: the fractions as Jev gave them, and on a Screenshot the screen px Render element drew
        let found = jev::Found { edges: [0.31, 0.36, 0.42, 0.5], confidence: 0.853719 };
        let fields = json!({"found": "Yes", "left": 0.42, "top": 0.31, "right": 0.5, "bottom": 0.36, "confidence": 85});
        assert_eq!(found_fields(&found, None), fields, "an attached image: no pixels");
        let mut px = fields.clone();
        for (k, v) in [
            ("x", 2995),
            ("y", 446),
            ("width", 205),
            ("height", 73),
            ("spot_cx", 3097),
            ("spot_cy", 482),
            ("spot_left", 2995),
            ("spot_top", 446),
            ("spot_right", 3200),
            ("spot_bottom", 519),
            ("spot_width", 205),
            ("spot_height", 73),
        ] {
            px[k] = v.into();
        }
        px["spot"] = "2995, 446, 205, 73".into();
        assert_eq!(found_fields(&found, Some([1920, 0, 4480, 1440])), px, "its spot and parts, and the old x, y, width, height");
        assert_eq!(found_fields(&jev::Found { confidence: 0.125, ..found }, None)["confidence"], 13, "a whole percent, half up");

        let jpeg = screen::image_jpeg(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/settings.png")).unwrap();
        let shot = screen::Shot { jpeg, area: [-1360, 0, 0, 900], bmp: None };
        let picture = shot_picture(&shot).unwrap();
        assert_eq!((picture["w"].as_i64(), picture["h"].as_i64()), (Some(1360), Some(900)), "the captured area's size");
        let thumb = picture["thumb"].as_str().unwrap();
        assert!(thumb.starts_with("data:image/jpeg;base64,/9j/") && thumb.len() < 80_000, "{} bytes", thumb.len());
    }

    // A step's fields are {id.field} for the steps after it: text as it is, numbers plainly, no picture; a step that
    // didn't give one (or has no id) leaves it empty, though an ai step without an id is still {result}. The trace gets
    // them as JSON.
    #[test]
    fn steps_give_their_fields_by_id() {
        let pill = json!({"steps": [{"type": "copy", "text": "{s1.answer}|{s2.x},{s2.confidence}|{s2.picture}|{s9.x}|{result}"}]});
        let mut x = exec(pill.clone(), json!({}), "");
        x.ctx.vars.insert("result".into(), "the latest".into());
        x.give(&json!({"id": "s1"}), json!({"answer": "Barack Obama {s2.x}"}), None);
        x.give(&json!({"id": "s2"}), json!({"x": -812, "confidence": 0.85, "picture": {"thumb": "data:", "w": 1, "h": 1}}), Some(json!("s1")));
        x.give(&json!({"type": "ai"}), json!({"answer": "no id"}), None);
        assert!(x.ctx.trace.is_empty(), "outside Try it nothing goes in a trace");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x)[0].1, "Would copy: Barack Obama {s2.x}|-812,0.85|||no id");
        assert!(!x.ctx.vars.contains_key("s2.picture") && !x.ctx.vars.keys().any(|k| k.starts_with('.')));
        // In Try it: on the running step's line
        x.entry = Some(0);
        x.give(&json!({"id": "s4"}), json!({"decision": "Yes", "confidence": 0.97}), None);
        assert_eq!(x.ctx.trace[0].out, Some(json!({"id": "s4", "fields": {"decision": "Yes", "confidence": 0.97}})));
        assert_eq!((x.var("s4.decision"), x.var("s4.confidence")), ("Yes".into(), "0.97".into()));
    }

    // A local server that answers each request in turn with (status, body); its port, and what it was sent
    pub(crate) fn fake_server(replies: Vec<(u16, String)>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        raw_server(
            replies.into_iter().map(|(status, body)| format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()).collect(),
        )
    }

    // The same, each reply whole as bytes: its own headers, a body that isn't text or is cut short
    pub(crate) fn raw_server(replies: Vec<Vec<u8>>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            // Not for ever: a client that gave up leaves replies unasked for, and the test joins this thread
            listener.set_nonblocking(true).unwrap();
            let accept = || {
                let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
                loop {
                    match listener.accept() {
                        Ok((s, _)) => break s.set_nonblocking(false).ok().map(|()| s),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < until => {
                            std::thread::sleep(std::time::Duration::from_millis(2))
                        }
                        Err(_) => break None,
                    }
                }
            };
            for reply in replies {
                let Some(mut s) = accept() else { break };
                // the headers, then as much body as they announce
                let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let whole = text.find("\r\n\r\n").is_some_and(|end| {
                        let length = text[..end]
                            .to_ascii_lowercase()
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
                        got.len() >= end + 4 + length.unwrap_or(0)
                    });
                    if n == 0 || whole {
                        break;
                    }
                }
                seen.push(String::from_utf8_lossy(&got).into_owned());
                // Each connection takes one request and ends, so it says so: told nothing, WinHTTP sends the next request on this
                // one until it sees the close, and a close that comes after that send fails the request
                let head = reply.windows(2).position(|w| w == b"\r\n").map_or(0, |i| i + 2);
                let reply = [&reply[..head], b"Connection: close\r\n", &reply[head..]].concat();
                let _ = s.write_all(&reply);
            }
            seen
        });
        (port, server)
    }

    // API call: a run sends a GET (headers and URL values filled in, no body) and gives its status, text and reply
    // fields; a JSON body gets its references JSON-escaped; another status fails the step with it. Try it never sends:
    // every method is only described, by its host
    #[test]
    fn api_calls() {
        let reply = r#"{"data": {"items": [{"name": "first"}]}, "n": 3}"#;
        let (port, server) = fake_server(vec![(200, reply.into()), (200, "{}".into()), (404, "nope".into())]);
        let url = format!("http://127.0.0.1:{port}/v1?q={{selection}}");
        let plain = format!("http://127.0.0.1:{port}/v2");
        let get = json!({"type": "api", "id": "s1", "url": url, "headers": "X-Token: {selection}", "body": "never sent", "fields": ["data.items.0.name", "n", "gone"]});
        let post = json!({"type": "api", "id": "s2", "method": "POST", "url": plain, "body": r#"{"text": "{s9.note}"}"#});
        let pill = json!({"steps": [get, post, {"type": "api", "id": "s3", "method": "GET", "url": plain}]});
        let mut x = exec(pill.clone(), json!({}), "a cat");
        x.ctx.dry = false;
        x.ctx.vars.insert("s9.note".into(), "say \"hi\"\nbye".into());
        assert!(!x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap());
        assert_eq!(x.hud, "API call · 404");
        let vars = ["s1.data_items_0_name", "s1.n", "s1.status", "s1.gone", "s2.status", "s3.status", "s3.text"].map(|k| x.var(k));
        assert_eq!(vars, ["first", "3", "200", "", "200", "404", "nope"].map(String::from), "a 404 gives status and text");
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("GET /v1?q=a%20cat HTTP/1.1\r\n"), "{}", seen[0]);
        assert!(seen[0].contains("\r\nX-Token: a cat\r\n") && !seen[0].contains("never sent"), "{}", seen[0]);
        let body = seen[1].split("\r\n\r\n").nth(1).unwrap_or("");
        let sent: Value = serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}"));
        assert_eq!(sent["text"], "say \"hi\"\nbye", "the reference JSON-escaped");

        let said = |x: &Exec| x.ctx.trace.iter().map(|e| (e.text.clone(), e.ok)).collect::<Vec<_>>();
        let pill = json!({"steps": [
            {"type": "api", "url": "https://api.example.com/v1/send?text={selection}"},
            {"type": "api", "method": "POST", "url": "https://api.example.com/v1/items?key=k1", "body": "{selection}"},
            {"type": "api", "method": "DELETE", "url": "https://api.example.com/v1/items/7"},
            {"type": "api", "method": "patch", "url": "https://api.example.com/v1/items/7"},
            {"type": "api", "url": "ftp://x.test/"},
        ]});
        let mut x = exec(pill.clone(), json!({}), "a cat");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let want = [
            ("Would send GET to api.example.com", true), // a GET can act too (a bot, a webhook)
            ("Would send POST to api.example.com", true),
            ("Would send DELETE to api.example.com", true),
            ("Would send PATCH to api.example.com", true), // a hand-written lowercase method stays that method
            ("API call: not a web address", false),
        ];
        assert_eq!(said(&x), want.map(|(t, ok)| (t.to_string(), ok)));
        assert!(x.ctx.trace.iter().all(|e| e.out.is_none()), "a described call gives nothing");
        let bad = json!({"steps": [{"type": "api", "url": "https://x.test/", "headers": "no colon"}]});
        let mut x = exec(bad.clone(), json!({}), "");
        x.run_steps(bad["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(said(&x), [("API call: a header needs Name: value".to_string(), false)]);
    }

    // The startup sweep takes only another process's Screenshot files, by their exact name; a run writes none
    #[test]
    fn screenshot_files_swept() {
        assert!(other_shot(&brand::named("Rondell.screenshot-4242-0.jpg"), 7));
        assert!(other_shot(&brand::named("Rondell.screenshot-1-17.jpg"), 7));
        assert!(!other_shot(&brand::named("Rondell.screenshot-7-3.jpg"), 7), "our own");
        for name in ["Rondell.screenshot-4242-0.png", "Rondell.screenshot-4242-0.jpg.txt", "rondell-screenshot-4242-0.jpg"] {
            assert!(!other_shot(&brand::named(name), 7), "{name}");
        }
        for name in [
            "Rondell.screenshot-4242.jpg",
            "Rondell.screenshot--0.jpg",
            "Rondell.screenshot-4242-.jpg",
            "Rondell.screenshot-42a-0.jpg",
            "Rondell.screenshot-4242-0-1.jpg",
        ] {
            assert!(!other_shot(&brand::named(name), 7), "{name}");
        }
        let mut x = exec(json!({"steps": []}), json!({}), "");
        x.ctx.shot = Some(screen::Shot { jpeg: vec![1, 2, 3], area: [0, 0, 1, 1], bmp: None });
        let claude = json!({"name": "Claude", "provider": "anthropic", "model": "claude-x"});
        assert_eq!(x.step_files(&json!({"type": "ai"}), &claude), Some(vec![]), "no file for it");
        assert_eq!(x.step_shot(&json!({"type": "ai"})), Some(&[1u8, 2, 3][..]));
        assert_eq!(x.step_shot(&json!({"type": "ai", "panel": true})), None, "a chat panel one's turn sends none");
        x.ctx.shot = Some(screen::Shot { jpeg: vec![], area: [0, 0, 1, 1], bmp: None });
        assert_eq!((x.step_files(&json!({"type": "ai"}), &claude), x.hud.as_str()), (None, "Screenshot: its shape can't be sent"));
    }

    // An attached picture over the cap is refused unread (Read text and Find by text read it whole)
    #[test]
    fn attached_picture_cap() {
        let path = std::env::temp_dir().join(format!("rondell-picture-cap-{}.png", std::process::id()));
        std::fs::File::create(&path).unwrap().set_len((1 << 20) + 1).unwrap();
        assert_eq!(read_picture(&path, 1 << 20), Err("the attached image is over 1 MB".to_string()));
        assert_eq!(read_picture(&path, 2 << 20).map(|b| b.len()), Ok((1 << 20) + 1));
        let _ = std::fs::remove_file(&path);
        assert_eq!(read_picture(&path, 1 << 20), Err("the attached image couldn't be read".to_string()));
    }

    // An API call's 2xx reply past API_MAX fails the step, never gives a cut reply
    #[test]
    fn api_call_reply_too_large() {
        let (port, server) = fake_server(vec![(200, "x".repeat(API_MAX + 1))]);
        let pill = json!({"steps": [{"type": "api", "id": "s1", "url": format!("http://127.0.0.1:{port}/")}]});
        let mut x = exec(pill.clone(), json!({}), "");
        x.ctx.dry = false;
        assert!(!x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap());
        assert_eq!((x.hud.as_str(), x.var("s1.text")), ("API call: the reply is over 2 MB", String::new()));
        server.join().unwrap();
    }

    // An API call's {key.<name>} (N84): filled into its header and URL at send time for the key's own host; another host or
    // a missing key is refused before anything is sent; the value never reaches the run's vars, and Try it reads none.
    // Any other step's key reference is empty.
    #[test]
    fn api_call_keys() {
        // the first reply echoes what it was sent: the key as it is, URL-encoded and inside JSON
        let echo = json!({"auth": "Bearer t/1 x", "url": "/sent?k=t%2F1%20x", "seen": {"k": "t/1 x"}}).to_string();
        let (port, server) = fake_server(vec![(200, echo.clone()), (200, "{}".into())]);
        let settings = json!({"apiKeys": [{"name": "mine", "host": "127.0.0.1", "key": crate::settings::protect("t/1 x").unwrap()},
            {"name": "other", "host": "api.github.com", "key": crate::settings::protect("o").unwrap()}, {"name": "bad", "host": "127.0.0.1", "key": "not a blob"},
            {"name": "web", "host": "x.test", "key": crate::settings::protect("w").unwrap()}]});
        let api = |path: &str, key: &str| json!({"type": "api", "id": "s1", "url": format!("http://127.0.0.1:{port}/{path}?k={{key.mine}}"), "headers": format!("Authorization: Bearer {{key.{key}}}"), "fields": ["auth", "url", "seen"]});
        let run = |step: Value| {
            let pill = json!({"steps": [step]});
            let mut x = exec(pill.clone(), settings.clone(), "");
            x.ctx.dry = false;
            let ok = x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            assert!(!x.ctx.vars.iter().any(|(k, v)| k.starts_with("key.") || v.contains("t/1 x") || v.contains("t%2F1%20x")), "never in the run's vars");
            (ok, x.hud.clone(), ["s1.text", "s1.auth", "s1.url", "s1.seen"].map(|k| x.var(k)))
        };
        let (ok, hud, gave) = run(api("sent", "mine"));
        assert_eq!((ok, hud.as_str()), (true, ""));
        let text = echo.replace("t/1 x", "").replace("t%2F1%20x", "");
        assert_eq!(gave, [text.as_str(), "Bearer ", "/sent?k=", r#"{"k":""}"#].map(String::from), "the echo given without the key");
        let run = |step: Value| {
            let (ok, hud, _) = run(step);
            (ok, hud)
        };
        assert_eq!(
            run(json!({"type": "api", "url": "http://x.test/?k={key.web}"})),
            (false, "API call: a key goes only over https".into()),
            "refused before sending"
        );
        assert_eq!(run(api("x", "other")), (false, "API call: the key other is only for api.github.com".into()));
        assert_eq!(run(api("x", "nope")), (false, "API call: no key named nope".into()));
        assert_eq!(run(api("x", "bad")), (false, "API call: no key named bad".into()));
        assert!(run(api("last", "mine")).0);
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("GET /sent?k=t%2F1%20x HTTP/1.1\r\n") && seen[0].contains("\r\nAuthorization: Bearer t/1 x\r\n"), "{}", seen[0]);
        assert!(seen[1].starts_with("GET /last?"), "the refused calls sent nothing: {}", seen[1]);

        // Try it: whether each key is there and for the host, no value read (bad's can't be); another step's is empty
        let said = |steps: Value| {
            let mut x = exec(json!({"steps": steps}), settings.clone(), "");
            x.run_steps(steps.as_array().unwrap(), 1).unwrap();
            x.ctx.trace.iter().map(|e| (e.text.clone(), e.ok)).collect::<Vec<_>>()
        };
        let want = [("Would send GET to 127.0.0.1", true), ("Would copy: [] {key.Mine}", true), ("API call: no key named nope", false)];
        assert_eq!(
            said(json!([api("x", "bad"), {"type": "copy", "text": "[{key.mine}] {key.Mine}"}, api("x", "nope")])),
            want.map(|(t, ok)| (t.to_string(), ok))
        );
        assert_eq!(said(json!([api("x", "other")])), [("API call: the key other is only for api.github.com".to_string(), false)]);
        let web = |url: &str| said(json!([{"type": "api", "url": url}]));
        assert_eq!(web("https://x.test/?k={key.web}"), [("Would send GET to x.test".to_string(), true)]);
        assert_eq!(web("http://x.test/?k={key.web}"), [("API call: a key goes only over https".to_string(), false)]);
    }

    // A model's key never goes in an API call's body (a model may hand it back rewritten, past text::scrub): a provider's
    // own, or a named key to a model's host (a provider's, or this PC's own: the local server's), refused before any key is
    // read, in a run and in Try it, with nothing sent. A named key to another host may go in the body; in a header any goes.
    #[test]
    fn api_call_key_never_in_body() {
        let (port, server) = fake_server(vec![(200, "{}".into())]);
        let key = |name: &str, host: &str| json!({"name": name, "host": host, "key": crate::settings::protect("t1").unwrap()});
        let settings = json!({"apiKeys": [key("mine", "127.0.0.1"), key("loc", "localhost"), key("gw", "api.mistral.ai"), key("hook", "hooks.example.net")],
            "providers": {"openai": {"keySource": "paste", "key": crate::settings::protect("sk-o").unwrap()}}});
        let to = |host: &str, path: &str, headers: &str, body: &str| json!({"type": "api", "method": "POST", "url": format!("{host}/{path}"), "headers": headers, "body": body});
        let local = format!("http://127.0.0.1:{port}");
        let post = |path: &str, headers: &str, body: &str| to(&local, path, headers, body);
        let run = |step: Value, dry: bool| {
            let pill = json!({"steps": [step]});
            let mut x = exec(pill.clone(), settings.clone(), "");
            x.ctx.dry = dry;
            let ok = x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            (ok, x.hud.clone())
        };
        let refused = (false, "API call: a model's key goes only in a header or the address".to_string());
        for dry in [false, true] {
            assert_eq!(run(post("body", "", r#"{"k": "{key.mine}"}"#), dry), refused, "the local model's host, dry {dry}");
            assert_eq!(run(post("body", "", "token={key.openai}"), dry), refused, "a provider's key, dry {dry}");
            assert_eq!(run(to(&format!("http://localhost:{port}"), "body", "", r#"{"k": "{key.loc}"}"#), dry), refused, "this PC's localhost, dry {dry}");
            assert_eq!(run(to("https://hooks.example.net", "in", "", "token={key.openai}"), dry), refused, "a provider's key anywhere, dry {dry}");
            assert_eq!(run(to("https://api.mistral.ai", "x", "", r#"{"k": "{key.gw}"}"#), dry), refused, "a provider's host, dry {dry}");
        }
        assert!(run(post("head", "Authorization: Bearer {key.mine}", r#"{"q": 1}"#), true).0);
        assert_eq!(run(post("head", "Authorization: Bearer {key.mine}", r#"{"q": 1}"#), false), (true, String::new()));
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("POST /head ") && seen[0].contains("\r\nAuthorization: Bearer t1\r\n"), "the refused calls sent nothing: {}", seen[0]);
        // Try it: a named key in the body to a host that's no model's is described, nothing sent
        let hook = json!({"steps": [to("https://hooks.example.net", "in", "", r#"{"k": "{key.hook}"}"#)]});
        let mut x = exec(hook.clone(), settings.clone(), "");
        assert!(x.run_steps(hook["steps"].as_array().unwrap(), 1).unwrap());
        assert_eq!(x.ctx.trace.iter().map(|e| (e.text.as_str(), e.ok)).collect::<Vec<_>>(), [("Would send POST to hooks.example.net", true)]);
    }

    // Try it's run of an Ask AI step against a local TypeSafe (jev::ASK_URL), its Screenshot s1 already taken
    fn ask_ai_run(steps: Value, replies: Vec<(u16, Value)>, prompt: &str, sample: &str) -> (Exec, Vec<String>) {
        ask_ai_run_with(steps, replies, prompt, sample, |_| {})
    }

    // The same with `setup` run just before the steps
    fn ask_ai_run_with(steps: Value, replies: Vec<(u16, Value)>, prompt: &str, sample: &str, setup: impl FnOnce(&mut Exec)) -> (Exec, Vec<String>) {
        let (port, server) = fake_server(replies.into_iter().map(|(status, body)| (status, body.to_string())).collect());
        jev::ASK_URL.with(|u| *u.borrow_mut() = Some(format!("http://127.0.0.1:{port}/")));
        let settings = json!({"providers": {"typesafe": {"keySource": "paste", "key": crate::settings::protect("k").unwrap()}}});
        let pill = json!({"label": "P", "steps": steps});
        let mut x = exec(pill.clone(), settings, sample);
        x.ctx.vars.insert("prompt".into(), prompt.into());
        x.shots.insert("s1".into(), [0, 0, 1000, 500]);
        x.shot_jpegs.insert("s1".into(), b"JPG".to_vec());
        x.shot_id = Some("s1".into());
        setup(&mut x);
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        jev::ASK_URL.with(|u| *u.borrow_mut() = None);
        (x, server.join().unwrap())
    }

    // Ask AI that decides: every question in one request to Jev; each answer is its id's, with its confidence; a question
    // that fails gives nothing and the pill goes on, unless all did; lanes only for one yes/no question
    #[test]
    fn ask_ai_answers_every_question() {
        let mixed = |questions: Value| {
            json!([{"type": "ai", "id": "s2", "model": "jev", "input": "{s1.picture}", "questions": questions, "yes": "stop", "yesSteps": [{"type": "notify", "text": "lane"}]},
                   {"type": "copy", "text": "{s2.q1}|{s2.q1_confidence}|{s2.q2}|{s2.q2_confidence}|{s2.q3}|{s2.q4}|{s2.q4_cx}|{s2.q4_found}|{s2.q4_confidence}"}])
        };
        let questions = json!([{"id": "q1", "kind": "yesno", "text": "Is it drinkable?", "name": "Drinkable"},
            {"id": "q2", "kind": "sort", "text": "What kind?", "name": "Kind", "choices": [{"name": "Cleaning", "about": "Soap, {prompt}"}, {"name": "Food"}]},
            {"id": "q3", "kind": "rate", "text": "How tidy?", "name": "Tidy", "levels": ["Messy", "OK", "Tidy"]},
            {"id": "q4", "kind": "find", "text": "Where is the {prompt}?", "name": "Water molecule"}]);
        let answers = json!({"q1": {"type": "noul", "noul": 0.91},
            "q2": {"type": "choice", "choice": "Cleaning", "confidence": 0.88, "probabilities": {"Cleaning": 0.9, "Food": 0.1}},
            "q3": {"type": "score", "score": 1.1, "confidence": 0.7, "probabilities": {"0": 0.1, "1": 0.7, "2": 0.2}},
            "q4-found": {"type": "noul", "noul": 0.93}, "q4": {"type": "box", "box": {"top": 0.5, "bottom": 0.6, "left": 0.25, "right": 0.5}, "confidence": 0.9}});
        let (x, sent) = ask_ai_run(mixed(questions.clone()), vec![(200, json!({"answers": answers}))], "molecule", "");
        let l = lines(&x);
        assert_eq!(
            l[0],
            ("ai".into(), "Answered 4 questions\nDrinkable · Yes 91%\nKind · Cleaning 88%\nTidy · OK 70%\nWater molecule · 250×50 at 250, 250".into(), true)
        );
        assert_eq!(l[1].1, "Would copy: Yes|91|Cleaning|88|OK|250, 250, 250, 50|375|Yes|90", "no lane with four questions");
        assert_eq!((l.len(), x.ctx.trace[0].out.as_ref().map(|o| o["of"].clone())), (2, Some(json!("s1"))), "the spot is on Screenshot s1");
        let body: Value = serde_json::from_str(sent[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(
            sent[0].to_ascii_lowercase().contains("typesafe-danger-zone-images: true") && body["model"] == "jev-1.14.0",
            "one request with the picture: {}",
            sent[0]
        );
        assert_eq!(
            (body["questions"]["q2"]["criteria"]["Cleaning"].as_str(), body["questions"].as_object().unwrap().len()),
            (Some("Soap, molecule"), 5),
            "templates filled in"
        );
        assert!(body["questions"]["q4"]["instructions"].as_str().unwrap().contains("Where is the molecule?"));

        // A question refused before sending and one without an answer: named, given nothing; the pill goes on
        let mut some = questions.clone();
        some[1]["choices"] = json!([]);
        let mut partial = answers.clone();
        partial.as_object_mut().unwrap().remove("q3");
        let (x, sent) = ask_ai_run(mixed(some), vec![(200, json!({"answers": partial}))], "molecule", "");
        let want = "Answered 2 of 4 questions\nDrinkable · Yes 91%\nAsk AI · Kind: Sort into needs 1 to 255 choices\nTidy · Jev: no answer to this question\nWater molecule · 250×50 at 250, 250";
        assert_eq!((x.ctx.trace[0].text.as_str(), x.ctx.trace[0].ok), (want, true));
        assert_eq!(x.ctx.trace[1].text, "Would copy: Yes|91||||250, 250, 250, 50|375|Yes|90");
        assert!(!sent[0].contains("\"q2\""), "the refused question isn't sent");

        // Every question failed: the step says why and the pill ends
        let (x, _) = ask_ai_run(mixed(questions.clone()), vec![(401, json!({"detail": "Invalid API key"}))], "molecule", "");
        assert_eq!(lines(&x), [("ai".into(), "Jev: Invalid API key".into(), false)]);
        let (x, _) = ask_ai_run(mixed(json!([questions[1]])), vec![(200, json!({"answers": {}}))], "", "");
        assert_eq!(lines(&x), [("ai".into(), "Kind · Jev: no answer to this question".into(), false)]);
        let (x, _) = ask_ai_run(json!([{"type": "ai", "model": "jev", "input": "{s5.picture}", "questions": questions}]), vec![], "", "");
        assert_eq!(lines(&x), [("ai".into(), "Ask AI: its Screenshot didn't run".into(), false)]);
    }

    // One yes/no question: its answer's lane runs, then the pill goes on, unless a Stop in it ends the pill (Sure at a
    // percent; not sure goes the no way)
    #[test]
    fn ask_ai_one_yes_no_has_lanes() {
        let steps = json!([{"type": "ai", "id": "s1", "model": "jev", "input": "", "questions": [{"id": "q1", "kind": "yesno", "text": "Scam?", "name": "Scam"}],
            "sure": 80, "yesSteps": [{"type": "notify", "text": "lane {s1.q1} {s1.q1_confidence}"}], "noSteps": [{"type": "stop"}]}, {"type": "copy", "text": "after"}]);
        let reply = |p: f64| vec![(200, json!({"answers": {"q1": {"type": "noul", "noul": p}}}))];
        let (x, sent) = ask_ai_run(steps.clone(), reply(0.91), "", "Click here to win");
        let texts: Vec<String> = lines(&x).into_iter().map(|(_, t, _)| t).collect();
        assert_eq!(texts, ["Yes, Jev is 91% sure, so the yes actions ran", "Would show: lane Yes 91", "Would copy: after"]);
        assert!(
            sent[0].ends_with(r#"{"model":"jev-latest","state":"Click here to win","questions":{"q1":{"type":"noul","instructions":"Scam?"}}}"#),
            "{}",
            sent[0]
        );
        let (x, _) = ask_ai_run(steps.clone(), reply(0.75), "", "x");
        let stopped = vec![("ai".into(), "Not sure, so the no actions ran".into(), true), ("stop".into(), "Stopped the pill".into(), true)];
        assert_eq!((lines(&x), x.var("s1.q1")), (stopped, "No".into()), "under Sure at");
        let (x, sent) = ask_ai_run(steps.clone(), reply(0.1), "typed", " ");
        assert_eq!(lines(&x)[0].1, "No, Jev is 90% sure, so the no actions ran");
        assert!(sent[0].contains(r#""state":"typed""#), "nothing selected: what was typed");
        let mut on = steps;
        on[0].as_object_mut().unwrap().remove("noSteps");
        let (x, _) = ask_ai_run(on, reply(0.1), "", "x");
        let texts: Vec<String> = lines(&x).into_iter().map(|(_, t, _)| t).collect();
        assert_eq!(texts, ["No, Jev is 90% sure, so the pill went on", "Would copy: after"], "an empty no lane: the pill goes on");
    }

    // Looks at several inputs: texts only, each a field by its datum's name, the empty ones left out; a list of one is that
    // one input
    #[test]
    fn ask_ai_looks_at_fields() {
        let names: Vec<String> =
            ["{prompt}", " {selection} ", "{s2.answer}", "{clipboard}", "Re: {s2.text}", ""].iter().enumerate().map(|(i, t)| input_name(t, i)).collect();
        assert_eq!(names, ["typed_text", "selected_text", "s2_answer", "clipboard", "text_5", "text_6"]);
        let step =
            |input: Value| json!([{"type": "ai", "id": "s3", "model": "jev", "input": input, "questions": [{"id": "q1", "kind": "yesno", "text": "Same?"}]}]);
        let reply = || vec![(200, json!({"answers": {"q1": {"type": "noul", "noul": 0.9}}}))];
        let state = |sent: &[String]| serde_json::from_str::<Value>(sent[0].split_once("\r\n\r\n").unwrap().1).unwrap()["state"].clone();
        let (_, sent) = ask_ai_run(step(json!(["{prompt}", "{selection}", "{prompt}"])), reply(), "typed", "picked");
        assert_eq!(state(&sent), json!({"typed_text": "typed", "selected_text": "picked"}), "each name once");
        let (_, sent) = ask_ai_run(step(json!(["{prompt}", "{selection}"])), reply(), " ", "picked");
        assert_eq!(state(&sent), json!({"selected_text": "picked"}), "an empty one left out");
        let (_, sent) = ask_ai_run(step(json!(["{selection}"])), reply(), "typed", " ");
        assert_eq!(state(&sent), json!("typed"), "a list of one: that input, as it reads alone");
        let (x, sent) = ask_ai_run(step(json!(["{prompt}", "{s1.picture}"])), vec![], "typed", "");
        assert_eq!((lines(&x), sent.len()), (vec![("ai".into(), "Ask AI: a picture is looked at on its own".into(), false)], 0));
        let (x, _) = ask_ai_run(step(json!(["{prompt}", "{selection}"])), vec![], " ", "");
        assert_eq!(lines(&x)[0].1, "Ask AI: no text to look at");
    }

    // A picture goes with the questions only when a wording names it whole: rondel-pic-12 doesn't name rondel-pic-1
    #[test]
    fn ask_ai_names_a_picture_whole() {
        assert!(
            names_pic("Where is rondel-pic-1?", "rondel-pic-1")
                && names_pic("rondel-pic-12 or rondel-pic-1", "rondel-pic-1")
                && names_pic("rondel-pic-1", "rondel-pic-1")
        );
        assert!(!names_pic("Where is rondel-pic-12?", "rondel-pic-1") && !names_pic("Where is it?", "rondel-pic-1"));
    }

    // A question from before Ask AI (id "") gives its step's old keys: a Check's decision and confidence (and the raw
    // {decision} / {confidence}), a Find on screen's spot, its parts, found and the old x, y…, which Click reads
    #[test]
    fn ask_ai_old_questions_keep_their_keys() {
        let check = json!([{"type": "ai", "id": "s3", "model": "jev", "input": "{selection}", "questions": [{"id": "", "kind": "yesno", "text": "Scam?"}], "sure": 80, "yes": "continue", "no": "continue"},
            {"type": "copy", "text": "{s3.decision}|{s3.confidence}|{decision}|{confidence}"}]);
        let (x, sent) = ask_ai_run(check, vec![(200, json!({"answers": {"q": {"type": "noul", "noul": 0.91}}}))], "", "Verify now");
        assert_eq!(lines(&x)[1].1, "Would copy: Yes|91|Yes|91%");
        assert!(sent[0].contains(r#""questions":{"q":"#), "its id in the request");
        let find = json!([{"type": "ai", "id": "s2", "model": "jev", "input": "{s1.picture}", "questions": [{"id": "", "kind": "find", "text": "{prompt}", "name": "Found spot"}]},
            {"type": "click", "where": "{s2.spot}", "part": "centre"}, {"type": "copy", "text": "{s2.x}|{s2.found}|{s2.confidence}|{s2.spot_cx}"}]);
        let found = json!({"answers": {"q-found": {"type": "noul", "noul": 0.93}, "q": {"type": "box", "box": {"top": 0.5, "bottom": 0.6, "left": 0.25, "right": 0.5}, "confidence": 0.9}}});
        let (x, sent) = ask_ai_run(find.clone(), vec![(200, found)], "", "Save");
        let texts: Vec<String> = lines(&x).into_iter().map(|(_, t, _)| t).collect();
        assert_eq!(texts, ["Found · Confidence 90%", "Would left click at 375, 275", "Would copy: 250|Yes|90|375"]);
        assert!(sent[0].contains("Save") && x.var("box").contains("\"top\":0.5"), "nothing typed: the selection; {{box}} as before");
        let gone = json!({"answers": {"q-found": {"type": "noul", "noul": 0.1}}});
        let (x, _) = ask_ai_run(find.clone(), vec![(200, gone.clone())], "Save", "");
        assert_eq!(lines(&x), [("ai".into(), "Not found on screen".into(), false)], "ifNotFound stop, the default");
        let mut goes_on = find;
        goes_on[0]["ifNotFound"] = "continue".into();
        let (x, _) = ask_ai_run(goes_on, vec![(200, gone)], "Save", "");
        assert_eq!(
            (lines(&x)[0].1.as_str(), lines(&x)[0].2, out(&x, 0)),
            ("Not found on screen", true, json!({"found": "No"})),
            "ifNotFound continue: found No, nothing else"
        );
    }

    // A drawn line of text (ocr's picture_of, a 1000 x 400 BMP); None: this PC has no English recognizer
    fn drawn_words() -> Option<Vec<u8>> {
        let path = std::env::temp_dir().join(format!("rondell-engine-words-{}.bmp", std::process::id()));
        files::picture_of("Invoice electrician", &path);
        let bmp = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        (files::picture_words(&bmp, &["en".into()], &CancelToken::new()) != Err(files::PictureError::NoRecognizer)).then_some(bmp)
    }

    // That picture as Screenshot s1's pixels, taken at 100, 50, read in English
    fn put_on_screen(x: &mut Exec, bmp: &[u8]) {
        let mut settings = (*x.ctx.settings).clone();
        settings["languages"] = json!(["en"]);
        x.ctx.settings = Arc::new(settings);
        x.shots.insert("s1".into(), [100, 50, 1100, 450]);
        x.shot_bmps.insert("s1".into(), bmp.to_vec());
    }

    // Find by text: the question's text found on the Screenshot by Windows' OCR on this PC, nothing sent to Jev, giving
    // what Jev's Find gives (its spot on the Screenshot with parts, found, confidence, of; one from before Ask AI the old
    // keys); not found as Jev's (ifNotFound); with other questions Jev gets only those
    #[test]
    fn ask_ai_finds_text_on_this_pc() {
        let Some(bmp) = drawn_words() else {
            println!("ask_ai_finds_text_on_this_pc: no recognizer on this PC, not run");
            return;
        };
        let on_screen = |x: &mut Exec| put_on_screen(x, &bmp);
        let find = |q: &Value| {
            json!([{"type": "ai", "id": "s2", "model": "jev", "input": "{s1.picture}", "questions": [q]},
                   {"type": "click", "where": "{s2.q1}"}, {"type": "copy", "text": "{s2.q1}|{s2.q1_found}|{s2.q1_confidence}|{s2.q1_cx}"}])
        };
        let sign = json!({"id": "q1", "kind": "find", "by": "text", "text": "ELECTRICIAN", "name": "Sign"});
        let (x, sent) = ask_ai_run_with(find(&sign), vec![], "", "", on_screen);
        let l = lines(&x);
        let [sx, sy, sw, sh] = pure::parse_spot(&x.var("s2.q1")).unwrap_or_else(|| panic!("{l:?}"));
        // the word right of "Invoice", drawn at 40, 160 in a 40 px font, on the Screenshot at 100, 50
        assert!((180..400).contains(&sx) && (195..245).contains(&sy) && (80..320).contains(&sw) && (15..50).contains(&sh), "{sx}, {sy}, {sw}, {sh}");
        let (cx, cy) = (sx + sw / 2, sy + sh / 2);
        assert_eq!(
            l.iter().map(|(_, t, _)| t.clone()).collect::<Vec<_>>(),
            ["Found · Confidence 100%".to_string(), format!("Would left click at {cx}, {cy}"), format!("Would copy: {sx}, {sy}, {sw}, {sh}|Yes|100|{cx}")]
        );
        assert_eq!((sent.len(), x.ctx.trace[0].out.as_ref().map(|o| o["of"].clone())), (0, Some(json!("s1"))), "no request; the spot is on Screenshot s1");

        // Not found: the pill ends (ifNotFound stop, the default) or goes on with found No
        let mut gone = sign.clone();
        gone["text"] = "Log out".into();
        let (x, _) = ask_ai_run_with(find(&gone), vec![], "", "", on_screen);
        assert_eq!(lines(&x), [("ai".into(), "Not found on screen".into(), false)]);
        let mut goes_on = find(&gone);
        goes_on[0]["ifNotFound"] = "continue".into();
        let (x, _) = ask_ai_run_with(goes_on, vec![], "", "", on_screen);
        assert_eq!((lines(&x)[0].1.as_str(), lines(&x)[0].2, out(&x, 0)), ("Not found on screen", true, json!({"q1_found": "No"})));

        // One from before Ask AI on the run's Screenshot ({picture}): nothing typed, the selection; the old keys and {box}
        let old = json!([{"type": "ai", "id": "s2", "model": "jev", "input": "{picture}", "questions": [{"id": "", "kind": "find", "by": "text", "text": "{prompt}", "name": "Found spot"}]},
            {"type": "copy", "text": "{s2.spot}|{s2.x}, {s2.y}, {s2.width}, {s2.height}|{s2.found}|{s2.confidence}"}]);
        let (x, _) = ask_ai_run_with(old, vec![], "", "invoice", |x| {
            on_screen(x);
            x.ctx.shot = Some(screen::Shot { jpeg: b"JPG".to_vec(), area: [100, 50, 1100, 450], bmp: Some(bmp.clone()) });
        });
        let spot = x.var("s2.spot");
        let [sx, ..] = pure::parse_spot(&spot).unwrap_or_else(|| panic!("{:?}", lines(&x)));
        assert!((120..200).contains(&sx), "{spot}");
        assert_eq!(lines(&x)[1].1, format!("Would copy: {spot}|{spot}|Yes|100"));
        assert!(x.var("box").contains("\"confidence\":1.0"), "{{box}} as Jev's");

        // A text has no place to find it in
        let (x, _) =
            ask_ai_run_with(json!([{"type": "ai", "model": "jev", "input": "{selection}", "questions": [sign.clone()]}]), vec![], "", "Invoice", on_screen);
        assert_eq!(lines(&x), [("ai".into(), "Ask AI · Sign: Find needs a picture to look at".into(), false)]);

        // With a yes/no question: Jev is asked only that, about the Screenshot's JPEG
        let both = json!([{"type": "ai", "id": "s2", "model": "jev", "input": "{s1.picture}", "questions": [sign, {"id": "q2", "kind": "yesno", "text": "Is it paid?", "name": "Paid"}]}]);
        let (x, sent) = ask_ai_run_with(both, vec![(200, json!({"answers": {"q2": {"type": "noul", "noul": 0.91}}}))], "", "", on_screen);
        let l = lines(&x);
        let said: Vec<&str> = l[0].1.lines().collect();
        assert!(
            l[0].2
                && said.len() == 3
                && said[0] == "Answered 2 questions"
                && said[1].starts_with("Sign · ")
                && said[1].contains(" at ")
                && said[2] == "Paid · Yes 91%",
            "{l:?}"
        );
        let body: Value = serde_json::from_str(sent[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        let asked: Vec<&str> = body["questions"].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!((body["model"].as_str(), asked), (Some("jev-latest"), vec!["q2"]), "no Box question: the usual model");
    }

    // A late run's busy pill is held off the screen from before the status pill hides until the step ends, or its timer or
    // the next tick puts it in the copy (App::late_pill). Cancelled, so the wait ends at once and nothing is copied.
    #[test]
    fn a_screen_copy_holds_the_late_pill() {
        let seen = |step: Value| {
            let mut x = exec(json!({"id": "p", "label": "L", "steps": [step.clone()]}), json!({}), "");
            x.ctx.dry = false;
            x.ctx.cancel.cancel();
            COMMANDS.with(|c| c.take());
            x.screenshot_step(&step);
            let cmds = COMMANDS.with(|c| c.take());
            cmds.iter()
                .filter_map(|c| match c["cmd"].as_str() {
                    Some("late-hold") => Some(if c["on"] == true { "hold" } else { "release" }),
                    Some("hud") if c["text"] == "" => Some("hide"),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(seen(json!({"type": "screenshot", "id": "s1"})), ["hold", "hide", "release"], "the screen under the cursor");
        assert_eq!(
            seen(json!({"type": "screenshot", "id": "s1", "capture": "region"})),
            ["hold", "hold", "hide", "release", "release"],
            "the picker's frozen frame"
        );
        // The app's side, fed those messages: from the hide to the last release the pill may not show, after it it may
        let mut held = 0;
        for said in seen(json!({"type": "screenshot", "id": "s1", "capture": "region"})) {
            match said {
                "hide" => assert!(!crate::app::late_pill_may_show(held, false), "the pill would be in the copy"),
                _ => held = crate::app::late_hold_next(held, said == "hold"),
            }
        }
        assert!(crate::app::late_pill_may_show(held, false), "the pill comes back after the step");
        let mut x = exec(json!({"id": "p", "label": "L", "steps": []}), json!({}), "");
        x.ctx.cancel.cancel();
        COMMANDS.with(|c| c.take());
        assert!(x.pick(crate::picker::Mode::Point).is_none());
        let cmds = COMMANDS.with(|c| c.take());
        assert_eq!((cmds.first().map(|c| c["on"] == true), cmds.last().map(|c| c["on"] == false)), (Some(true), Some(true)), "Pick a color: {cmds:?}");
    }

    // Find by text on the real screen (the one under the cursor, as a Screenshot takes it): a word the OCR read there is
    // found and its spot lies on that screen. Prints only the word count, one short word and its spot:
    //   cargo test find_text_on_screen_for_real -- --ignored --nocapture
    #[test]
    #[ignore]
    fn find_text_on_screen_for_real() {
        let shot = screen::capture(screen::Area::Cursor, true).unwrap();
        let (bmp, area) = (shot.bmp.unwrap(), shot.area);
        let langs = crate::core::route::user_languages(&json!({}));
        let words = files::picture_words(&bmp, &langs, &CancelToken::new()).unwrap();
        let word = words
            .iter()
            .map(|w| w.text.clone())
            .find(|t| (4..=10).contains(&t.chars().count()) && t.chars().all(char::is_alphabetic))
            .expect("no word of 4 to 10 letters");
        let steps = json!([{"type": "ai", "id": "s2", "model": "jev", "input": "{s1.picture}", "questions": [{"id": "q1", "kind": "find", "by": "text", "text": word, "name": "Word"}]}]);
        let (x, sent) = ask_ai_run_with(steps, vec![], "", "", |x| {
            x.shots.insert("s1".into(), area);
            x.shot_bmps.insert("s1".into(), bmp.clone());
        });
        let [sx, sy, sw, sh] = pure::parse_spot(&x.var("s2.q1")).unwrap_or_else(|| panic!("{:?}", lines(&x)));
        println!("{} words; \"{word}\" at {sx}, {sy} ({sw}×{sh}) on the screen {area:?}", words.len());
        let [left, top, right, bottom] = area.map(i64::from);
        assert!(sent.is_empty() && sx >= left && sy >= top && sx + sw <= right && sy + sh <= bottom);
    }

    // Try it's run of Answer it as Ask AI (store::answer_it, s1) before a step that stands for the AI's answer, against a
    // local TypeSafe; `setup` before it runs (a follow-up, the waiting bar). Its lines, and the requests sent.
    fn answer_it_run(replies: Vec<(u16, Value)>, prompt: &str, sample: &str, setup: impl FnOnce(&mut Exec)) -> (Vec<(String, String, bool)>, Vec<String>) {
        let (x, sent) = answer_it_exec(crate::store::answer_it_loaded("s1", json!(90)), replies, prompt, sample, setup);
        (lines(&x), sent)
    }

    // answer_it_run on Answer it's steps as given: the run, and the requests sent
    fn answer_it_exec(mut steps: Vec<Value>, replies: Vec<(u16, Value)>, prompt: &str, sample: &str, setup: impl FnOnce(&mut Exec)) -> (Exec, Vec<String>) {
        steps.push(json!({"type": "notify", "id": "s5", "text": "the AI answers"}));
        let (port, server) = fake_server(replies.into_iter().map(|(status, body)| (status, body.to_string())).collect());
        jev::ASK_URL.with(|u| *u.borrow_mut() = Some(format!("http://127.0.0.1:{port}/")));
        let settings = json!({"providers": {"typesafe": {"keySource": "paste", "key": crate::settings::protect("k").unwrap()}}});
        let pill = json!({"label": "Ask", "input": "prompt", "steps": steps});
        let mut x = exec(pill.clone(), settings, sample);
        x.ctx.vars.insert("prompt".into(), prompt.into());
        setup(&mut x);
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        jev::ASK_URL.with(|u| *u.borrow_mut() = None);
        (x, server.join().unwrap())
    }

    fn jev_says(q1: f64, q2: f64, q3: f64) -> Vec<(u16, Value)> {
        let noul = |p: f64| json!({"type": "noul", "noul": p});
        vec![(200, json!({"answers": {"q1": noul(q1), "q2": noul(q2), "q3": noul(q3)}}))]
    }

    // A migrated Answer it that shows its answer and goes on ("show": no Stop after it) in a prompt bar that waits for Jev:
    // the answer shows as Jev's verdict in the status pill, not in the bar, which waits on for the AI
    #[test]
    fn answer_it_show_leaves_the_bar() {
        let mut steps = crate::store::answer_it_loaded("s1", json!(90));
        steps[1]["yesSteps"].as_array_mut().unwrap().retain(|s| s["type"] != "stop");
        COMMANDS.with(|c| c.take());
        let (x, _) = answer_it_exec(steps, jev_says(0.95, 0.1, 0.97), "Is the sky blue?", "", |x| x.jev_bar = true);
        let texts: Vec<String> = lines(&x).into_iter().map(|e| e.1).collect();
        assert_eq!(texts[2..], ["Would show: Yes 97%", "Would show: the AI answers"]);
        let bar = COMMANDS.with(|c| c.take()).iter().any(|c| c["cmd"] == "jev-bar");
        assert!(x.jev_bar && !x.in_bar && !bar, "the bar still waits for the AI");
    }

    // Answer it on Ask AI does what Answer it did: nothing typed or selected, or a follow-up: on to the AI without asking
    // Jev; a plain yes/no question with no lookup that Jev is sure of: its answer shows (Jev's verdict) and the pill stops;
    // each condition that fails, Jev's error, or a missing answer: on to the AI. What was typed and what was selected go
    // as their fields, the wording names them.
    #[test]
    fn answer_it_on_ask_ai() {
        let texts = |l: &[(String, String, bool)]| l.iter().map(|(_, t, _)| t.clone()).collect::<Vec<_>>();
        let state = |sent: &[String]| serde_json::from_str::<Value>(sent[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        let ai = "Would show: the AI answers".to_string();
        let (l, sent) = answer_it_run(vec![], " ", "", |_| {});
        assert_eq!(
            (l[0].1.as_str(), l.len(), l.last().map(|e| e.1.clone()), sent.len()),
            ("Didn't ask (nothing was typed or selected), so the pill went on", 2, Some(ai.clone()), 0),
            "past its If"
        );
        let (l, sent) = answer_it_run(vec![], "is it poisonous?", "", |x| x.ctx.cont = Some("2025-03-14 101500 Mushroom.html".into()));
        assert_eq!(
            (l[0].1.as_str(), l.last().map(|e| e.1.clone()), sent.len()),
            ("Didn't ask (a follow-up), so the pill went on", Some(ai.clone()), 0),
            "a follow-up: Jev hasn't the conversation"
        );

        let (l, sent) = answer_it_run(jev_says(0.95, 0.1, 0.97), "Is the sky blue?", "", |_| {});
        assert_eq!(l[0], ("ai".into(), "Answered 3 questions\nYes or no question · Yes 95%\nNeeds a lookup · No 90%\nAnswer · Yes 97%".into(), true));
        assert_eq!(texts(&l)[1..], ["Yes, all 3 were true, so the yes actions ran", "Would show: Yes 97%", "Stopped the pill"], "it stops: no AI");
        let body = state(&sent);
        assert_eq!((&body["model"], &body["state"]), (&json!("jev-latest"), &json!({"typed_text": "Is the sky blue?"})), "typed only: its field alone");
        let q1 = body["questions"]["q1"].clone();
        assert_eq!(
            q1,
            json!({"type": "noul", "instructions": "`typed_text` is a question that a plain yes or no answers.",
            "criteria": {"false": "It is not a question, or it asks for an explanation, list, number, name, steps, comparison or opinion."}})
        );
        let (l, sent) = answer_it_run(jev_says(0.95, 0.1, 0.03), "", "Is Paris in Spain?", |_| {});
        assert_eq!(
            (texts(&l)[2].as_str(), &state(&sent)["state"]),
            ("Would show: No 97%", &json!({"typed_text": "Is Paris in Spain?"})),
            "nothing typed: the selection, as what its wording asks about"
        );
        let (_, sent) = answer_it_run(jev_says(0.95, 0.1, 0.03), "Is it phishing?", "Mail text", |_| {});
        assert_eq!(state(&sent)["state"], json!({"typed_text": "Is it phishing?", "selected_text": "Mail text"}), "typed and selected: both");
        for (says, why) in [
            (jev_says(0.3, 0.1, 0.97), "No, Yes or no question wasn't “Yes”"),
            (jev_says(0.95, 0.7, 0.97), "No, Needs a lookup wasn't “No”"),
            (jev_says(0.95, 0.1, 0.85), "No, Answer · Confidence wasn't at least 90%"),
            (jev_says(0.95, 0.1, 0.12), "No, Answer · Confidence wasn't at least 90%"),
        ] {
            let (l, _) = answer_it_run(says, "Is the sky blue?", "", |_| {});
            assert_eq!(
                (texts(&l)[1].clone(), l.last().map(|e| e.1.clone())),
                (format!("{why}, so the pill went on"), Some(ai.clone())),
                "{why}: the AI answers"
            );
        }
        let (l, _) = answer_it_run(vec![(401, json!({"detail": "Invalid API key"}))], "Is the sky blue?", "", |_| {});
        assert_eq!((&l[0], l.last().map(|e| e.1.clone())), (&("ai".into(), "Jev: Invalid API key, so the pill went on".into(), false), Some(ai.clone())));
        let mut partial = jev_says(0.95, 0.1, 0.97);
        partial[0].1["answers"].as_object_mut().unwrap().remove("q3");
        let (l, _) = answer_it_run(partial, "Is the sky blue?", "", |_| {});
        assert_eq!(
            (l[0].1.as_str(), l.last().map(|e| e.1.clone())),
            ("Answer · Jev: no answer to this question, so the pill went on", Some(ai.clone())),
            "one missing: no answer"
        );
    }

    // A saved Answer it whose "not sure" ended the pill, as the load migrates it (store prepare: a Stop in its If's no lane):
    // not sure still stops; a follow-up, nothing typed or Jev's error never asked, so the pill goes on past the If to the AI
    #[test]
    fn answer_it_not_sure_stop() {
        let saved = json!({"rings": [{"id": "r", "pills": [{"id": "p", "label": "Ask", "input": "prompt", "steps": [
            {"type": "jev", "mode": "answer", "id": "s1", "no": "stop"}, {"type": "answer", "id": "s5", "model": "m", "message": "{prompt}"}]}]}]});
        let pill = crate::store::prepare(saved, &json!({}))["rings"][0]["pills"][0].clone();
        assert_eq!((&pill["steps"][1]["type"], &pill["steps"][1]["noSteps"][0]["type"]), (&json!("if"), &json!("stop")));
        let settings = json!({"models": [{"id": "m", "provider": "anthropic", "model": "claude", "name": "Claude"}],
            "providers": {"typesafe": {"keySource": "paste", "key": crate::settings::protect("k").unwrap()}}});
        let run = |replies: Vec<(u16, Value)>, prompt: &str, cont: bool| {
            let (port, server) = fake_server(replies.into_iter().map(|(status, body)| (status, body.to_string())).collect());
            jev::ASK_URL.with(|u| *u.borrow_mut() = Some(format!("http://127.0.0.1:{port}/")));
            let mut x = exec(pill.clone(), settings.clone(), "");
            x.ctx.vars.insert("prompt".into(), prompt.into());
            x.ctx.cont = cont.then(|| "2025-03-14 101500 Mushroom.html".into());
            x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            jev::ASK_URL.with(|u| *u.borrow_mut() = None);
            server.join().unwrap();
            lines(&x).into_iter().map(|(s, _, _)| s).collect::<Vec<_>>()
        };
        assert!(shows_answer(&pill["steps"][2]), "the answer step is a chat panel Ask AI");
        assert_eq!(run(vec![], "is it poisonous?", true), ["ai", "ai"], "a follow-up: the chat panel Ask AI");
        assert_eq!(run(jev_says(0.95, 0.7, 0.97), "Is the sky blue?", false), ["ai", "if", "stop"], "not sure: it stops");
        assert_eq!(run(vec![], " ", false), ["ai", "ai"], "nothing typed: the chat panel Ask AI");
        assert_eq!(run(vec![(401, json!({"detail": "Invalid API key"}))], "Is the sky blue?", false), ["ai", "ai"], "Jev's error: the chat panel Ask AI");
        // an If that reads anything else runs as any If does
        let mut other = pill.clone();
        other["steps"][1]["conds"][0]["source"] = "selection".into();
        assert!(!reads_only(&other["steps"][1], "s1") && reads_only(&pill["steps"][1], "s1"));
    }

    // Only Jev answers questions: a deciding step on any other model (one on this PC that once checked yes/no) says so and
    // the pill ends, nothing sent
    #[test]
    fn ask_ai_only_jev_answers() {
        let settings = json!({"models": [{"id": "q", "provider": "local", "model": "m", "name": "Qwen"}]});
        let pill = json!({"steps": [{"type": "ai", "id": "s1", "model": "q", "questions": [{"id": "q1", "kind": "yesno", "text": "Scam?", "name": "Scam"}],
            "yesSteps": [{"type": "copy"}]}, {"type": "copy", "text": "after"}]});
        let mut x = exec(pill.clone(), settings, "Claim your prize");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("ai".into(), "Ask AI: only Jev answers questions; pick Jev as the Model".into(), false)]);
    }

    // Render element: X, Y, Width, Height (typed or a step's fields) in screen px, or fractions of a Screenshot; the value
    // of a step from before them as it was read
    #[test]
    fn where_render_element_draws() {
        let mut x = exec(json!({}), json!({}), "");
        let at = |x: &Exec, step: Value| x.box_target(&step);
        let refs = json!({"type": "box", "x": "{s2.x}", "y": "{s2.y}", "width": "{s2.width}", "height": "{s2.height}"});
        assert_eq!(at(&x, refs.clone()), Err("Render element: not a box"), "Find on screen didn't run");
        for (k, v) in [("x", "812"), ("y", "340"), ("width", "96"), ("height", "54")] {
            x.ctx.vars.insert(format!("s2.{k}"), v.into());
        }
        assert_eq!(at(&x, refs.clone()), Ok(([812.0, 340.0, 908.0, 394.0], None)), "px without units");
        assert_eq!(at(&x, json!({"x": "10", "y": " 20", "width": "30", "height": "40", "units": "px"})), Ok(([10.0, 20.0, 40.0, 60.0], None)));
        let shot = json!({"x": "0.25", "y": "0.5", "width": "0.5", "height": "0.25", "units": "shot"});
        assert_eq!(at(&x, shot.clone()), Err("Render element: add a Screenshot action first"));
        x.ctx.shot = Some(screen::Shot { jpeg: Vec::new(), area: [0, 0, 1920, 1080], bmp: None });
        x.shots.insert("s1".into(), [1920, 0, 4480, 1440]);
        assert_eq!(at(&x, shot.clone()), Ok(([0.25, 0.5, 0.75, 0.75], Some([0, 0, 1920, 1080]))), "the latest Screenshot");
        let mut of = shot.clone();
        of["of"] = json!("s1");
        assert_eq!(at(&x, of.clone()), Ok(([0.25, 0.5, 0.75, 0.75], Some([1920, 0, 4480, 1440]))), "the one it names");
        of["of"] = json!("s5");
        assert_eq!(at(&x, of), Err("Render element: its Screenshot didn't run"));
        // From before the fields: the value, default {box}, in fractions unless units is "px"
        x.ctx.vars.insert("box".into(), r#"{"top": 0.5, "bottom": 0.75, "left": 0.25, "right": 0.75, "confidence": 0.9}"#.into());
        assert_eq!(at(&x, json!({"type": "box"})), Ok(([0.25, 0.5, 0.75, 0.75], Some([0, 0, 1920, 1080]))));
        assert_eq!(at(&x, json!({"value": "100, 200, 300, 400", "units": "px", "of": "s1"})), Ok(([100.0, 200.0, 300.0, 400.0], None)));
        assert_eq!(at(&x, json!({"value": "{box}", "of": "s1"})), Ok(([0.25, 0.5, 0.75, 0.75], Some([0, 0, 1920, 1080]))), "of is the fields' only");
        assert_eq!(at(&x, json!({"value": "here", "units": "px"})), Err("Render element: not a box"));
        assert_eq!(at(&x, json!({"x": null, "value": "1 2 3 4", "units": "px"})), Ok(([1.0, 2.0, 3.0, 4.0], None)), "x null: as before");
        // Its where: a spot, a Find on screen's or a fixed one, in screen px; it wins over the old fields
        x.ctx.vars.insert("s2.spot".into(), "812, 340, 160, 48".into());
        assert_eq!(at(&x, json!({"where": "{s2.spot}"})), Ok(([812.0, 340.0, 972.0, 388.0], None)));
        assert_eq!(at(&x, json!({"where": "-1280, -40, 10, 10", "x": "{s2.x}", "units": "shot", "of": "s1"})), Ok(([-1280.0, -40.0, -1270.0, -30.0], None)));
        for bad in ["", "{s9.spot}", "here", "1, 2, 3"] {
            assert_eq!(at(&x, json!({"where": bad, "value": "1 2 3 4", "units": "px"})), Err("Render element: no place to draw"), "{bad}");
        }
        assert_eq!(at(&x, json!({"where": null, "value": "1 2 3 4", "units": "px"})), Ok(([1.0, 2.0, 3.0, 4.0], None)), "where null: as before");
    }

    // Click: Try it says where it would click (a spot's part, moved) and with which button; no spot stops the pill
    #[test]
    fn click_says_where() {
        let pill = json!({"label": "P", "steps": [
            {"type": "click", "id": "s3", "where": "{s2.spot}", "part": "centre", "button": "left", "dx": "0", "dy": "0"},
            {"type": "click", "where": "{s2.spot}", "part": "bottomright", "button": "right", "dx": "-2", "dy": 5},
            {"type": "click", "where": "-1280, -40, 10, 10", "part": "left", "button": "double", "dx": " ", "dy": "x"},
            {"type": "click", "where": "{s9.spot}"},
            {"type": "copy", "text": "after"},
        ]});
        let mut x = exec(pill.clone(), json!({}), "");
        x.ctx.vars.insert("s2.spot".into(), "812, 340, 160, 48".into());
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let l = lines(&x);
        assert_eq!(l[0], ("click".into(), "Would left click at 892, 364".into(), true));
        assert_eq!(l[1].1, "Would right click at 969, 392");
        assert_eq!(l[2].1, "Would double click at -1280, -35", "a left monitor; a move that isn't a number is none");
        assert_eq!(l[3], ("click".into(), "Click: no place to click".into(), false));
        assert_eq!(l.len(), 4, "no spot ends the pill");
        assert!(x.ctx.trace.iter().all(|e| e.out.is_none()) && !x.ctx.vars.keys().any(|k| k.starts_with("s3.")), "it gives nothing");
    }

    // {date}, {time}, {uuid}, {files}, {app}: set for every run
    #[test]
    fn built_ins() {
        let mut x = exec(json!({}), json!({}), "");
        x.ctx.press.files = vec!["C:\\a.txt".into(), "D:\\b c.pdf".into()];
        x.ctx.press.app = "spotify.exe".into();
        builtins(&mut x.ctx);
        let first = x.var("uuid");
        builtins(&mut x.ctx);
        let (time, uuid) = (x.var("time"), x.var("uuid"));
        assert!(time.len() == 5 && time.as_bytes()[2] == b':' && time.bytes().filter(u8::is_ascii_digit).count() == 4, "{time}");
        assert!(uuid.len() == 36 && uuid.as_bytes()[14] == b'4' && "89ab".contains(uuid.as_bytes()[19] as char) && uuid != first, "{uuid}");
        assert_eq!((x.var("files"), x.var("app")), ("C:\\a.txt\nD:\\b c.pdf".into(), "spotify".into()), "no window: the exe's name");
        assert_eq!(x.var("date").len(), 10);
        // From a prompt bar: its files
        x.ctx.bar = Some(1);
        x.ctx.files = vec!["E:\\pic.png".into()];
        builtins(&mut x.ctx);
        assert_eq!(x.var("files"), "E:\\pic.png");
    }

    fn run(steps: Value, sample: &str) -> Exec {
        let pill = json!({"label": "P", "steps": steps});
        let mut x = exec(pill.clone(), json!({}), sample);
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        x
    }

    fn out(x: &Exec, i: usize) -> Value {
        x.ctx.trace[i].out.as_ref().map_or(Value::Null, |o| o["fields"].clone())
    }

    // The Ready-made Clean up pasted text and Clean a list (steps.js clean_text, clean_list): their patterns, copied
    #[test]
    fn clean_up_recipes() {
        const ENDS: &str = "m)^[ \\t]+|[ \\t]+$";
        let last = |steps: Value, sample: &str| {
            let x = run(steps, sample);
            out(&x, x.ctx.trace.len() - 1)["text"].as_str().unwrap_or("").to_string()
        };
        let clean = |s: &str| {
            last(
                json!([
            {"type": "transform", "id": "s1", "op": "replace", "regex": true, "find": ENDS, "with": "", "text": "{selection}"},
            {"type": "transform", "id": "s2", "op": "replace", "regex": true, "find": "(?<![\\r\\n])\\r?\\n(?![\\r\\n]|\\z|(?:[-*•]|\\d+[.)])[ \\t])", "with": " ", "text": "{s1.text}"},
            {"type": "transform", "id": "s3", "op": "replace", "regex": true, "find": "[ \\t]+", "with": " ", "text": "{s2.text}"}]),
                s,
            )
        };
        assert_eq!(clean("A line  that\nwraps here.  \n\nNext\tpara\r\ngoes on.\n"), "A line that wraps here.\n\nNext para goes on.\n");
        assert_eq!(clean("Items:\n- one\n• two\n1. three\n2) four"), "Items:\n- one\n• two\n1. three\n2) four");
        assert_eq!(clean("a\r\n\r\nb"), "a\r\n\r\nb");
        let list = |s: &str| {
            last(
                json!([
            {"type": "transform", "id": "s1", "op": "replace", "regex": true, "find": ENDS, "with": "", "text": "{selection}"},
            {"type": "transform", "id": "s2", "op": "replace", "regex": true, "find": "(\\r?\\n)(?:\\r?\\n)+", "with": "$1", "text": "{s1.text}"},
            {"type": "transform", "id": "s3", "op": "trim", "text": "{s2.text}"}, {"type": "transform", "id": "s4", "op": "dedupe", "text": "{s3.text}"},
            {"type": "transform", "id": "s5", "op": "sort", "text": "{s4.text}"}]),
                s,
            )
        };
        assert_eq!(list("\n  pear \n\nApple\n pear\n\n\nfig"), "Apple\nfig\npear");
        assert_eq!(list("b\r\n\r\na \r\n"), "a\r\nb");
        // Suggest better filenames (ai_rename): only the names go to the AI; its names show as a list
        let one = |find: &str, with: &str, s: &str| {
            last(json!([{"type": "transform", "op": "replace", "regex": true, "find": find, "with": with, "text": "{selection}"}]), s)
        };
        assert_eq!(one("m)^.*[\\\\/]", "", "C:\\Users\\me\\IMG 01.jpg\nD:/x/y/notes.txt"), "IMG 01.jpg\nnotes.txt");
        assert_eq!(one("m)^(?=.)", "- ", "Beach day\n\nNotes"), "- Beach day\n\n- Notes");
        // a dot would read as the extension and drop the file's own (rename's ext_of)
        assert_eq!(one("[ \\t]*\\.+[ \\t]*", " ", "Dr. Smith letter\nInvoice 2024.03"), "Dr Smith letter\nInvoice 2024 03");
    }

    // Text: Try it runs it and its line says what came out; it gives `text`
    #[test]
    fn text_step() {
        let t = |step: Value, sample: &str| {
            let x = run(json!([step]), sample);
            (x.ctx.trace[0].text.clone(), x.ctx.trace[0].ok, out(&x, 0)["text"].as_str().unwrap_or("").to_string())
        };
        assert_eq!(t(json!({"type": "transform", "id": "s1", "op": "upper"}), "straße"), ("Changed to: STRASSE".into(), true, "STRASSE".into()));
        assert_eq!(t(json!({"type": "transform", "op": "title", "text": "{prompt}x {selection}"}), "hello WORLD").2, "X Hello World");
        assert_eq!(t(json!({"type": "transform", "op": "sha256", "text": "abc"}), "").2, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(t(json!({"type": "transform", "op": "base64"}), "hé").2, "aMOp");
        assert_eq!(t(json!({"type": "transform", "op": "unbase64"}), "aMOp").2, "hé");
        assert_eq!(t(json!({"type": "transform", "op": "unbase64"}), "a*b"), ("Text: not base64".into(), false, "".into()));
        assert_eq!(t(json!({"type": "transform", "op": "unbase64"}), "/w=="), ("Text: that base64 isn't text".into(), false, "".into()));
        assert_eq!(t(json!({"type": "transform", "op": "urlencode"}), "a b&c").2, "a%20b%26c");
        assert_eq!(t(json!({"type": "transform", "op": "calc"}), "(2 + 3) * 4 =").2, "20");
        assert_eq!(t(json!({"type": "transform", "op": "calc"}), "2 +").0, "Text: not a calculation");
        assert_eq!(t(json!({"type": "transform", "op": "calc"}), "(-8) ^ 0.5").0, "Text: not a real number");
        assert_eq!(t(json!({"type": "transform", "op": "json-minify"}), "{ \"b\": 1, \"a\": [ ] }").2, "{\"b\":1,\"a\":[]}");
        assert_eq!(t(json!({"type": "transform", "op": "json-format"}), "{x"), ("Text: not JSON".into(), false, "".into()));
        assert_eq!(t(json!({"type": "transform", "op": "random"}), "only\n\n").2, "only");
        assert_eq!(t(json!({"type": "transform", "op": "random"}), " \n").0, "Text: no lines to pick from");
        assert_eq!(t(json!({"type": "transform"}), "x").0, "Text: choose what to do");
        assert_eq!(t(json!({"type": "transform", "op": "spin"}), "x").0, "Text: unknown change spin");
        // Find and replace: plain (a template, any number of times) or a pattern ($1; a filled-in $ is a dollar)
        let link = "see https://x.test/a?utm_source=x&id=7&utm_medium=y.";
        assert_eq!(t(json!({"type": "transform", "op": "replace", "find": "x", "with": "[{prompt}]"}), "x-x").2, "[]-[]");
        assert_eq!(t(json!({"type": "transform", "op": "replace", "regex": true, "find": "[?&]utm_[^&.]*", "with": ""}), link).2, "see https://x.test/a&id=7.");
        assert_eq!(
            t(json!({"type": "transform", "op": "replace", "regex": true, "find": "(\\w+)@", "with": "$1 at {selection} $$"}), "a$1@").2,
            "a$1 at a$1@ $"
        );
        assert_eq!(t(json!({"type": "transform", "op": "replace", "regex": true, "find": "(["}), "x").0, "Text: the pattern doesn't work");
        let slow = format!("{}b", "a".repeat(40));
        assert_eq!(
            t(json!({"type": "transform", "op": "replace", "regex": true, "find": "(a+)+$"}), &slow),
            ("Text: the pattern took too long".into(), false, "".into())
        );
        assert_eq!(t(json!({"type": "transform", "op": "extract", "what": "pattern", "pattern": "(a+)+$"}), &slow).0, "Text: the pattern took too long");
        assert_eq!(t(json!({"type": "transform", "op": "replace", "find": ""}), "x").0, "Text: nothing to find");
        // Pull out: every match, one per line
        assert_eq!(t(json!({"type": "transform", "op": "extract"}), "a https://a.test/x. and http://b.test, ok").2, "https://a.test/x\nhttp://b.test");
        assert_eq!(
            t(json!({"type": "transform", "op": "extract", "what": "email"}), "Lisa <lisa@example.com>, jörg@exämple.org").2,
            "lisa@example.com\njörg@exämple.org"
        );
        assert_eq!(t(json!({"type": "transform", "op": "extract", "what": "number"}), "Total 1,234.50 on 2026-10-20, -3 left").2, "1,234.50\n2026\n10\n20\n-3");
        assert_eq!(t(json!({"type": "transform", "op": "extract", "what": "pattern", "pattern": "#(\\d+)"}), "fix #12, #7").2, "12\n7");
        assert_eq!(t(json!({"type": "transform", "op": "extract", "what": "pattern"}), "x").0, "Text: no pattern");
        assert_eq!(t(json!({"type": "transform", "op": "extract"}), "no links").0, "Found nothing");
        // What it gives is {s1.text} for the steps after it, and {result}
        let x = run(json!([{"type": "transform", "id": "s1", "op": "lower"}, {"type": "copy", "text": "{s1.text}|{result}"}]), "ABC");
        assert_eq!(x.ctx.trace[1].text, "Would copy: abc|abc");
    }

    // {result} is the newest text an earlier step gave (RESULT_FIELD), with or without an id; other steps leave it be
    #[test]
    fn result_is_the_newest_text() {
        // An AI's answer, then a Text step without an id: the changed text
        let pill = json!({"steps": [{"type": "transform", "op": "upper", "text": "{result}"}, {"type": "copy"}]});
        let mut x = exec(pill.clone(), json!({}), "");
        x.give(&json!({"type": "ai", "id": "s1"}), json!({"answer": "the answer"}), None);
        assert_eq!(x.var("result"), "the answer");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(x.ctx.trace[1].text, "Would copy: THE ANSWER");
        // Read a file (readfile_step gives its text so; reading needs a file in Documents)
        let mut x = exec(pill.clone(), json!({}), "");
        x.give(&json!({"type": "readfile"}), json!({"text": "file text"}), None);
        x.run_steps(&[json!({"type": "copy", "text": "{result}"})], 1).unwrap();
        assert_eq!(x.ctx.trace[0].text, "Would copy: file text");
        // Ask me's choice; not a yes/no (a branch) nor a Set a value (its value is {name})
        let x = run(json!([{"type": "ask", "options": ["English"]}, {"type": "copy"}]), "");
        assert_eq!(x.ctx.trace[1].text, "Would copy: English");
        let x = run(json!([{"type": "set", "name": "mode", "value": "v"}, {"type": "copy", "text": "<{result}>"}]), "");
        assert_eq!(x.ctx.trace[1].text, "Would copy: <>");
        let mut x = exec(pill.clone(), json!({}), "");
        x.give(&json!({"type": "ask", "mode": "yesno"}), json!({"choice": "Yes"}), None);
        assert_eq!(x.var("result"), "");
        // Window gives fields but no result; Find files gives nothing
        let dir = std::env::temp_dir().join(format!("rondell-window-result-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("no-such-app-xyz.exe");
        std::fs::write(&exe, "").unwrap();
        let x = run(json!([{"type": "window", "id": "s1", "app": exe.display().to_string()}, {"type": "copy", "text": "<{result}>"}]), "");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(x.ctx.trace[1].text, "Would copy: <>");
        let pill = json!({"steps": [{"type": "files", "query": "x"}, {"type": "copy"}]});
        let mut x = exec(pill.clone(), json!({"files": {"on": false}}), "");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(x.var("result"), "");
    }

    // Set a value: {name} for the steps after it; Try it never keeps it; a run keeps it in kept.json, and the next run
    // starts with it
    #[test]
    fn set_a_value() {
        let x = run(json!([{"type": "set", "id": "s1", "name": "mode", "value": "<{selection}>", "keep": true}, {"type": "copy", "text": "{mode}"}]), "a");
        assert_eq!(lines(&x)[0], ("set".into(), "Set mode to: <a> (Try it doesn't keep it)".into(), true));
        assert_eq!((x.ctx.trace[1].text.as_str(), out(&x, 0)), ("Would copy: <a>", json!({"value": "<a>"})));
        // A name in plain words: its id in templates and an If's source, its name in Try it's lines
        let x = run(
            json!([{"type": "set", "id": "s1", "name": "Email subject", "value": "Hi"}, {"type": "copy", "text": "{email_subject}"},
                           {"type": "if", "source": "email_subject", "test": "empty", "no": "continue"}, {"type": "set", "name": "Result", "value": "r"}, {"type": "copy", "text": "{result_}"}]),
            "",
        );
        assert_eq!(
            x.ctx.trace.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
            ["Set Email subject to: Hi", "Would copy: Hi", "No, Email subject wasn't empty, so the pill went on", "Set Result to: r", "Would copy: r"]
        );
        for (name, error) in [("", "Set a value: no name"), ("???", "Set a value: not a name")] {
            let x = run(json!([{"type": "set", "name": name, "value": "v"}, {"type": "copy"}]), "");
            assert_eq!(lines(&x), [("set".into(), error.into(), false)], "{name}");
        }
        let dir = std::env::temp_dir().join(format!("rondell-set-test-{}", std::process::id()));
        let file = dir.join("kept.json");
        let pill = json!({"steps": [{"type": "if", "source": "mode", "test": "empty", "yesSteps": [{"type": "set", "name": "mode", "value": "b", "keep": true}]},
                                    {"type": "set", "name": "other", "value": "1"}]});
        // A real run: every name a set step uses starts empty, and keep writes the file
        let mut x = exec(pill.clone(), json!({}), "");
        x.ctx.dry = false;
        x.start_values(Some(file.clone()));
        assert_eq!((x.var("mode"), x.ctx.vars.contains_key("other")), ("".into(), true));
        assert!(x.set_step(&json!({"type": "set", "name": "mode", "value": "b", "keep": true})));
        assert!(x.set_step(&json!({"type": "set", "name": "other", "value": "2"})));
        assert!(x.set_step(&json!({"type": "set", "name": "Last größe", "value": "de", "keep": true})));
        assert_eq!(
            kept::load(&file).into_iter().collect::<Vec<_>>(),
            [("last_größe".to_string(), "de".to_string()), ("mode".to_string(), "b".to_string())],
            "only what's kept, by id"
        );
        // The next run starts with it, Try it too (it only reads); a built-in or a key that's no id in the file is never taken
        kept::save(&file, "selection", "no").unwrap();
        kept::save(&file, "Last größe", "no").unwrap();
        let mut x = exec(pill.clone(), json!({}), "sel");
        x.start_values(Some(file.clone()));
        assert_eq!((x.var("mode"), x.var("selection"), x.var("last_größe")), ("b".into(), "sel".into(), "de".into()));
        assert!(!x.ctx.vars.contains_key("Last größe"));
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x)[0].1, "No, mode wasn't empty, so the pill went on", "kept: not empty");
        let before = std::fs::read(&file).unwrap();
        let mut x = exec(json!({}), json!({}), "");
        x.start_values(Some(file.clone()));
        x.set_step(&json!({"type": "set", "name": "mode", "value": "c", "keep": true}));
        assert_eq!(std::fs::read(&file).unwrap(), before, "Try it never writes it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Window gives the window as one text and its parts, app and title; a saved {s1.app} / {s1.title} reads a part, and an
    // If tests the title as text
    #[test]
    fn window_gives_the_window() {
        assert_eq!(window_fields("Outlook", "Inbox - Outlook"), json!({"window": "Outlook · Inbox - Outlook", "app": "Outlook", "title": "Inbox - Outlook"}));
        assert_eq!(window_fields("Spotify", "Spotify")["window"], "Spotify", "a title that is the app's name: once");
        assert_eq!(window_fields("", "Inbox")["window"], "Inbox");
        let pill = json!({"steps": [{"type": "if", "id": "s2", "source": "s1.title", "test": "contains", "values": ["inbox"], "yes": "continue", "no": "stop"},
            {"type": "copy", "text": "{s1.window}|{s1.app}|{s1.title}"}]});
        let mut x = exec(pill.clone(), json!({}), "");
        x.give(&json!({"type": "window", "id": "s1"}), window_fields("Outlook", "Inbox - Outlook"), None);
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let l = lines(&x);
        assert!(l[0].1.starts_with("Yes, ") && l[0].2, "{}", l[0].1);
        assert_eq!(l[1].1, "Would copy: Outlook · Inbox - Outlook|Outlook|Inbox - Outlook");
    }

    // The If step's new tests on a run: a step's field as a number, the panel (closed in a test), a file
    #[test]
    fn if_tests() {
        let file = std::env::temp_dir().join(format!("rondell-if-test-{}.txt", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        let steps = json!([
            {"type": "if", "source": "s2.confidence", "test": "above", "n": 80, "yes": "continue"},
            {"type": "if", "source": "panel", "test": "closed", "yes": "continue"},
            {"type": "if", "source": "file", "test": "exists", "path": file.display().to_string(), "yes": "continue"},
            {"type": "if", "source": "file", "test": "exists", "path": format!("{}.gone", file.display()), "noSteps": [{"type": "notify", "text": "gone"}]},
            {"type": "if", "source": "time", "test": "between", "from": "25:00", "to": "01:00"},
        ]);
        let pill = json!({"steps": steps});
        let mut x = exec(pill.clone(), json!({}), "");
        x.ctx.vars.insert("s2.confidence".into(), "91".into());
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let l = lines(&x);
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let (there, gone) = (format!("Yes, {name} was there, so the pill went on"), format!("No, {name}.gone wasn't there, so the no actions ran"));
        assert_eq!(
            l.iter().map(|(_, t, _)| t.as_str()).collect::<Vec<_>>(),
            [
                "Yes, the confidence was above 80%, so the pill went on",
                "Yes, the chat panel was closed, so the pill went on",
                there.as_str(),
                gone.as_str(),
                "Would show: gone",
                "If: not a time (HH:MM)",
            ]
        );
        assert!(!l[5].2, "a test that can't run fails");
        let _ = std::fs::remove_file(&file);
    }

    // An If with several conditions: all (stops at the first that fails, named) or any (at the first that holds); one that
    // can't run fails the step; a question's answer is named as the question is
    #[test]
    fn if_conditions() {
        let ask = json!({"type": "ai", "id": "s1", "model": "jev", "questions": [{"id": "q1", "kind": "yesno", "name": "Drinkable"}, {"id": "q2", "kind": "yesno", "name": ""}]});
        let conds = json!([{"source": "s1.q1", "test": "is", "values": ["Yes"]}, {"source": "s1.q2", "test": "is", "values": ["No"]}, {"source": "s1.q2_confidence", "test": "above", "n": 89}]);
        let line = |m: &str, conds: Value, q2: &str| {
            let step = json!({"type": "if", "id": "s2", "match": m, "conds": conds, "noSteps": [{"type": "stop"}]});
            let pill = json!({"steps": [ask.clone(), step]});
            let mut x = exec(pill.clone(), json!({}), "");
            for (k, v) in [("s1.q1", "Yes"), ("s1.q2", q2), ("s1.q2_confidence", "93")] {
                x.ctx.vars.insert(k.into(), v.into());
            }
            x.run_steps(&pill["steps"].as_array().unwrap()[1..], 1).unwrap();
            lines(&x).remove(0)
        };
        assert_eq!(line("all", conds.clone(), "No"), ("if".into(), "Yes, all 3 were true, so the pill went on".into(), true));
        assert_eq!(line("", conds.clone(), "Yes").1, "No, Question 2 wasn't “No”, so the no actions ran", "all, the default: the first that failed");
        assert_eq!(line("any", conds.clone(), "Yes").1, "Yes, Drinkable was “Yes”, so the pill went on", "any: the first that held");
        let none = json!([{"source": "s1.q1", "test": "is", "values": ["No"]}, {"source": "s1.q2_confidence", "test": "below", "n": 50}]);
        assert_eq!(line("any", none.clone(), "Yes").1, "No, none of the 2 were true, so the no actions ran");
        let mut bad = none;
        bad[1] = json!({"source": "s1.q2", "test": "regex", "pattern": "(["});
        assert_eq!(line("any", bad, "Yes"), ("if".into(), "If text: the pattern doesn't work".into(), false), "one that can't run fails");
        assert_eq!(
            line("all", json!([{"source": "s1.q2_confidence", "test": "above", "n": 95}]), "No").1,
            "No, Question 2 · Confidence wasn't above 95%, so the no actions ran",
            "one in conds: as a plain If"
        );
        assert_eq!(line("all", json!([]), "No").1, "No, the selected text had no words to look for, so the no actions ran", "none: the If itself");
    }

    // Stop ends the pill, at the top or from a lane's lane (each lane hands it up); Try it says so, and no line failed
    #[test]
    fn stop_ends_the_pill() {
        let run = |steps: Value| {
            let pill = json!({"steps": steps});
            let mut x = exec(pill.clone(), json!({}), "s");
            x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            lines(&x)
        };
        let stop = ("stop".to_string(), "Stopped the pill".to_string(), true);
        assert_eq!(
            run(json!([{"type": "copy", "text": "a"}, {"type": "stop"}, {"type": "copy", "text": "b"}])),
            [("copy".into(), "Would copy: a".into(), true), stop.clone()]
        );
        let nested = json!([{"type": "if", "test": "contains", "values": ["s"], "yesSteps": [{"type": "if", "test": "contains", "values": ["x"], "noSteps": [{"type": "stop"}]},
            {"type": "copy", "text": "lane"}]}, {"type": "copy", "text": "after"}]);
        let l = run(nested);
        assert_eq!(l.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["if", "if", "stop"], "neither the rest of the lane nor the pill");
        assert_eq!((&l[2], l.iter().all(|e| e.2)), (&stop, true));
    }

    // Chat panel, Window and Ask me only say what they'd do in Try it
    #[test]
    fn panel_window_and_ask_dry() {
        let texts = |x: &Exec| lines(x).into_iter().map(|(_, t, ok)| (t, ok)).collect::<Vec<_>>();
        let x = run(
            json!([{"type": "panel"}, {"type": "panel", "what": "history"}, {"type": "panel", "action": "close"}, {"type": "panel", "action": "toggle"},
                   {"type": "panel", "action": "show", "text": "**{selection}**"}, {"type": "panel", "action": "show", "text": "{result}"}]),
            "Hi",
        );
        assert_eq!(
            texts(&x),
            [
                ("Would show the last answer".into(), true),
                ("Would show the answer history".into(), true),
                ("Would close the chat panel".into(), true),
                ("Would show the last answer (the panel is closed)".into(), true),
                ("Would show in the panel: **Hi**".into(), true),
                ("Chat panel: nothing to show".into(), false),
            ]
        );
        assert_eq!(texts(&run(json!([{"type": "panel", "what": "words", "words": "{prompt}"}]), "")), [("Chat panel: no words to look for".into(), false)]);
        // Window: an app that isn't running is started by focus, and isn't open for the rest
        let dir = std::env::temp_dir().join(format!("rondell-window-dry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("no-such-app-xyz.exe");
        std::fs::write(&exe, "").unwrap();
        let x = run(
            json!([{"type": "window", "id": "s1", "app": exe.display().to_string()}, {"type": "window", "action": "minimize", "app": "no-such-app-xyz"}]),
            "",
        );
        assert_eq!(texts(&x), [(format!("Would start {}", exe.display()), true), ("Window: no-such-app-xyz isn't open".into(), false)]);
        assert_eq!(out(&x, 0), json!({"window": "no-such-app-xyz", "app": "no-such-app-xyz", "title": ""}));
        let _ = std::fs::remove_dir_all(&dir);
        // Only a program file alone is started, never a command line or a share's file, in Try it too
        for (app, error) in [
            ("\"cmd.exe\" /c echo", "Window: \"cmd.exe\" /c echo isn't a program"),
            (r"\\rondell-no-such-host\share\x.exe", r"Window: \\rondell-no-such-host\share\x.exe isn't a program"),
            ("no-such-app-xyz.exe", "Window: no-such-app-xyz.exe wasn't found"),
        ] {
            assert_eq!(texts(&run(json!([{"type": "window", "app": app}]), "")), [(error.into(), false)], "{app}");
        }
        for (step, error) in [
            (json!({"type": "window", "action": "close"}), "Window: no window in front"),
            (json!({"type": "window", "target": "app"}), "Window: no app chosen"),
            (json!({"type": "window", "action": "spin"}), "Window: unknown command"),
            (json!({"type": "window", "action": "top", "target": "front"}), "Window: no window in front"),
            (json!({"type": "window", "action": "move", "app": "no-such-app-xyz"}), "Window: no-such-app-xyz isn't open"),
            (json!({"type": "window", "action": "next", "app": "no-such-app-xyz.exe"}), "Window: no-such-app-xyz isn't open"),
        ] {
            assert_eq!(texts(&run(json!([step]), "")), [(error.into(), false)]);
        }
        // System: Try it only says what it would keep or switch; it gives awake (Yes / No) or theme
        let x = run(
            json!([{"type": "system", "id": "s1"}, {"type": "system", "awake": "for", "minutes": "90", "display": true}, {"type": "system", "awake": "for", "minutes": 0},
                   {"type": "system", "id": "s2", "awake": "off"}, {"type": "system", "id": "s3", "action": "theme", "theme": "dark", "appsOnly": true},
                   {"type": "system", "action": "theme", "theme": "light"}]),
            "",
        );
        assert_eq!(
            texts(&x),
            [
                ("Would keep the PC awake until you turn it off".into(), true),
                ("Would keep the PC and screen awake for 90 minutes".into(), true),
                ("Would keep the PC awake for 1 minute".into(), true),
                ("Would stop keeping the PC awake".into(), true),
                ("Would switch apps to dark mode".into(), true),
                ("Would switch apps and Windows to light mode".into(), true),
            ]
        );
        assert_eq!((out(&x, 0), out(&x, 3), out(&x, 4)), (json!({"awake": "Yes"}), json!({"awake": "No"}), json!({"theme": "Dark"})));
        assert!(system::awake().is_none(), "Try it never keeps the PC awake");
        // Brightness: Try it never touches a screen; a set level is given, a change by points isn't known
        let x = run(
            json!([{"type": "system", "id": "s1", "action": "brightness"}, {"type": "system", "id": "s2", "action": "brightness", "change": "up", "screen": "mouse"},
                   {"type": "system", "action": "brightness", "change": "down", "amount": "25", "screen": "main"},
                   {"type": "system", "action": "brightness", "amount": 140, "screen": "2"}]),
            "",
        );
        assert_eq!(
            texts(&x),
            [
                ("Would set the brightness of all screens to 70%".into(), true),
                ("Would raise the brightness of the screen under the mouse by 10".into(), true),
                ("Would lower the brightness of the main screen by 25".into(), true),
                ("Would set the brightness of the 2nd screen to 100%".into(), true),
            ]
        );
        assert_eq!((out(&x, 0), out(&x, 1)), (json!({"brightness": 70}), Value::Null));
        for (step, error) in [
            (json!({"type": "system", "action": "reboot"}), "System: unknown command"),
            (json!({"type": "system", "awake": "forever"}), "System: unknown keep awake"),
            (json!({"type": "system", "action": "theme", "theme": "blue"}), "System: unknown theme"),
            (json!({"type": "system", "action": "brightness", "change": "max"}), "System: unknown brightness change"),
            (json!({"type": "system", "action": "brightness", "screen": "12"}), "System: unknown screen"),
        ] {
            assert_eq!(texts(&run(json!([step]), "")), [(error.into(), false)]);
        }
        // Media's mic and output, System's Wi-Fi or Bluetooth: Try it never mutes, switches or turns a radio; it gives nothing
        let x = run(
            json!([{"type": "media", "id": "s1", "action": "mic"}, {"type": "media", "action": "output"}, {"type": "media", "action": "output", "device": "next"},
                   {"type": "system", "id": "s2", "action": "wireless"}, {"type": "system", "action": "wireless", "radio": "bluetooth", "turn": "on"},
                   {"type": "system", "action": "wireless", "radio": "wifi", "turn": "off"}]),
            "",
        );
        assert_eq!(
            texts(&x),
            [
                ("Would mute or unmute the mic".into(), true),
                ("Would switch the sound to the next output".into(), true),
                ("Would switch the sound to the next output".into(), true),
                ("Would turn Wi-Fi on or off".into(), true),
                ("Would turn Bluetooth on".into(), true),
                ("Would turn Wi-Fi off".into(), true),
            ]
        );
        assert!(x.ctx.trace.iter().all(|e| e.out.is_none()));
        for (step, error) in [
            (json!({"type": "system", "action": "wireless", "radio": "nfc"}), "System: unknown radio"),
            (json!({"type": "system", "action": "wireless", "turn": "flip"}), "System: unknown radio command"),
        ] {
            assert_eq!(texts(&run(json!([step]), "")), [(error.into(), false)]);
        }
        // Ask me: the first choice (Yes), then as an If
        let x = run(json!([{"type": "ask", "id": "s1", "options": ["English", " ", "{selection}"]}, {"type": "copy", "text": "{s1.choice}"}]), "Deutsch");
        assert_eq!(texts(&x), [("Took English, the first choice (Try it doesn't ask)".into(), true), ("Would copy: English".into(), true)]);
        let x = run(
            json!([{"type": "ask", "id": "s1", "mode": "yesno", "yesSteps": [{"type": "notify", "text": "lane {s1.choice}"}, {"type": "stop"}]}, {"type": "copy"}]),
            "",
        );
        let took = "Took Yes, so the yes actions ran (Try it doesn't ask)";
        assert_eq!(texts(&x), [(took.into(), true), ("Would show: lane Yes".into(), true), ("Stopped the pill".into(), true)], "its lane, then its stop");
        let x = run(json!([{"type": "ask", "mode": "yesno", "noSteps": [{"type": "stop"}]}, {"type": "notify", "text": "ok"}]), "");
        assert_eq!(texts(&x), [("Took Yes, so the pill went on (Try it doesn't ask)".into(), true), ("Would show: ok".into(), true)]);
        assert_eq!(texts(&run(json!([{"type": "ask", "options": [" ", "{prompt}"]}]), "")), [("Input: no choices".into(), false)]);
        let lanes = json!({"steps": [{"type": "ask", "mode": "yesno", "noSteps": [{"type": "copy"}]}]});
        assert_eq!(pill_steps(&lanes).len(), 2, "an Ask me step's lanes are the pill's steps");
    }

    // An Ask me ring: its pills name the ask and the choice, and a pick reaches the waiting step only from its own ring
    #[test]
    fn ask_rings_and_picks() {
        let _turn = ASKS.lock().unwrap_or_else(|e| e.into_inner());
        let ring = ask_ring(&json!({}), &json!({"id": "p"}), 7, &["Yes".into(), "No".into()], true);
        // heard as the pill's ring on hover, never with its On open or On choose
        let s = json!({"ringSound": {"sound": "tick", "volume": 30, "open": true, "choose": true}});
        assert_eq!(ask_ring(&s, &json!({"id": "p"}), 7, &["Yes".into()], false)["sound"], json!({"sound": "tick", "volume": 30}));
        assert_eq!((ring["cmd"].as_str(), ring["ring"].as_str()), (Some("ring"), Some(":ask:7")));
        let items: Vec<(&str, &str, &str)> =
            ring["items"].as_array().unwrap().iter().map(|i| (i["id"].as_str().unwrap(), i["label"].as_str().unwrap(), i["icon"].as_str().unwrap())).collect();
        assert_eq!(items, [(":ask:7:0", "Yes", "check"), (":ask:7:1", "No", "x")]);
        assert!(ring["items"][0]["prompt"] == "" && ring["items"][0]["folder"] == "", "no bar, no folder: a pick only answers");
        assert_eq!((ask_pick(":ask:7:1"), ask_pick("pill_1"), ask_pick(":ask:x:1"), ask_pick(":files")), (Some((7, 1)), None, None, None));
        let (tx, rx) = mpsc::channel();
        *asking() = Some(Asking { id: 9, tx });
        ask_answer(8, Some(0));
        assert!(rx.try_recv().is_err() && asking().is_some(), "another ask's pick");
        ask_answer(9, Some(1));
        assert_eq!((rx.try_recv().ok(), asking().is_none()), (Some(Some(1)), true));
    }

    // A prompt the bar sent into a recent conversation skips Answer it's questions (Jev hasn't the conversation): its If's
    // no lane (Answer it's "not sure" one) runs, then the steps after the If, whatever its no end (a Stop in that lane)
    #[test]
    fn a_routed_prompt_skips_jev() {
        let mut steps = crate::store::answer_it_loaded("s1", json!(90));
        steps[1]["noSteps"] = json!([{"type": "notify", "text": "lane"}, {"type": "stop"}]);
        steps.push(json!({"type": "notify", "text": "after"}));
        let pill = json!({"label": "Ask", "input": "prompt", "steps": steps});
        let mut x = exec(pill.clone(), json!({}), "");
        x.ctx.vars.insert("prompt".into(), "is it poisonous?".into());
        x.ctx.cont = Some("2025-03-14 101500 Mushroom.html".into());
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        let shown: Vec<String> = lines(&x).into_iter().filter(|(s, _, _)| s == "notify").map(|(_, t, _)| t).collect();
        assert_eq!(shown, ["Would show: lane", "Would show: after"]);
    }

    // Find on screen (Screenshot, a Find question, Render element) runs for real in Try it, so only Render element's
    // failures are tested here (no screen copied, nothing drawn): without the screenshot or a place it fails; an Ask Jev
    // or Find on screen step from before that no load migrated is no step any more
    #[test]
    fn find_on_screen_dry() {
        let run = |steps: Value, prompt: &str, sel: &str| {
            let pill = json!({"label": "Find on screen", "input": "prompt", "steps": steps});
            let mut x = exec(pill.clone(), json!({}), sel);
            x.ctx.vars.insert("prompt".into(), prompt.into());
            x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
            assert!(x.ctx.trace.iter().all(|e| e.out.is_none()), "a failed step gives nothing");
            lines(&x)
        };
        for old in ["find", "jev"] {
            assert_eq!(run(json!([{"type": old}, {"type": "notify", "text": "after"}]), "x", ""), [(old.into(), format!("Unknown action: {old}"), false)]);
        }
        assert_eq!(
            run(json!([{"type": "box", "value": "0.1, 0.1, 0.2, 0.2"}]), "", ""),
            [("box".into(), "Render element: add a Screenshot action first".into(), false)]
        );
        assert_eq!(
            run(json!([{"type": "box", "value": "{box}"}]), "", ""),
            [("box".into(), "Render element: not a box".into(), false)],
            "no Jev step before it"
        );
        assert_eq!(run(json!([{"type": "box", "value": "here", "units": "px"}]), "", ""), [("box".into(), "Render element: not a box".into(), false)]);
        let refs = json!({"type": "box", "id": "s3", "x": "{s2.x}", "y": "{s2.y}", "width": "{s2.width}", "height": "{s2.height}", "units": "px"});
        assert_eq!(run(json!([refs]), "", ""), [("box".into(), "Render element: not a box".into(), false)], "no Find on screen gave them");
        let typed = json!({"type": "box", "x": "0.1", "y": "0.1", "width": "0.2", "height": "0.2", "units": "shot"});
        assert_eq!(run(json!([typed]), "", ""), [("box".into(), "Render element: add a Screenshot action first".into(), false)]);
        let mut of = typed.clone();
        of["of"] = json!("s1");
        assert_eq!(run(json!([of]), "", ""), [("box".into(), "Render element: its Screenshot didn't run".into(), false)]);
        let find = json!({"type": "ai", "model": "jev", "input": "{s1.picture}", "questions": [{"id": "q1", "kind": "find", "text": "{prompt}"}]});
        let pill = json!({"input": "prompt", "steps": [{"type": "screenshot", "id": "s1"}, find, {"type": "box"}]});
        assert!(!pill_jev_bar(&pill) && !pill_shows_answer(&pill), "its bar closes when it's sent: no answer panel waits");
    }

    // Rondell Light: no ring shows a pill of Find files alone, and one that runs says why it ends
    #[cfg(feature = "light")]
    #[test]
    fn light_says_it_has_no_file_search() {
        let find = json!({"input": "prompt", "steps": [{"type": "files", "query": ""}]});
        assert!(pill_missing(&find) && !pill_finds_as_typed(&find) && rings::pill_hint(&find).is_empty());
        assert!(!pill_missing(&json!({"steps": [{"type": "copy"}, {"type": "files"}]})) && !pill_missing(&json!({"steps": []})));
        let mut x = exec(find.clone(), json!({}), "");
        x.run_steps(find["steps"].as_array().unwrap(), 1).unwrap();
        assert!(x.ctx.trace.iter().any(|e| !e.ok && e.text == "Rondell Light has no file search"));
    }

    // Find files: Try it searches for real; with file search off it says so, with nothing to look for too
    #[cfg(not(feature = "light"))]
    #[test]
    fn find_files_dry() {
        let pill = json!({"label": "Find", "steps": [{"type": "files", "query": ""}, {"type": "copy"}]});
        let mut x = exec(pill.clone(), json!({"files": {"on": false}}), "the invoice");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("files".into(), "File search is off (Settings → File search)".into(), false)], "it ends the pill");
        let mut x = exec(pill.clone(), json!({"files": {"on": true}}), " ");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("files".into(), "Find files: nothing to look for".into(), false)]);
        // Only a pill that starts by finding what's typed gets the find bar
        assert!(pill_finds_as_typed(&pill));
        assert!(!pill_finds_as_typed(&json!({"steps": [{"type": "files", "query": "{selection}"}]})), "a query of its own");
        assert!(
            !pill_finds_as_typed(&json!({"steps": [{"type": "ai", "message": "keywords for {prompt}"}, {"type": "files", "query": "{result}"}]})),
            "the AI picks the words first"
        );
        assert!(!pill_finds_as_typed(&json!({"steps": [{"type": "if", "yesSteps": [{"type": "files", "query": ""}]}]})), "in a lane");
    }

    #[test]
    fn only_a_media_pill_skips_the_busy_pill() {
        assert!(pill_only_media(&json!({"steps": [{"type": "media", "action": "next"}]})));
        assert!(pill_only_media(&json!({"steps": [{"type": "media", "action": "playpause"}, {"type": "media", "action": "volup"}]})));
        assert!(!pill_only_media(&json!({"steps": [{"type": "media", "action": "next"}, {"type": "open", "url": "x"}]})), "another step: it's busy");
        assert!(!pill_only_media(&json!({"steps": [{"type": "if", "yesSteps": [{"type": "media", "action": "next"}]}]})), "an If");
        assert!(!pill_only_media(&json!({"steps": []})), "nothing to show");
    }

    #[test]
    fn dry_failures_and_the_deadline() {
        let settings = json!({"models": [{"id": "m", "name": "Claude", "provider": "anthropic", "model": "claude-x"}], "providers": {}, "rings": []});
        let pill = json!({"steps": [{"type": "ai", "model": "gone"}]});
        let mut x = exec(pill.clone(), settings.clone(), "x");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("ai".into(), "Model not found: gone".into(), false)]);
        // No provider yet: the stock steps' presets don't exist until one is added
        let pill = json!({"steps": [{"type": "ai", "model": "fast"}]});
        let mut x = exec(pill.clone(), json!({"models": [], "providers": {}, "rings": []}), "x");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("ai".into(), "Add an AI provider in Settings".into(), false)]);
        // No key: the call fails before any request, and says why
        let pill = json!({"steps": [{"type": "ai", "model": "m"}, {"type": "copy"}]});
        let mut x = exec(pill.clone(), settings.clone(), "x");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("ai".into(), "Claude: No API key set".into(), false)]);
        let pill = json!({"steps": [{"type": "if", "test": "regex", "pattern": "(["}]});
        let mut x = exec(pill.clone(), settings.clone(), "x");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("if".into(), "If text: the pattern doesn't work".into(), false)]);
        let pill = json!({"steps": [{"type": "bogus"}]});
        let mut x = exec(pill.clone(), settings.clone(), "x");
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!(lines(&x), [("bogus".into(), "Unknown action: bogus".into(), false)]);
        // Past the deadline, the next step doesn't start
        let pill = json!({"steps": [{"type": "copy"}, {"type": "copy"}]});
        let mut x = exec(pill.clone(), settings.clone(), "x");
        x.ctx.deadline = Some(Instant::now() - Duration::from_millis(1));
        x.run_steps(pill["steps"].as_array().unwrap(), 1).unwrap();
        assert_eq!((lines(&x), x.ctx.error.as_str()), (vec![("copy".into(), "Timed out".into(), false)], "Timed out"));
    }

    #[test]
    fn try_it_replies() {
        let settings = json!({"models": [], "rings": []});
        let r = pill_try(&json!({"id": "t1", "pill": {"steps": [{"type": "copy", "text": "{prompt}!"}]}, "sample": "  s  ", "prompt": "p"}), &settings, None);
        assert_eq!(r["op"], "pillTried");
        assert_eq!(r["id"], "t1");
        assert_eq!(r["trace"][0]["text"], "Would copy: p!");
        assert!(r["trace"][0]["ok"] == true && r["trace"][0]["ms"].is_u64() && r["error"] == "");
        // each line names its step's place, lanes included, so Settings puts it on that step's card
        let steps = json!([{"type": "if", "test": "contains", "values": ["s"], "yes": "continue",
            "yesSteps": [{"type": "if", "test": "contains", "values": ["s"], "yes": "continue", "yesSteps": [{"type": "copy"}]}]}, {"type": "copy"}]);
        let r = pill_try(&json!({"id": "t2", "pill": {"steps": steps}, "sample": "s"}), &settings, None);
        let paths: Vec<String> = r["trace"].as_array().unwrap().iter().map(|t| t["path"].to_string()).collect();
        assert_eq!(paths, [r#"[0]"#, r#"[0,"yesSteps",0]"#, r#"[0,"yesSteps",0,"yesSteps",0]"#, r#"[1]"#]);
        let r = pill_try(&json!({"id": 7, "pill": "x"}), &settings, None);
        assert_eq!((r["id"].as_i64(), r["error"].as_str()), (Some(7), Some("No pill to try")));
        // It starts from the kept values in the file it's given, and never writes it
        let file = std::env::temp_dir().join(format!("rondell-try-kept-{}.json", std::process::id()));
        std::fs::write(&file, r#"{"mode": "k"}"#).unwrap();
        let pill = json!({"steps": [{"type": "copy", "text": "{mode}"}, {"type": "set", "name": "mode", "value": "new", "keep": true}]});
        let r = pill_try(&json!({"id": "t3", "pill": pill}), &settings, Some(file.clone()));
        assert_eq!(r["trace"][0]["text"], "Would copy: k");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"mode": "k"}"#);
        let r = pill_try(&json!({"id": "t4", "pill": pill}), &settings, None);
        assert_eq!(r["trace"][0]["text"], "  •  Nothing to copy", "no file: the name starts empty");
        let _ = std::fs::remove_file(&file);
        let r = agent_build(&json!({"id": "a", "preset": {"provider": "openai", "model": "gpt-5"}, "message": "m"}), &json!({"providers": {}}));
        assert_eq!(
            r,
            json!({"op": "agentBuilt", "id": "a", "text": "", "error": "No API key set", "status": 0, "detail": "No API key set", "retry": 0, "quota": ""})
        );
    }

    #[test]
    fn try_it_up_to_a_step() {
        let settings = json!({"models": [], "rings": []});
        let lines = |r: &Value| r["trace"].as_array().unwrap().iter().map(|t| (t["path"].to_string(), field(&t["text"]))).collect::<Vec<_>>();
        let steps = json!([{"type": "copy", "text": "a"}, {"type": "copy", "text": "b"}, {"type": "copy", "text": "c"}]);
        let r = pill_try(&json!({"id": "u1", "pill": {"steps": steps}, "sample": "s", "upTo": [1]}), &settings, None);
        assert_eq!(lines(&r), [("[0]".into(), "Would copy: a".into()), ("[1]".into(), "Would copy: b".into())]);
        // an If on the path takes its lane there whatever it decided; the other lane and the steps after don't run
        let steps = json!([{"type": "if", "test": "contains", "values": ["zzz"],
            "yesSteps": [{"type": "copy", "text": "y1"}, {"type": "copy", "text": "y2"}], "noSteps": [{"type": "copy", "text": "n"}, {"type": "stop"}]}, {"type": "copy", "text": "after"}]);
        let r = pill_try(&json!({"id": "u2", "pill": {"steps": steps.clone()}, "sample": "s", "upTo": [0, "yesSteps", 0]}), &settings, None);
        let no = "No, the selected text didn't contain “zzz”";
        let want: [(String, String); 2] =
            [("[0]".into(), format!("{no}, but the yes actions ran to reach your action")), (r#"[0,"yesSteps",0]"#.into(), "Would copy: y1".into())];
        assert_eq!(lines(&r), want);
        let r = pill_try(&json!({"id": "u3", "pill": {"steps": steps.clone()}, "sample": "s", "upTo": [0, "noSteps", 0]}), &settings, None);
        assert_eq!(lines(&r), [("[0]".into(), format!("{no}, so the no actions ran")), (r#"[0,"noSteps",0]"#.into(), "Would copy: n".into())]);
        // a lane step before the target runs without its lanes
        let r = pill_try(&json!({"id": "u4", "pill": {"steps": steps}, "sample": "zzz", "upTo": [1]}), &settings, None);
        assert_eq!(
            lines(&r),
            [("[0]".into(), "Yes, the selected text contained “zzz”, so the pill went on".into()), ("[1]".into(), "Would copy: after".into())]
        );
    }

    #[test]
    fn try_it_clipboard_is_the_selection() {
        let settings = json!({"models": [], "rings": []});
        let pill = json!({"steps": [{"type": "copy", "text": "<{selection}>"}]});
        let r = pill_try_on(&json!({"id": "c1", "pill": pill.clone()}), &settings, None, "  clip  ".into());
        assert_eq!(r["trace"][0]["text"], "Would copy: <clip>");
        let r = pill_try_on(&json!({"id": "c2", "pill": pill, "sample": "own"}), &settings, None, "clip".into());
        assert_eq!(r["trace"][0]["text"], "Would copy: <own>", "a sample still wins");
        // An empty text leaves the clipboard alone and says so
        let empty = json!({"label": "Up", "steps": [{"type": "copy", "text": "{selection}"}]});
        let r = pill_try_on(&json!({"id": "c3", "pill": empty}), &settings, None, String::new());
        assert_eq!(r["trace"][0]["text"], "Up  •  Nothing to copy");
        // A folder-only copy opens the files ring, but a step that attaches files stops instead of sending none
        let mut p = Press::empty(1);
        p.folders = vec!["C:\\dir".into()];
        assert_eq!(press_files(&p), Err("A folder can't be attached".into()));
        p.files = vec!["C:\\a.pdf".into()];
        assert_eq!(press_files(&p), Ok(vec!["C:\\a.pdf".into()]), "files beside a folder go");
        // Record's run-before reads the same way
        let p = sample_press(&Value::Null, " clip ".into());
        assert_eq!((p.selection.as_str(), p.clipboard.as_str()), ("clip", " clip "));
        assert_eq!(sample_press(&json!(" own "), "clip".into()).selection, "own");
    }

    #[test]
    fn jev_waits_and_goes_on() {
        // A parked run goes on with jev_go, and a newer one drops the older
        let first = Arc::new(Mutex::new(None));
        let f = first.clone();
        let t = std::thread::spawn(move || {
            let mut x = exec(json!({}), json!({}), "");
            x.ctx.dry = false;
            *f.lock().unwrap() = Some(x.park());
        });
        while pending().is_none() {
            std::thread::yield_now();
        }
        jev_go();
        t.join().unwrap();
        assert_eq!(*first.lock().unwrap(), Some(true));
        let token = CancelToken::new();
        let tk = token.clone();
        let t = std::thread::spawn(move || {
            let mut x = exec(json!({}), json!({}), "");
            x.ctx.cancel = tk;
            x.park()
        });
        while pending().is_none() {
            std::thread::yield_now();
        }
        token.cancel(); // the bar's Escape
        assert!(!t.join().unwrap());
        assert!(pending().is_none());
        // Answer it on Ask AI in a prompt bar that waits for it (here, not in a test of its own: one PENDING): the answer
        // shows in the bar, the pill waits, Enter runs the rest (the AI); Escape ends it there
        let bar = |enter: bool| {
            let t = std::thread::spawn(|| answer_it_run(jev_says(0.95, 0.1, 0.97), "Is the sky blue?", "", |x| x.jev_bar = true).0);
            while pending().is_none() {
                std::thread::yield_now();
            }
            if enter {
                jev_go();
            } else {
                drop_pending();
            }
            t.join().unwrap()
        };
        let went = bar(true);
        let steps: Vec<&str> = went.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(
            (steps, went.last().map(|e| e.1.as_str())),
            (vec!["ai", "if", "notify", "stop", "notify"], Some("Would show: the AI answers")),
            "Enter: the AI answers"
        );
        assert_eq!((went[2].1.as_str(), went[3].1.as_str()), ("Would show: Yes 97%", ""), "the answer shows in the bar; its Stop waits there");
        assert_eq!(bar(false).len(), 4, "Escape: the pill ends where it waits");
        // Two messages before the Stop: the first takes the bar, the next one replaces its text, and the Stop waits on it
        let t = std::thread::spawn(|| {
            let mut x = exec(json!({}), json!({}), "");
            x.jev_bar = true;
            x.ctx.vars.insert("s1.q3".into(), "Yes".into());
            x.ctx.vars.insert("s1.q3_confidence".into(), "97".into());
            let steps = json!([{"type": "notify", "text": "A"}, {"type": "notify", "text": "{s1.q3}"}, {"type": "stop"}, {"type": "notify", "text": "after"}]);
            x.run_steps(steps.as_array().unwrap(), 1).unwrap();
            (lines(&x), COMMANDS.with(|c| c.take()))
        });
        while pending().is_none() {
            std::thread::yield_now();
        }
        jev_go();
        let (l, cmds) = t.join().unwrap();
        let shown: Vec<(&str, &str)> =
            cmds.iter().filter(|c| c["cmd"] == "jev-bar").map(|c| (c["verdict"].as_str().unwrap(), c["pct"].as_str().unwrap())).collect();
        assert_eq!(shown, [("A", ""), ("Yes", "97%")]);
        assert_eq!(l.last().map(|e| e.1.as_str()), Some("Would show: after"), "Enter: the rest runs");
    }
}
