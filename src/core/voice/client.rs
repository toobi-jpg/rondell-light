// Voice input's core side: one `rondell.exe --voice` helper at a time, started like llama-server (suspended, in the
// kill-on-close job, a clean environment, no window), its stdin fed by a writer thread and its stdout read on a worker,
// each line a CoreMsg::Voice. Router (pure.rs) decides who hears it: the prompt bar, the chat panel's page or the note
// that started listening. It loads on a preload (never listens), quits 5 minutes after the last use, and at once when
// voice input is switched off or removed. Nothing heard is logged or written anywhere (N89): partials and finals go
// only to their owner's page or bar.
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use slint::{Timer, TimerMode};
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        JobObjects::AssignProcessToJobObject,
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED},
    },
};

use super::pure::{self, Ask, Out, Owner, Router, Said};
use crate::{
    app::App,
    core::{builtin, engine, media::with_com, route, send, spawn_job, CoreMsg},
    store,
};

// A helper that isn't running starts only with this much memory free (it takes ~760 MB); a mic click says no-memory
const ROOM: u64 = 1 << 30;
// How often a running helper's unload time is looked at
const TICK: Duration = Duration::from_secs(15);

// The helper that may run (its number; 0: none): one starting after it was no longer wanted is ended once it's up
static LIVE: AtomicU64 = AtomicU64::new(0);
static NEXT: AtomicU64 = AtomicU64::new(0);
// The running helper by its number: builtin::remove ends it before deleting its files (stop_now)
static PROC: Mutex<Option<(u64, Child)>> = Mutex::new(None);
// The last look asked for (refresh): an older one's result, landing late, is dropped
static ASKED: AtomicU64 = AtomicU64::new(0);
// stop_now ended the helper for a removal: none starts until a look asked for after it lands
static HELD: AtomicBool = AtomicBool::new(false);

// What a worker found (refresh): voice input may show its mic (downloaded, on, one of the user's languages heard), the
// helper's language and the capture devices; n: which look it was
#[derive(Default)]
pub struct Avail {
    n: u64,
    on: bool,
    lang: String,
    devices: Vec<Value>,
}

pub struct Client {
    router: Router,
    gen: u64,                         // the helper now; lines of an earlier one are dropped
    tx: Option<mpsc::Sender<String>>, // its stdin's writer; None: no helper
    lang: String,                     // the language it was started with
    avail: Avail,
    failed: Option<String>, // the last helper ended with this error: none starts again until a retry's look lands
    retry: bool,            // a look that clears `failed` is on its way
    exits: pure::Exits,     // helpers that ended unannounced: the second in a row fails
    timer: Timer,           // the unload check while a helper runs
}

impl Client {
    pub fn new() -> Self {
        Client {
            router: Router::new(Instant::now()),
            gen: 0,
            tx: None,
            lang: String::new(),
            avail: Avail::default(),
            failed: None,
            retry: false,
            exits: pure::Exits::default(),
            timer: Timer::default(),
        }
    }

    // What voice input may do is looked at again on a worker (CoreMsg::VoiceState). retry (Rondell started, the settings
    // changed, a built-in model's status came): a helper that failed may start again; a page opening only looks.
    pub fn refresh(&mut self, settings: &Arc<Value>, retry: bool) {
        let n = ASKED.fetch_add(1, Ordering::Relaxed) + 1;
        self.retry |= retry;
        let settings = settings.clone();
        spawn_job("voice state", move || send(CoreMsg::VoiceState(Avail { n, ..avail(&settings) })));
    }

    // The pages hear whether they may listen; switched off, removed or no language heard: the helper quits
    pub fn state(&mut self, app: &mut App, settings: &Arc<Value>, a: Avail) {
        if a.n != ASKED.load(Ordering::Relaxed) {
            return;
        }
        HELD.store(false, Ordering::Relaxed);
        if std::mem::take(&mut self.retry) {
            (self.failed, self.exits) = (None, pure::Exits::default());
        }
        self.avail = a;
        if !self.avail.on {
            let outs = self.router.quit();
            self.apply(app, settings, outs);
        }
        app.answer_mut().voice_state(self.page_state(settings, "chat"));
        app.notes_mut().voice_state(self.page_state(settings, "notes"));
        // The bar has no Listen switch: its Input step's Listen right away is its own (Prompt.listen)
        app.voice_state(self.page_state(settings, ""));
        self.relang(app, settings);
    }

    // The helper hears the language it started with: after a change, it quits once no take is on (the next use starts
    // one with the new language)
    fn relang(&mut self, app: &mut App, settings: &Arc<Value>) {
        if self.tx.is_some() && self.lang != self.avail.lang && !self.router.busy() {
            let outs = self.router.quit();
            self.apply(app, settings, outs);
        }
    }

    // A helper may start: on, not failed since the last retry, not held by a removal
    fn may_start(&self) -> bool {
        self.avail.on && self.failed.is_none() && !HELD.load(Ordering::Relaxed)
    }

    // {op: "voice", on, hold, listen, device, devices}: listen is the page's Listen switch (voice.chat, voice.notes)
    fn page_state(&self, settings: &Value, switch: &str) -> Value {
        let v = &settings["voice"];
        json!({"op": "voice", "on": self.avail.on, "hold": v["hold"] == true, "listen": v[switch] == true,
               "device": v["device"].as_str().unwrap_or("default"), "devices": self.avail.devices})
    }

    pub fn ask(&mut self, app: &mut App, settings: &Arc<Value>, ask: Ask) {
        let now = Instant::now();
        let outs = match ask {
            // Off, or the helper failed: the error at once, no new helper (a failed one starts again after a retry)
            Ask::Start(owner) if !self.may_start() && !self.router.up() => {
                let code = self.failed.clone().filter(|_| self.avail.on).unwrap_or_else(|| "off".into());
                vec![Out::Page(owner, json!({"op": "voiceError", "code": code}))]
            }
            Ask::Start(owner) => self.router.start(owner, pure::listen_line(settings["voice"]["device"].as_str().unwrap_or("")), room(), now),
            Ask::Stop(owner) => self.router.stop(&owner, now),
            Ask::Cancel(owner) => self.router.cancel(&owner, now),
            Ask::Opened(switch) => {
                if switch.is_none_or(|s| settings["voice"][s] == true) {
                    self.preload(app, settings);
                }
                if switch.is_some() {
                    self.refresh(settings, false);
                }
                return;
            }
            Ask::Device(id) => return save("device", id.into()),
            Ask::Hold(on) => return save("hold", on.into()),
            Ask::Privacy => {
                spawn_job("voice privacy", || {
                    if let Err(e) = engine::launch::shell_open("ms-settings:privacy-microphone", "") {
                        crate::log(&format!("voice: Windows' microphone settings didn't open: {e}"));
                    }
                });
                return;
            }
        };
        self.apply(app, settings, outs);
    }

    // A ring with a listening pill, a bar, the chat panel or a note opened: the model loads (the mic stays shut) when
    // voice input may run and there's room for it
    pub fn preload(&mut self, app: &mut App, settings: &Arc<Value>) {
        if self.may_start() {
            let outs = self.router.preload(room(), Instant::now());
            self.apply(app, settings, outs);
        }
    }

    // A bar opened with its mic: a helper that fails while the bar waits idle tells it (Router::watch)
    pub fn watch(&mut self, bar: Owner) {
        self.router.watch(bar);
    }

    // A line from helper `gen`, or None: it ended
    pub fn heard(&mut self, app: &mut App, settings: &Arc<Value>, gen: u64, said: Option<Said>) {
        if gen != self.gen || self.tx.is_none() {
            return;
        }
        let outs = match said {
            Some(s) => {
                // model-missing, load-failed, start-failed: no helper starts again until a retry
                if let Said::Error(code) = &s {
                    if code != pure::NO_MIC && code != pure::MIC_BLOCKED {
                        self.failed = Some(code.clone());
                    }
                }
                if matches!(s, Said::Ready) {
                    self.exits.ready();
                }
                self.router.heard(s, Instant::now())
            }
            // Not our quit (that drops tx first): it crashed or was ended. A take on hears it failed; the next use starts
            // a new helper, unless the last one ended this way too without loading
            None => {
                self.end();
                if self.exits.exited() {
                    self.failed.get_or_insert_with(|| "exited".into());
                }
                self.router.exited()
            }
        };
        self.apply(app, settings, outs);
        self.relang(app, settings);
    }

    // The unload check (TICK)
    pub fn tick(&mut self, app: &mut App, settings: &Arc<Value>) {
        if self.router.due(Instant::now()) {
            let outs = self.router.quit();
            self.apply(app, settings, outs);
        }
    }

    fn apply(&mut self, app: &mut App, settings: &Arc<Value>, outs: Vec<Out>) {
        for o in outs {
            match o {
                Out::Page(Owner::Chat(page), op) => app.answer_mut().voice_op(&page, &op),
                Out::Page(Owner::Note, op) => app.notes_mut().voice_op(&op),
                Out::Page(Owner::Bar(bar), mut op) => {
                    op["cmd"] = "voice".into();
                    op["bar"] = bar.into();
                    app.command(op);
                }
                Out::Line(line) => {
                    if let Some(tx) = &self.tx {
                        let _ = tx.send(line);
                    }
                }
                Out::Spawn => self.spawn(settings),
                Out::Quit => {
                    if let Some(tx) = &self.tx {
                        let _ = tx.send("quit".into());
                    }
                    self.end();
                }
            }
        }
    }

    // A new helper (its lines carry its number); what's sent before it's up waits in the channel
    fn spawn(&mut self, settings: &Arc<Value>) {
        let gen = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
        LIVE.store(gen, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        (self.gen, self.tx) = (gen, Some(tx));
        self.timer.start(TimerMode::Repeated, TICK, || send(CoreMsg::VoiceTick));
        self.lang = self.avail.lang.clone();
        let (settings, lang) = (settings.clone(), self.lang.clone());
        if !spawn_job("voice", move || run(gen, &settings, &lang, rx)) {
            send(CoreMsg::Voice { gen, said: None });
        }
    }

    // This helper is done with: its stdin closes (it quits), and one still starting is ended once it's up
    fn end(&mut self) {
        self.tx = None;
        self.timer.stop();
        let _ = LIVE.compare_exchange(self.gen, 0, Ordering::Relaxed, Ordering::Relaxed);
    }
}

// builtin::remove: the helper ends now (its DLLs and model files are open while it runs); the core hears it ended. None
// starts again, nor counts a look asked for before this, until a newer look lands (the status after the removal asks).
pub fn stop_now() {
    HELD.store(true, Ordering::Relaxed);
    ASKED.fetch_add(1, Ordering::Relaxed);
    LIVE.store(0, Ordering::Relaxed);
    let running = PROC.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((_, mut c)) = running {
        let _ = c.kill();
        let _ = c.wait();
    }
}

// A ring that holds a pill whose Input step listens as its bar opens (Type it with Listen right away, lanes included):
// its opening loads the model
pub fn ring_listens(settings: &Value, items: &[Value]) -> bool {
    items
        .iter()
        .filter_map(|it| engine::find_pill(settings, it["id"].as_str()?))
        .any(|p| engine::pill_steps(&p).iter().any(|s| s["type"] == "ask" && s["mode"] == "type" && s["listen"] == true))
}

// builtinStatus's voice model: which of the user's languages it hears
pub fn languages(settings: &Value) -> Value {
    let (covered, missing) = pure::heard(&route::user_languages(settings));
    json!({"covered": covered, "missing": missing})
}

// On a worker: it reads the catalog and the models folder, and lists the microphones
fn avail(settings: &Value) -> Avail {
    let lang = pure::language(&route::user_languages(settings));
    let on = lang.is_some() && builtin::voice_here(settings);
    let devices = if on { with_com(|| unsafe { super::capture_devices() }) } else { Vec::new() };
    Avail { n: 0, on, lang: lang.unwrap_or_default(), devices }
}

fn room() -> bool {
    let mut mem = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut mem) }.is_err() || mem.ullAvailPhys >= ROOM
}

fn save(key: &str, value: Value) {
    let saved = store::update(|s| {
        if let Some(v) = s.entry("voice").or_insert_with(|| json!({})).as_object_mut() {
            v.insert(key.into(), value);
        }
    });
    if let Err(e) = saved {
        crate::log(&format!("voice: {e}"));
    }
}

// The helper's life, on its worker: its files checked, started, its stdout read line by line until it ends
fn run(gen: u64, settings: &Value, lang: &str, rx: mpsc::Receiver<String>) {
    let said = |s: Option<Said>| send(CoreMsg::Voice { gen, said: s });
    let child =
        builtin::voice_files(settings).map_err(|e| (pure::MODEL_MISSING, e)).and_then(|(rt, model)| start(&rt, &model, lang).map_err(|e| ("start-failed", e)));
    let mut child = match child {
        Ok(c) => c,
        Err((code, e)) => {
            crate::log(&format!("voice: the helper didn't start: {e}"));
            said(Some(Said::Error(code.into())));
            return said(None);
        }
    };
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else { return said(None) };
    {
        let mut p = PROC.lock().unwrap_or_else(|e| e.into_inner());
        if LIVE.load(Ordering::Relaxed) != gen {
            drop(p);
            let _ = child.kill();
            let _ = child.wait();
            return said(None);
        }
        *p = Some((gen, child));
    }
    spawn_job("voice in", move || write_lines(stdin, rx));
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        if let Some(s) = pure::said(&line) {
            said(Some(s));
        }
    }
    // Its stdout closed: it ended (quit, an error, a crash, stop_now)
    let ended = PROC.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(g, _)| *g == gen);
    if let Some((_, mut c)) = ended {
        let _ = c.wait();
    }
    said(None)
}

// The core's lines to the helper's stdin; the channel closing closes it, and the helper quits
fn write_lines(mut stdin: ChildStdin, rx: mpsc::Receiver<String>) {
    for line in rx {
        if writeln!(stdin, "{line}").and_then(|_| stdin.flush()).is_err() {
            break;
        }
    }
}

// `rondell.exe --voice <runtime> <model> <lang>`, suspended until it's in the job, so it never runs outside it; at normal
// priority (it sets that itself)
fn start(runtime: &Path, model: &Path, lang: &str) -> Result<Child, String> {
    let job = builtin::job().ok_or("no job object")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg("--voice").arg(runtime).arg(model).arg(lang);
    builtin::clean_env(&mut cmd);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0 | CREATE_SUSPENDED.0);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let tied = unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) }
        .map_err(|e| format!("it can't be tied to {}: {}", crate::brand::NAME, e.message()));
    if let Err(e) = tied.and_then(|_| builtin::resume(child.id())) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings_that_load_the_model() {
        let ask = |listen: bool| json!({"type": "ask", "mode": "type", "question": "", "listen": listen});
        let settings = json!({"rings": [{"pills": [
            {"id": "plain", "steps": [{"type": "ask", "mode": "type", "question": ""}]},
            {"id": "off", "steps": [ask(false)]},
            {"id": "top", "steps": [ask(true)]},
            {"id": "lane", "steps": [{"type": "if", "yesSteps": [{"type": "copy"}], "noSteps": [ask(true)]}]},
            {"id": "choose", "steps": [{"type": "ask", "mode": "choose", "listen": true}]},
        ]}]});
        let items = |ids: &[&str]| ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>();
        assert!(!ring_listens(&settings, &items(&["plain", "off", "choose", "gone"])));
        assert!(ring_listens(&settings, &items(&["plain", "top"])));
        assert!(ring_listens(&settings, &items(&["lane"])), "in a lane");
        assert!(!ring_listens(&settings, &[]));
    }
}
