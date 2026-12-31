// llama-server as Rondell's child process, started on first use: 127.0.0.1 on a free port, a new random key for each
// start (LLAMA_API_KEY, so it isn't on the command line), no window, and in a job object from before its first
// instruction that kills it when Rondell goes (crash included). One server for the chat models: another model, or images
// for one started without its vision file, replace it once nothing uses it. The embedding model has a server of its own
// beside it (a ring's "the selection is ..." never waits for a chat model to go), and file search's indexing a third one
// of the same model, at idle priority on a graphics card that passed its self-test, else on the CPU (one thread while
// the PC is in use, every physical core but one otherwise; INDEX): interactive embeddings never wait behind a batch,
// and Windows gives them the CPU first. File search's reranker has a fourth (RERANK), on the graphics card when its own
// self-test passed. A watcher thread
// waits for /health (and that the port is our child's, not another program's), notices a crash (the next request starts
// it again) and stops it after its idle time without a request (idle_after); once it's loaded it sleeps until the
// process ends, the last lease goes, settings change (wake_all) or the idle time is up.
// Only process events are logged, never a prompt.
use std::{
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, MutexGuard, OnceLock,
    },
    time::{Duration, Instant},
};

use windows::{
    core::PCWSTR,
    Wdk::Graphics::Direct3D::{D3DKMTSetProcessSchedulingPriorityClass, D3DKMT_SCHEDULINGPRIORITYCLASS_IDLE},
    Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE},
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
        },
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32},
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            },
            SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore},
            Threading::{
                CreateEventW, GetProcessTimes, OpenProcess, OpenThread, ProcessPowerThrottling, ResumeThread, SetEvent, SetProcessInformation,
                WaitForMultipleObjects, CREATE_NO_WINDOW, CREATE_SUSPENDED, IDLE_PRIORITY_CLASS, INFINITE, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE, PROCESS_SYNCHRONIZE, THREAD_SUSPEND_RESUME,
            },
        },
    },
};

use super::fetch::random_hex;
use crate::{
    brand,
    core::{spawn_job, CancelToken},
    http,
};

// Stopped after this long without a request, the chat models' and the embedding model's, by builtin.unload (Free memory:
// soon, normal, late); the embedding model (small) stays longer, so rings keep their full guess
fn idle_chat_embed(unload: &str) -> (Duration, Duration) {
    let (chat, embed) = match unload {
        "soon" => (120, 600),
        "late" => (1800, 10800),
        _ => (600, 3600),
    };
    (Duration::from_secs(chat), Duration::from_secs(embed))
}
// Indexing's server goes soon after its last batch (it's back in a second when indexing goes on)
const IDLE_INDEX: Duration = Duration::from_secs(120);
// The reranker's and a standby chat server's (no request has used it) go soon after a burst of searches: a start is
// ~2 s, and no list waits for one (a rerank or translation counts only within files' RERANK_WINDOW)
const IDLE_RERANK: Duration = Duration::from_secs(180);
const IDLE_STANDBY: Duration = Duration::from_secs(180);
// A model that hasn't loaded by then won't
const LOAD_LIMIT: Duration = Duration::from_secs(180);
// Indexing's server on top of the catalog's settings: a slot (512 tokens each) for every text of a request
// (files/indexer.rs BATCH) and a batch that holds them, so a request's texts go through the model together, not a few
// at a time (llama.cpp's own: 4 slots, 512-token ubatches). On a graphics card the ubatch holds the whole batch too, one
// pass per request (an embedding's text can't be split across ubatches); on the CPU 512 tokens stay faster. Flash
// attention is llama.cpp's default (auto: on), much faster on both.
const INDEX_ARGS: [&str; 6] = ["-np", "32", "-c", "16384", "-b", "4096"];
// The reranker's: a slot (1024 tokens of the catalog's 16384) for each of 16 files at once and a batch that holds them
// (30 files in 0.16 s on a graphics card); a file's text must fit one ubatch
const RERANK_ARGS: [&str; 4] = ["-np", "16", "-b", "4096"];
// The card failed indexing's server (it didn't load, or crashed): the CPU until Rondell restarts
static GPU_FAILED: AtomicBool = AtomicBool::new(false);
// File search's pace on the CPU is low (files/gate.rs: the PC is in use): indexing's server takes one thread
static INDEX_LOW: AtomicBool = AtomicBool::new(false);
// The same for the reranker's
static RERANK_GPU_FAILED: AtomicBool = AtomicBool::new(false);

// Indexing's graphics card: llama-server's name for it, and whether fp16 is off (its self-test needed that)
#[derive(Clone, Debug, PartialEq)]
pub struct Gpu {
    pub dev: String,
    pub no_f16: bool,
}

// What to run: the catalog's model and how
pub struct Spec {
    pub model: String, // the catalog id
    pub name: String,
    pub exe: PathBuf,
    pub gguf: PathBuf,
    pub sha256: String,          // the model file's, from the catalog (the self-tests' results are kept per model)
    pub mmproj: Option<PathBuf>, // the vision file, when the request has images
    pub args: Vec<String>,       // the catalog's server settings (ctx, …)
    pub embed: bool,             // the embedding model: a server of its own (EMBED)
    pub index: bool,             // the embedding model for file search's indexing (INDEX)
    pub rerank: bool,            // file search's reranker (RERANK)
}

impl Spec {
    fn slot(&self) -> usize {
        if self.index {
            INDEX
        } else if self.rerank {
            RERANK
        } else if self.embed {
            EMBED
        } else {
            CHAT
        }
    }
}

// The servers: the chat models', the embedding model's, indexing's and the reranker's
const CHAT: usize = 0;
const EMBED: usize = 1;
const INDEX: usize = 2;
const RERANK: usize = 3;

enum Phase {
    Loading,
    Ready,
    Failed(String),
}

struct Server {
    gen: u64,
    child: Child,
    model: String,
    vision: bool,
    port: u16,
    key: String,
    phase: Phase,
    busy: u32, // requests holding a Lease
    last: Instant,
    // Started for file search's translations (start_standby) and no request has used it since: another model's request
    // replaces it even while it loads, and only a translation that worked keeps it from its idle stop (touch)
    standby: bool,
    // Rondell's own jobs' leases (lease_ready's `yields`: titles, routing): another model's request cancels them, so it
    // never waits behind one
    yields: Vec<(u64, CancelToken)>,
    low: bool,         // indexing's, started on the CPU at the low pace (one thread)
    wake: Arc<Handle>, // its watcher's event (auto-reset): something that changes its idle stop happened
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// A kernel handle works from any thread: a lease's end or a settings change sets the watcher's event
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Handle {
    fn set(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }
}

struct State {
    servers: [Option<Server>; 4], // CHAT, EMBED, INDEX, RERANK
    gen: u64,
}

static STATE: Mutex<State> = Mutex::new(State { servers: [None, None, None, None], gen: 0 });
static CHANGED: Condvar = Condvar::new();

fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

// The server for one request: its address and key. Dropped when the request is done (until then the server is neither
// replaced nor stopped as idle).
pub struct Lease {
    pub base: String,
    pub key: String,
    gen: u64,
    slot: usize,
    touch: bool,         // its end counts as the server's last use (not a translation's lease of a standby server: touch)
    yields: Option<u64>, // its place in the server's yields
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut st = lock();
        if let Some(s) = st.servers[self.slot].as_mut().filter(|s| s.gen == self.gen) {
            s.busy = s.busy.saturating_sub(1);
            if self.touch {
                s.last = Instant::now();
            }
            s.yields.retain(|(id, _)| Some(*id) != self.yields);
            // Its idle time runs from now
            if s.busy == 0 {
                s.wake.set();
            }
        }
        CHANGED.notify_all();
    }
}

// The chat server for model, only if it's loaded now: never started, waited for or put in another one's place (file
// search's translations, titles, routing). Its use keeps a standby server running only through touch. yields: the
// token of the request it's for, cancelled when another model's request wants the slot (the caller's job gives way).
pub fn lease_ready(model: &str, yields: Option<&CancelToken>) -> Option<Lease> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let mut st = lock();
    let s = st.servers[CHAT].as_mut().filter(|s| s.model == model && matches!(s.phase, Phase::Ready))?;
    s.busy += 1;
    if !s.standby {
        s.last = Instant::now();
    }
    let id = yields.map(|t| {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        s.yields.push((id, t.clone()));
        id
    });
    Some(Lease { base: format!("http://127.0.0.1:{}/v1", s.port), key: s.key.clone(), gen: s.gen, slot: CHAT, touch: !s.standby, yields: id })
}

// A lease's use was worth it (a translation that came): its server's idle time starts again
pub fn touch(lease: &Lease) {
    if let Some(s) = lock().servers[lease.slot].as_mut().filter(|s| s.gen == lease.gen) {
        s.last = Instant::now();
    }
}

// The chat server for spec started in the background, only when none runs (one that failed counts as none): never in
// another one's place, nothing waits for it. false: one runs. It's standby until a request uses it.
pub fn start_standby(spec: &Spec) -> Result<bool, String> {
    let mut st = lock();
    if st.servers[CHAT].as_ref().is_some_and(|s| !matches!(s.phase, Phase::Failed(_))) {
        return Ok(false);
    }
    let mut s = start(spec, CHAT, st.gen + 1, None)?;
    s.standby = true;
    st.gen = s.gen;
    st.servers[CHAT] = Some(s);
    CHANGED.notify_all();
    Ok(true)
}

// The server for spec, started (or waited for) as needed. loading: called once if the request has to wait for the model
// to load. Err: why it can't run.
pub fn acquire(spec: &Spec, cancel: Option<&CancelToken>, deadline: Instant, loading: &mut dyn FnMut()) -> Result<Lease, String> {
    let vision = spec.mmproj.is_some();
    let slot = spec.slot();
    // Before the lock: the first look runs llama-server once (and the card's self-test, once until something changes),
    // which isn't counted in the load's deadline
    let looked = Instant::now();
    let device = match slot {
        INDEX => index_device(spec, cancel),
        RERANK => rerank_device(spec, cancel)?.gpu,
        _ => None,
    };
    let deadline = deadline + looked.elapsed();
    let mut st = lock();
    let (mut said, mut waited_on) = (false, None);
    loop {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(http::Error::Cancelled.to_string());
        }
        if Instant::now() >= deadline {
            return Err(format!("{} didn't load in time", spec.name));
        }
        let st_gen = st.gen;
        match st.servers[slot].as_mut() {
            Some(s) if s.model == spec.model && (s.vision || !vision) => match &s.phase {
                Phase::Ready => {
                    s.busy += 1;
                    s.last = Instant::now();
                    s.standby = false;
                    return Ok(Lease { base: format!("http://127.0.0.1:{}/v1", s.port), key: s.key.clone(), gen: s.gen, slot, touch: true, yields: None });
                }
                Phase::Loading => {
                    waited_on = Some(s.gen);
                    if !said {
                        said = true;
                        loading();
                    }
                }
                // This load failed: said to whoever waited for it; a later request tries again
                Phase::Failed(e) if waited_on == Some(s.gen) => return Err(e.clone()),
                Phase::Failed(_) => st.servers[slot] = None,
            },
            // Another model (or no vision): replaced once no request uses it; a standby one at once, even while it loads
            Some(s) if s.busy == 0 && (s.standby || !matches!(s.phase, Phase::Loading)) => {
                let why = if s.model == spec.model { "images need its vision file" } else { "another model" };
                crate::log(&format!("built-in: llama-server for {} stopped ({why})", s.model));
                kill(s);
                st.servers[slot] = None;
                continue;
            }
            // In use: Rondell's own jobs on it stop now (their leases go as their requests close)
            Some(s) => s.yields.drain(..).for_each(|(_, t)| t.cancel()),
            None => {
                let s = start(spec, slot, st_gen + 1, device.as_ref())?;
                st.gen = s.gen;
                waited_on = Some(s.gen);
                st.servers[slot] = Some(s);
                if !said {
                    said = true;
                    loading();
                }
                continue;
            }
        }
        st = CHANGED.wait_timeout(st, Duration::from_millis(250)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
    }
}

// Whether spec's server runs its model (loading or loaded, with its vision file if it needs one): a request for it
// starts nothing, so nothing reads the model's files
pub fn serves(spec: &Spec) -> bool {
    lock().servers[spec.slot()].as_ref().is_some_and(|s| s.model == spec.model && (s.vision || spec.mmproj.is_none()) && !matches!(s.phase, Phase::Failed(_)))
}

// The model the chat models' server runs and whether it's ready (Settings, the busy pill's "Loading model...")
pub fn running() -> Option<(String, bool)> {
    lock().servers[CHAT].as_ref().filter(|s| !matches!(s.phase, Phase::Failed(_))).map(|s| (s.model.clone(), matches!(s.phase, Phase::Ready)))
}

// Whether a server for requests runs this model (not indexing's): Some(true) loaded, Some(false) loading, None not
// running
pub fn state_of(model: &str) -> Option<bool> {
    lock().servers[..INDEX].iter().flatten().find(|s| s.model == model && !matches!(s.phase, Phase::Failed(_))).map(|s| matches!(s.phase, Phase::Ready))
}

// Whether indexing's server runs on a graphics card (as far as it's known: false until its first start)
pub fn index_gpu() -> bool {
    !GPU_FAILED.load(Ordering::Relaxed) && DEVICE.try_lock().is_ok_and(|d| d.as_ref().is_some_and(Option::is_some))
}

// Whether the reranker's server runs or is loading (a warm-up has nothing to do then)
pub fn rerank_running() -> bool {
    lock().servers[RERANK].as_ref().is_some_and(|s| !matches!(s.phase, Phase::Failed(_)))
}

// Whether indexing's server runs and has loaded (a request that failed then was refused, not the server's failure)
pub fn index_up() -> bool {
    lock().servers[INDEX].as_mut().is_some_and(|s| matches!(s.phase, Phase::Ready) && matches!(s.child.try_wait(), Ok(None)))
}

// File search's pace (low: the PC is in use). Indexing's server on the CPU started at the other pace stops once nothing
// uses it, and the next batch starts it with this pace's threads; one on a graphics card runs on (it's sent less).
pub fn index_pace(low: bool) {
    INDEX_LOW.store(low, Ordering::Relaxed);
    let mut st = lock();
    if let Some(s) = st.servers[INDEX].as_mut().filter(|s| s.low != low && s.busy == 0 && !matches!(s.phase, Phase::Loading)) {
        if !index_gpu() {
            kill(s);
            st.servers[INDEX] = None;
            CHANGED.notify_all();
        }
    }
}

// The CPU time indexing's server has used (100 ns), for file search's "the PC is busy"
pub fn index_cpu() -> Option<u64> {
    let st = lock();
    let s = st.servers[INDEX].as_ref()?;
    let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetProcessTimes(HANDLE(s.child.as_raw_handle()), &mut c, &mut e, &mut k, &mut u) }.ok()?;
    let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    Some(t(k) + t(u))
}

// Stops the server if it runs this model (its files are about to go, or it was switched off). Err: it's loading for a
// request, or a request still uses it.
pub fn stop_model(model: &str) -> Result<(), String> {
    let mut st = lock();
    for slot in [CHAT, EMBED, INDEX, RERANK] {
        if let Some(s) = st.servers[slot].as_mut().filter(|s| s.model == model) {
            if s.busy > 0 || matches!(s.phase, Phase::Loading) {
                return Err("It's in use right now. Try again when it's done.".into());
            }
            crate::log(&format!("built-in: llama-server for {model} stopped (removed or off)"));
            kill(s);
            st.servers[slot] = None;
            CHANGED.notify_all();
        }
    }
    Ok(())
}

// Settings changed: every watcher looks at its idle time again (builtin.unload)
pub fn wake_all() {
    lock().servers.iter().flatten().for_each(|s| s.wake.set());
}

fn kill(s: &mut Server) {
    let _ = s.child.kill();
    let _ = s.child.wait();
}

// A job object that kills what's in it when Rondell's handle closes (Rondell exits or crashes); never closed before that
pub(crate) fn job() -> Option<HANDLE> {
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    let h = JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as _, size).ok()?;
        Some(job.0 as usize)
    });
    h.map(|h| HANDLE(h as _))
}

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("No free port: {e}"))?;
    l.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

// The reranker's threads: half the logical processors, at most 8
fn index_threads(cpus: usize) -> usize {
    (cpus / 2).clamp(1, 8)
}

// Indexing's threads on the CPU: one at the low pace (the PC is in use), else every physical core but one (it runs at
// idle priority with EcoQoS: anything else gets the CPU first)
fn index_cpu_threads(low: bool) -> usize {
    if low {
        return 1;
    }
    static CORES: OnceLock<usize> = OnceLock::new();
    let cores = *CORES.get_or_init(|| physical_cores().unwrap_or_else(|| std::thread::available_parallelism().map_or(2, |n| n.get()) / 2));
    cores.saturating_sub(1).max(1)
}

// The CPU's physical cores (GetLogicalProcessorInformationEx: one record per core, each its own size)
pub(crate) fn physical_cores() -> Option<usize> {
    let mut len = 0u32;
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len) };
    let mut buf = vec![0u8; len as usize];
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, Some(buf.as_mut_ptr().cast()), &mut len) }.ok()?;
    let (mut n, mut at) = (0, 0usize);
    // Each record: Relationship (4 bytes), Size (4 bytes), …
    while at + 8 <= len as usize {
        let size = u32::from_le_bytes(buf[at + 4..at + 8].try_into().ok()?) as usize;
        if size == 0 {
            break;
        }
        n += 1;
        at += size;
    }
    (n > 0).then_some(n)
}

// Only what Windows, the Vulkan loader and the graphics drivers read (kept_env): none of Rondell's other environment (API
// keys and other secrets, under any name) and none of llama.cpp's own settings, which could change where it listens,
// what it serves or which devices it sees
pub(crate) fn clean_env(cmd: &mut Command) {
    cmd.env_clear();
    for (name, value) in std::env::vars_os() {
        if kept_env(&name.to_string_lossy()) {
            cmd.env(name, value);
        }
    }
    // llama-server needs Microsoft's C++ runtime: the ZIP for RustyFiles brings its DLLs beside rondell.exe, for a PC
    // without them (tools/installer.ps1). Last in PATH: what Windows has goes first
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent).filter(|d| d.join("vcruntime140.dll").is_file()) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::env::split_paths(&path).chain(Some(dir.to_path_buf()));
        if let Ok(path) = std::env::join_paths(dirs) {
            cmd.env("PATH", path);
        }
    }
}

fn kept_env(name: &str) -> bool {
    const KEEP: [&str; 20] = [
        "SYSTEMROOT",
        "WINDIR",
        "SYSTEMDRIVE",
        "TEMP",
        "TMP",
        "PATH",
        "PATHEXT",
        "COMSPEC",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMW6432",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        // The Vulkan loader's choice of driver (a driver installed outside the registry)
        "VK_ICD_FILENAMES",
        "VK_DRIVER_FILES",
        "VK_ADD_DRIVER_FILES",
    ];
    KEEP.iter().any(|k| k.eq_ignore_ascii_case(name))
}

// The device in llama-server's --list-devices ("  Vulkan0: NVIDIA GeForce RTX 4060 (8188 MiB, 7200 MiB free)") that is
// the graphics card of this name, else the first one it lists (integrated graphics too): (device, its name)
fn vulkan_device(list: &str, gpu: &str) -> Option<(String, String)> {
    let devices: Vec<(String, String)> = list
        .lines()
        .filter_map(|l| {
            let (dev, rest) = l.trim().split_once(": ")?;
            let name = rest.rsplit_once(" (").map_or(rest, |(n, _)| n).trim();
            dev.starts_with("Vulkan").then(|| (dev.to_string(), name.to_string()))
        })
        .collect();
    devices.iter().find(|(_, n)| n.eq_ignore_ascii_case(gpu.trim())).or(devices.first()).cloned()
}

// llama-server's --list-devices; None: it didn't answer (a driver that hangs)
fn list_devices(exe: &Path) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--list-devices");
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    clean_env(&mut cmd);
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0).spawn().ok()?;
    let until = Instant::now() + Duration::from_secs(10);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut list = String::new();
    child.stdout.take()?.read_to_string(&mut list).ok()?;
    Some(list)
}

// Where the graphics card's self-test result is kept: next to the index
fn check_file() -> PathBuf {
    // A test's indexer embeds with the installed model too: never next to the real index
    if cfg!(test) {
        return std::env::temp_dir().join("rondell-test-gpu-check.json");
    }
    crate::paths::index_file().with_file_name("gpu-check.json")
}

// Indexing's graphics card once looked for this session (index_device), locked while it's looked for
static DEVICE: Mutex<Option<Option<Gpu>>> = Mutex::new(None);

// Indexing's graphics card, looked for once a session: llama-server's device for the card with the most memory of its
// own (Vulkan's order isn't DXGI's, so it's matched by name in the server's own list), else the first it lists. Used
// only when its self-test passed (super::gpu_check: the card's vectors match the CPU's and it's faster), whose result is
// kept (check_file) until the card, its driver, the runtime or the model changes. None: the CPU (no card, it failed
// the test, or it failed indexing's server). A stopped indexer's look isn't kept: the next one looks again.
fn index_device(spec: &Spec, cancel: Option<&CancelToken>) -> Option<Gpu> {
    if GPU_FAILED.load(Ordering::Relaxed) {
        return None;
    }
    let mut device = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = device.as_ref() {
        return d.clone();
    }
    let found = look_for_device(spec, cancel);
    if !cancel.is_some_and(CancelToken::is_cancelled) {
        *device = Some(found.clone());
    }
    found
}

fn look_for_device(spec: &Spec, cancel: Option<&CancelToken>) -> Option<Gpu> {
    let Some((dev, name)) = list_devices(&spec.exe).and_then(|list| vulkan_device(&list, &super::hardware().gpu)) else {
        crate::log("built-in: indexing runs on the CPU (no graphics card in llama-server's list)");
        return None;
    };
    let file_name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let key =
        format!("{name} | {} | {} | {} | {}", super::gpu_driver(&name), spec.exe.parent().map(file_name).unwrap_or_default(), spec.sha256, super::cpu_name());
    let file = check_file();
    let kept = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).filter(|v| v["key"] == key.as_str());
    let check = match kept {
        Some(v) => v,
        None => match super::gpu_check(spec, &dev, cancel) {
            Ok(mut v) => {
                v["key"] = key.into();
                let _ = std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")));
                let _ = std::fs::write(&file, v.to_string());
                crate::log(&format!("built-in: indexing's self-test on {name}: {v}"));
                v
            }
            // The CPU's side failed, or the indexer stopped: not kept, tried again
            Err(e) => {
                crate::log(&format!("built-in: indexing's self-test on {name} didn't run ({e}); indexing runs on the CPU"));
                return None;
            }
        },
    };
    let gpu = check["gpu"] == true;
    crate::log(&format!("built-in: indexing runs on {}", if gpu { name.as_str() } else { "the CPU (the graphics card's self-test)" }));
    gpu.then(|| Gpu { dev, no_f16: check["noF16"] == true })
}

// The reranker's device and its CPU's speed (ms per file, which decides how many files it gets there)
#[derive(Clone, Debug)]
pub struct RerankDev {
    pub gpu: Option<Gpu>,
    pub doc_ms: f64,
}

// Where the reranker's self-test result is kept: beside indexing's
fn rerank_check_file() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join("rondell-test-rerank-check.json");
    }
    crate::paths::index_file().with_file_name("rerank-check.json")
}

// The reranker's device, looked for once a session (locked while it's looked for)
static RERANK_DEVICE: Mutex<Option<RerankDev>> = Mutex::new(None);

// The reranker's device and speed as far as they're known: (on a graphics card, the CPU's ms per file); None: not yet
// (the first warm-up's self-test hasn't run, or runs now). Never waits.
pub fn rerank_known() -> Option<(bool, f64)> {
    let d = RERANK_DEVICE.try_lock().ok()?;
    let d = d.as_ref()?;
    Some((d.gpu.is_some() && !RERANK_GPU_FAILED.load(Ordering::Relaxed), d.doc_ms))
}

// As index_device, for the reranker: the card is used only when its self-test passed (super::rerank_check: the card's
// scores match the CPU's and it's faster), and the test also times the CPU; its result is kept (rerank_check_file)
// until the card, its driver, the runtime, the model or the CPU's threads change. Err: the test couldn't run (its CPU
// side failed); not kept, the next warm-up tries again.
fn rerank_device(spec: &Spec, cancel: Option<&CancelToken>) -> Result<RerankDev, String> {
    let mut device = RERANK_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    if device.is_none() {
        *device = Some(look_for_rerank_device(spec, cancel)?);
    }
    let mut d = device.clone().unwrap_or(RerankDev { gpu: None, doc_ms: 0.0 });
    if RERANK_GPU_FAILED.load(Ordering::Relaxed) {
        d.gpu = None;
    }
    Ok(d)
}

fn look_for_rerank_device(spec: &Spec, cancel: Option<&CancelToken>) -> Result<RerankDev, String> {
    let card = list_devices(&spec.exe).and_then(|list| vulkan_device(&list, &super::hardware().gpu));
    let file_name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let threads = index_threads(std::thread::available_parallelism().map_or(1, |n| n.get()));
    let (name, driver) = card.as_ref().map_or((String::new(), String::new()), |(_, n)| (n.clone(), super::gpu_driver(n)));
    let key =
        format!("{name} | {driver} | {} | {} | {} | {threads} threads", spec.exe.parent().map(file_name).unwrap_or_default(), spec.sha256, super::cpu_name());
    let file = rerank_check_file();
    let kept = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).filter(|v| v["key"] == key.as_str());
    let check = match kept {
        Some(v) => v,
        None => {
            let mut v = super::rerank_check(spec, card.as_ref().map(|(dev, _)| dev.as_str()), cancel)?;
            v["key"] = key.into();
            let _ = std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")));
            let _ = std::fs::write(&file, v.to_string());
            crate::log(&format!("built-in: the reranker's self-test: {v}"));
            v
        }
    };
    let gpu = card.filter(|_| check["gpu"] == true).map(|(dev, _)| Gpu { dev, no_f16: check["noF16"] == true });
    crate::log(&format!("built-in: the reranker runs on {}", if gpu.is_some() { name.as_str() } else { "the CPU" }));
    Ok(RerankDev { gpu, doc_ms: check["cpuDocMs"].as_f64().unwrap_or(0.0) })
}

fn start(spec: &Spec, slot: usize, gen: u64, device: Option<&Gpu>) -> Result<Server, String> {
    let port = free_port()?;
    let key = random_hex(24)?;
    let index = slot == INDEX;
    let wake = Arc::new(
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map(Handle).map_err(|e| format!("The model server didn't start: {}", e.message()))?,
    );
    let mut child = spawn(spec, slot, port, &key, device)?;
    let vision = spec.mmproj.is_some();
    crate::log(&format!(
        "built-in: llama-server started for {}{} (port {port})",
        spec.model,
        if vision {
            " with vision"
        } else if index {
            " for indexing"
        } else {
            ""
        }
    ));
    let (model, pid, gpu, woken) = (spec.model.clone(), child.id(), device.is_some(), wake.clone());
    let watching = spawn_job("built-in server", move || watch(gen, slot, port, pid, &model, gpu, &woken));
    if !watching {
        let _ = child.kill();
        let _ = child.wait();
        return Err("The model server didn't start".into());
    }
    let low = index && device.is_none() && INDEX_LOW.load(Ordering::Relaxed);
    Ok(Server {
        gen,
        child,
        model: spec.model.clone(),
        vision,
        port,
        key,
        phase: Phase::Loading,
        busy: 0,
        last: Instant::now(),
        standby: false,
        yields: Vec::new(),
        low,
        wake,
    })
}

// llama-server for spec, in the job, running, as the server of its slot; indexing's and the reranker's: device: on that
// card, else the CPU
fn spawn(spec: &Spec, slot: usize, port: u16, key: &str, device: Option<&Gpu>) -> Result<Child, String> {
    let index = slot == INDEX;
    let job = job().ok_or(concat!("The model server can't be tied to ", brand::app_name!(), " (job object)"))?;
    let mut cmd = Command::new(&spec.exe);
    // No web page may read its answers (its default lets any origin): only Rondell talks to it, and sends no Origin
    cmd.args(["--host", "127.0.0.1", "--port", &port.to_string(), "--cors-origins", "https://rondell.invalid", "--jinja", "--no-webui", "-m"]).arg(&spec.gguf);
    if let Some(mm) = &spec.mmproj {
        cmd.arg("--mmproj").arg(mm);
    }
    cmd.args(&spec.args);
    // No prompt cache: llama.cpp copies each idle slot's state into RAM (up to 8 GB) for a later request that starts the
    // same. An embedding never does, and its upkeep grew with every request (indexing 50,000 files: from 800 down to 70
    // a second); a chat model's copies are ~150 MB each (Qwen3.5 2B), and without them its slots keep their own state, so
    // a follow-up turn was as fast (0.30 s against 0.31 s) and a ring's check faster (0.06 s against 0.10 s)
    cmd.args(["--cache-ram", "0"]);
    // No polling for work (llama.cpp's default spins its threads at 50): as fast on a graphics card, and a chat
    // answer's CPU time ~10 % lower
    cmd.args(["--poll", "0"]);
    // Indexing: every layer on the graphics card, or the CPU only
    if index {
        let threads = index_cpu_threads(device.is_none() && INDEX_LOW.load(Ordering::Relaxed)).to_string();
        cmd.args(["-t", &threads, "-tb", &threads]).args(INDEX_ARGS).args(["-ub", if device.is_some() { "4096" } else { "512" }]);
        match device {
            Some(g) => cmd.args(["--device", &g.dev, "-ngl", "all"]),
            None => cmd.args(["--device", "none"]),
        };
    }
    // The reranker: at normal priority (a search waits for it; below normal took 4 s with the CPU busy), with indexing's threads; on the CPU a 1024-token ubatch
    if slot == RERANK {
        let threads = index_threads(std::thread::available_parallelism().map_or(1, |n| n.get())).to_string();
        cmd.args(["-t", &threads, "-tb", &threads]).args(RERANK_ARGS).args(["-ub", if device.is_some() { "4096" } else { "1024" }]);
        match device {
            Some(g) => cmd.args(["--device", &g.dev, "-ngl", "all"]),
            None => cmd.args(["--device", "none"]),
        };
    }
    if let Some(dir) = spec.exe.parent() {
        cmd.current_dir(dir);
    }
    clean_env(&mut cmd);
    cmd.env("LLAMA_API_KEY", key);
    // A card whose vectors were wrong with fp16 (ggml-vulkan's own switch)
    if device.is_some_and(|g| g.no_f16) {
        cmd.env("GGML_VK_DISABLE_F16", "1");
    }
    // Indexing's at idle priority (it runs only when nothing else wants the CPU)
    let priority = if index { IDLE_PRIORITY_CLASS.0 } else { 0 };
    // Suspended until it's in the job, so it never runs outside it
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0 | CREATE_SUSPENDED.0 | priority);
    let mut child = cmd.spawn().map_err(|e| format!("The model server didn't start: {e}"))?;
    let process = HANDLE(child.as_raw_handle());
    if index && device.is_none() {
        // EcoQoS on the CPU: Windows runs it on efficient cores at a low clock (Windows 11; a no-op before). Not on a
        // graphics card: there the CPU's part (tokens, the card's commands) is what it waits for, and EcoQoS made it
        // ~20 % slower for a few % of one core
        let eco = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        };
        let size = std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32;
        let _ = unsafe { SetProcessInformation(process, ProcessPowerThrottling, &eco as *const _ as _, size) };
    }
    tie(job, &mut child)?;
    Ok(child)
}

// A child started suspended goes into the job, then runs, so it never runs outside it; one that can't is ended
pub(crate) fn tie(job: HANDLE, child: &mut Child) -> Result<(), String> {
    let tied = unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) };
    let runs = tied.map_err(|e| format!("The model server can't be tied to {}: {}", brand::NAME, e.message())).and_then(|_| resume(child.id()));
    if runs.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    runs
}

// Indexing's or the reranker's kind of server for the card's self-test: not shared, ended when dropped
pub struct Probe {
    child: Child,
    pub base: String,
    pub key: String,
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// Started on this card (None: the CPU) and loaded, at its server's priorities
pub fn probe(spec: &Spec, device: Option<&Gpu>, cancel: Option<&CancelToken>) -> Result<Probe, String> {
    let (port, key) = (free_port()?, random_hex(24)?);
    let child = spawn(spec, spec.slot(), port, &key, device)?;
    let mut p = Probe { child, base: format!("http://127.0.0.1:{port}/v1"), key };
    let health = format!("http://127.0.0.1:{port}/health");
    let until = Instant::now() + LOAD_LIMIT;
    loop {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(http::Error::Cancelled.to_string());
        }
        if let Ok(Some(code)) = p.child.try_wait() {
            return Err(format!("it stopped while loading ({})", code.code().map_or("killed".to_string(), |c| format!("code {c}"))));
        }
        let req = http::Request {
            timeouts: http::Timeouts { resolve: 1000, connect: 1000, send: 1000, receive: 2000 },
            deadline: Some(Instant::now() + Duration::from_secs(3)),
            ..http::Request::new("GET", &health)
        };
        if http::send(&req, None).is_ok_and(|r| r.status == 200) {
            // Only our child may listen there: another program would get the key
            if listeners(port) != [p.child.id()] {
                return Err("another program answered on its port".into());
            }
            if device.is_some() && spec.index {
                gpu_idle(&p.child);
            }
            return Ok(p);
        }
        if Instant::now() >= until {
            return Err(format!("it didn't load in {} minutes", LOAD_LIMIT.as_secs() / 60));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

// A process started suspended: its threads run (std's spawn keeps no handle to its first thread)
pub(crate) fn resume(pid: u32) -> Result<(), String> {
    let mut resumed = 0;
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).map_err(|e| format!("The model server didn't start: {}", e.message()))?;
        let mut t = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut more = Thread32First(snap, &mut t).is_ok();
        while more {
            if t.th32OwnerProcessID == pid {
                if let Ok(h) = OpenThread(THREAD_SUSPEND_RESUME, false, t.th32ThreadID) {
                    if ResumeThread(h) != u32::MAX {
                        resumed += 1;
                    }
                    let _ = CloseHandle(h);
                }
            }
            more = Thread32Next(snap, &mut t).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    if resumed == 0 {
        return Err("The model server didn't start (it couldn't be resumed)".into());
    }
    Ok(())
}

// The processes a connection to 127.0.0.1 on this TCP port can reach, from Windows' IPv4 and IPv6 tables (reached)
pub fn listeners(port: u16) -> Vec<u32> {
    let (v4, v6) = (tcp_listeners(2), tcp_listeners(23));
    unsafe {
        let v4 = match v4.first() {
            Some(&n) => std::slice::from_raw_parts((*(v4.as_ptr() as *const MIB_TCPTABLE_OWNER_PID)).table.as_ptr(), n as usize),
            None => &[],
        };
        let v6 = match v6.first() {
            Some(&n) => std::slice::from_raw_parts((*(v6.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID)).table.as_ptr(), n as usize),
            None => &[],
        };
        let v4: Vec<_> = v4.iter().map(|r: &MIB_TCPROW_OWNER_PID| (u16::from_be(r.dwLocalPort as u16), r.dwOwningPid)).collect();
        let v6: Vec<_> = v6.iter().map(|r: &MIB_TCP6ROW_OWNER_PID| (r.ucLocalAddr, u16::from_be(r.dwLocalPort as u16), r.dwOwningPid)).collect();
        reached(port, &v4, &v6)
    }
}

// One family's TCP listener table (af: 2 IPv4, 23 IPv6), its row count first; empty when it can't be read
fn tcp_listeners(af: u32) -> Vec<u32> {
    unsafe {
        let mut size = 0u32;
        GetExtendedTcpTable(None, &mut size, false, af, TCP_TABLE_OWNER_PID_LISTENER, 0);
        // u32s: the table's alignment; room for listeners that appear meanwhile
        let mut buf = vec![0u32; (size as usize + 4096) / 4];
        let mut size = (buf.len() * 4) as u32;
        if GetExtendedTcpTable(Some(buf.as_mut_ptr() as _), &mut size, false, af, TCP_TABLE_OWNER_PID_LISTENER, 0) != 0 {
            return Vec::new();
        }
        buf
    }
}

// Who 127.0.0.1:port reaches: IPv4 listeners on the port (any address), and IPv6 ones on :: (a dual-stack socket takes
// IPv4 connections too; the table can't tell it from an IPv6-only one) or ::ffff:127.0.0.1. v4: (port, pid); v6:
// (address, port, pid)
fn reached(port: u16, v4: &[(u16, u32)], v6: &[([u8; 16], u16, u32)]) -> Vec<u32> {
    let reaches = |a: &[u8; 16]| [std::net::Ipv6Addr::UNSPECIFIED, std::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped()].contains(&(*a).into());
    let v6 = v6.iter().filter(|r| r.1 == port && reaches(&r.0)).map(|r| r.2);
    v4.iter().filter(|r| r.0 == port).map(|r| r.1).chain(v6).collect()
}

// One server's life: loaded (/health answers 200; it needs no key, and only our child may be listening on its port:
// another program there would get the key and the prompts), then watched for a crash and for being idle
fn watch(gen: u64, slot: usize, port: u16, pid: u32, model: &str, gpu: bool, wake: &Handle) {
    let started = Instant::now();
    let health = format!("http://127.0.0.1:{port}/health");
    loop {
        let now = exited(&mut lock(), gen, slot);
        match now {
            None => return,
            Some(Some(code)) => {
                crate::log(&format!("built-in: llama-server for {model} exited while loading ({code})"));
                off_gpu(slot, gpu);
                set_failed(gen, slot, format!("The model server stopped while loading {model} ({code})"));
                return;
            }
            Some(None) => {}
        }
        let req = http::Request {
            timeouts: http::Timeouts { resolve: 1000, connect: 1000, send: 1000, receive: 2000 },
            deadline: Some(Instant::now() + Duration::from_secs(3)),
            ..http::Request::new("GET", &health)
        };
        if http::send(&req, None).is_ok_and(|r| r.status == 200) {
            let owners = listeners(port);
            if owners.is_empty() || owners.iter().any(|p| *p != pid) {
                let mut st = lock();
                if let Some(s) = st.servers[slot].as_mut().filter(|s| s.gen == gen) {
                    kill(s);
                }
                drop(st);
                crate::log(&format!("built-in: another program listens on port {port}; llama-server for {model} stopped"));
                set_failed(gen, slot, "Another program answered on the model server's port. Try again.".into());
                return;
            }
            let mut st = lock();
            let Some(s) = st.servers[slot].as_mut().filter(|s| s.gen == gen) else { return };
            s.phase = Phase::Ready;
            s.last = Instant::now();
            if slot == INDEX && gpu {
                gpu_idle(&s.child);
            }
            CHANGED.notify_all();
            crate::log(&format!("built-in: {model} ready in {:.1} s", started.elapsed().as_secs_f64()));
            break;
        }
        if started.elapsed() >= LOAD_LIMIT {
            let mut st = lock();
            if let Some(s) = st.servers[slot].as_mut().filter(|s| s.gen == gen) {
                kill(s);
            }
            drop(st);
            crate::log(&format!("built-in: {model} didn't load in {} s", LOAD_LIMIT.as_secs()));
            off_gpu(slot, gpu);
            set_failed(gen, slot, format!("{model} didn't load in {} minutes", LOAD_LIMIT.as_secs() / 60));
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    monitor(gen, slot, pid, model, gpu, wake);
}

// How this generation is doing; None: it was replaced or stopped (its watcher ends)
fn exited(st: &mut State, gen: u64, slot: usize) -> Option<Option<String>> {
    let s = st.servers[slot].as_mut().filter(|s| s.gen == gen)?;
    Some(match s.child.try_wait() {
        Ok(Some(code)) => Some(code.code().map_or("killed".to_string(), |c| format!("code {c}"))),
        _ => None,
    })
}

// A loaded server watched for a crash and for being idle, asleep until its process ends, wake is set (the last lease
// went, settings changed) or its idle time is up
fn monitor(gen: u64, slot: usize, pid: u32, model: &str, gpu: bool, wake: &Handle) {
    // The Child in STATE keeps its own handle open, so the pid isn't another process's yet. None: woken each second instead
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok().map(Handle);
    loop {
        let settings = crate::store::snapshot();
        let mut st = lock();
        match exited(&mut st, gen, slot) {
            None => return,
            // A crash: gone, so the next request starts it again
            Some(Some(code)) => {
                crate::log(&format!("built-in: llama-server for {model} exited ({code}); the next request starts it again"));
                off_gpu(slot, gpu);
                st.servers[slot] = None;
                CHANGED.notify_all();
                return;
            }
            Some(None) => {}
        }
        let mut ms = INFINITE;
        if let Some(s) = st.servers[slot].as_mut().filter(|s| s.gen == gen && s.busy == 0) {
            let idle = idle_after(slot, s.standby, &settings);
            match idle.checked_sub(s.last.elapsed()).filter(|left| !left.is_zero()) {
                // Rounded up: woken before it's due it would only look again
                Some(left) => ms = left.as_millis() as u32 + 1,
                None => {
                    kill(s);
                    st.servers[slot] = None;
                    CHANGED.notify_all();
                    crate::log(&format!("built-in: llama-server for {model} stopped after {} idle minutes", idle.as_secs() / 60));
                    return;
                }
            }
        }
        drop(st);
        let _ = match &process {
            Some(p) => unsafe { WaitForMultipleObjects(&[p.0, wake.0], false, ms) },
            None => unsafe { WaitForMultipleObjects(&[wake.0], false, ms.min(1000)) },
        };
    }
}

// How long a slot's server runs on without a request. Looked at on each wake: a request clears standby, and a chat
// server then keeps its idle time for follow-ups; a change of builtin.unload reaches running servers at once (wake_all)
fn idle_after(slot: usize, standby: bool, settings: &serde_json::Value) -> Duration {
    let (chat, embed) = idle_chat_embed(settings["builtin"]["unload"].as_str().unwrap_or(""));
    match slot {
        EMBED => embed,
        INDEX => IDLE_INDEX,
        RERANK => IDLE_RERANK,
        _ if standby => IDLE_STANDBY,
        _ => chat,
    }
}

// The card runs indexing's work after everyone else's (the desktop, a game, a video). Once it's loaded: before it has
// used the card there's nothing to set (STATUS_INVALID_PARAMETER)
fn gpu_idle(child: &Child) {
    let st = unsafe { D3DKMTSetProcessSchedulingPriorityClass(HANDLE(child.as_raw_handle()), D3DKMT_SCHEDULINGPRIORITYCLASS_IDLE) };
    if st.is_err() {
        crate::log(&format!("built-in: indexing's server keeps the card's normal priority ({:#x})", st.0));
    }
}

// Indexing's (or the reranker's) server failed on the graphics card: the next one runs on the CPU
fn off_gpu(slot: usize, gpu: bool) {
    let (failed, what) = if slot == RERANK { (&RERANK_GPU_FAILED, "the reranker") } else { (&GPU_FAILED, "indexing") };
    if gpu && !failed.swap(true, Ordering::Relaxed) {
        crate::log(&format!("built-in: {what} moves to the CPU (its server failed on the graphics card)"));
    }
}

fn set_failed(gen: u64, slot: usize, why: String) {
    let mut st = lock();
    if let Some(s) = st.servers[slot].as_mut().filter(|s| s.gen == gen) {
        s.phase = Phase::Failed(why);
    }
    CHANGED.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    // llama-server gets only Windows' and the Vulkan loader's variables, never a key or llama.cpp's own settings
    #[test]
    fn server_env_is_an_allowlist() {
        assert!(["SystemRoot", "windir", "TEMP", "TMP", "Path", "LOCALAPPDATA", "VK_DRIVER_FILES"].iter().all(|n| kept_env(n)));
        assert!(![
            "OPENAI_API_KEY",
            "GH_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "DATABASE_URL",
            "PASSWORD",
            "LLAMA_ARG_HOST",
            "GGML_VK_VISIBLE_DEVICES",
            "VK_LAYER_PATH"
        ]
        .iter()
        .any(|n| kept_env(n)));
        let mut cmd = Command::new("x");
        clean_env(&mut cmd);
        assert!(cmd.get_envs().all(|(n, v)| v.is_some() && kept_env(&n.to_string_lossy())));
        assert!(cmd.get_envs().any(|(n, _)| n.eq_ignore_ascii_case("SystemRoot")), "Windows needs it to start a process");
    }

    // Who listens on a port: what the watcher checks before it trusts /health
    #[test]
    fn a_port_and_its_listener() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(listeners(port), [std::process::id()]);
        drop(l);
        assert!(listeners(port).is_empty());
    }

    // Binds on every address, so Windows Firewall asks: run by hand (`listeners_127_0_0_1_reaches` covers the rule)
    #[test]
    #[ignore]
    fn a_dual_stack_listener() {
        let l = std::net::TcpListener::bind("[::]:0").unwrap();
        assert_eq!(listeners(l.local_addr().unwrap().port()), [std::process::id()], "IPv6 on every address");
    }

    // 127.0.0.1 reaches any IPv4 listener on the port, and an IPv6 one on :: (dual-stack) or ::ffff:127.0.0.1; not ::1
    #[test]
    fn listeners_127_0_0_1_reaches() {
        let v6 = |a: &str, port: u16, pid: u32| (a.parse::<std::net::Ipv6Addr>().unwrap().octets(), port, pid);
        let rows6 = [v6("::", 1234, 7), v6("::1", 1234, 8), v6("::ffff:127.0.0.1", 1234, 9), v6("::", 80, 10), v6("fe80::1", 1234, 11)];
        assert_eq!(reached(1234, &[(1234, 5), (80, 6)], &rows6), [5, 7, 9]);
        assert!(reached(1234, &[], &[v6("::1", 1234, 8)]).is_empty());
    }

    // The tests that look at or change the chat slot, one at a time
    static CHAT_SLOT: Mutex<()> = Mutex::new(());

    // A translation's lease is only ever on a ready server: none for a model that doesn't run, and asking starts nothing
    #[test]
    fn a_ready_lease_starts_nothing() {
        let _slot = CHAT_SLOT.lock().unwrap_or_else(|e| e.into_inner());
        let before = running();
        assert!(lease_ready("rondell-test-not-a-model", None).is_none());
        assert_eq!(running(), before, "nothing started or replaced");
    }

    // A title's (or routing's) lease never makes a request for another model wait: acquire cancels its token, its
    // request closes, the lease goes and the slot is the request's (here a runtime that isn't there: it fails at once)
    #[test]
    fn rondells_own_jobs_give_way() {
        let _slot = CHAT_SLOT.lock().unwrap_or_else(|e| e.into_inner());
        let saved = lock().servers[CHAT].take();
        let child = Command::new("cmd")
            .args(["/c", "exit"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .unwrap();
        let gen = u64::MAX - 1;
        lock().servers[CHAT] = Some(Server {
            gen,
            child,
            model: "rondell-test-small".into(),
            vision: false,
            port: 9,
            key: "k".into(),
            phase: Phase::Ready,
            busy: 0,
            last: Instant::now(),
            standby: false,
            yields: Vec::new(),
            low: false,
            wake: event(),
        });
        let title = CancelToken::new();
        let lease = lease_ready("rondell-test-small", Some(&title)).expect("loaded");
        let held = title.clone();
        let job = std::thread::spawn(move || {
            // The title's request: it ends when its token is cancelled
            held.sleep(Duration::from_secs(10));
            drop(lease);
        });
        let spec = Spec {
            model: "rondell-test-other".into(),
            name: "Other".into(),
            exe: std::env::temp_dir().join("rondell-test-no-llama-server.exe"),
            gguf: PathBuf::new(),
            sha256: String::new(),
            mmproj: None,
            args: Vec::new(),
            embed: false,
            index: false,
            rerank: false,
        };
        let t0 = Instant::now();
        let got = acquire(&spec, None, Instant::now() + Duration::from_secs(5), &mut || {});
        job.join().unwrap();
        assert!(title.is_cancelled(), "the title gave way");
        assert!(got.as_ref().err().is_some_and(|e| e.starts_with("The model server didn't start")), "the slot went to the request: {:?}", got.err());
        assert!(t0.elapsed() < Duration::from_secs(3), "without waiting for the title: {:?}", t0.elapsed());
        lock().servers[CHAT] = saved;
    }

    fn event() -> Arc<Handle> {
        Arc::new(Handle(unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.unwrap()))
    }

    // The tests that put a watched server in the reranker's slot, one at a time
    static RERANK_SLOT: Mutex<()> = Mutex::new(());

    // A loaded "server" (ping, ~30 s) in the reranker's slot with its watcher: its process, to see it end, and the
    // watcher's thread
    fn watched(busy: u32, last: Instant) -> (Handle, std::thread::JoinHandle<()>) {
        let child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .unwrap();
        let (gen, pid, wake) = (u64::MAX - 3, child.id(), event());
        let process = Handle(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.unwrap());
        lock().servers[RERANK] = Some(Server {
            gen,
            child,
            model: "rondell-test-rerank".into(),
            vision: false,
            port: 9,
            key: "k".into(),
            phase: Phase::Ready,
            busy,
            last,
            standby: false,
            yields: Vec::new(),
            low: false,
            wake: wake.clone(),
        });
        (process, std::thread::spawn(move || monitor(gen, RERANK, pid, "rondell-test-rerank", false, &wake)))
    }

    // Whether the slot empties within this long
    fn cleared_within(limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while Instant::now() < until {
            if lock().servers[RERANK].is_none() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        lock().servers[RERANK].is_none()
    }

    fn ended(process: &Handle) -> bool {
        let woke = unsafe { windows::Win32::System::Threading::WaitForSingleObject(process.0, 2000) };
        woke == windows::Win32::Foundation::WAIT_OBJECT_0
    }

    // The watcher sleeps until the idle time is up, then stops the server
    #[test]
    fn an_idle_server_stops_on_time() {
        let _slot = RERANK_SLOT.lock().unwrap_or_else(|e| e.into_inner());
        let saved = lock().servers[RERANK].take();
        let (process, watcher) = watched(0, Instant::now() - (IDLE_RERANK - Duration::from_millis(1000)));
        assert!(!cleared_within(Duration::from_millis(400)), "not before its idle time");
        assert!(cleared_within(Duration::from_millis(1500)), "stopped at its idle time");
        assert!(ended(&process), "its process killed");
        watcher.join().unwrap();
        lock().servers[RERANK] = saved;
    }

    // A server a request holds never stops as idle; the lease's end wakes its watcher, which stops it at once when its
    // idle time is long past
    #[test]
    fn a_busy_server_waits_for_its_lease() {
        let _slot = RERANK_SLOT.lock().unwrap_or_else(|e| e.into_inner());
        let saved = lock().servers[RERANK].take();
        let (process, watcher) = watched(1, Instant::now() - IDLE_RERANK - Duration::from_secs(1));
        assert!(!cleared_within(Duration::from_millis(500)), "running while it's leased");
        drop(Lease { base: String::new(), key: String::new(), gen: u64::MAX - 3, slot: RERANK, touch: false, yields: None });
        assert!(cleared_within(Duration::from_secs(2)), "stopped once the lease went");
        assert!(ended(&process), "its process killed");
        watcher.join().unwrap();
        lock().servers[RERANK] = saved;
    }

    // A crash is noticed at once, even while a request holds the server: the slot is free for the next request
    #[test]
    fn a_crash_clears_the_slot() {
        let _slot = RERANK_SLOT.lock().unwrap_or_else(|e| e.into_inner());
        let saved = lock().servers[RERANK].take();
        let (_process, watcher) = watched(1, Instant::now());
        assert!(!cleared_within(Duration::from_millis(100)), "running");
        lock().servers[RERANK].as_mut().unwrap().child.kill().unwrap();
        assert!(cleared_within(Duration::from_secs(2)), "its slot cleared");
        watcher.join().unwrap();
        lock().servers[RERANK] = saved;
    }

    // A standby chat server and the reranker go 3 minutes after a burst of searches; a chat server a request used keeps
    // 10 for follow-ups, the embedding model its hour (rings' full guess), indexing its 2 minutes. Free memory
    // (builtin.unload) changes only the chat and embedding times
    #[test]
    fn idle_times() {
        let none = serde_json::json!({});
        let secs = |slot, standby| idle_after(slot, standby, &none).as_secs();
        assert_eq!([secs(CHAT, true), secs(RERANK, false), secs(RERANK, true)], [180, 180, 180]);
        assert_eq!(secs(CHAT, false), 600);
        assert_eq!([secs(EMBED, false), secs(INDEX, false)], [3600, 120]);
        let at = |u: &str| -> Vec<u64> {
            let s = serde_json::json!({"builtin": {"unload": u}});
            [(CHAT, false), (EMBED, false), (INDEX, false), (RERANK, false), (CHAT, true)]
                .iter()
                .map(|&(slot, sb)| idle_after(slot, sb, &s).as_secs())
                .collect()
        };
        assert_eq!(at("soon"), [120, 600, 120, 180, 180]);
        assert_eq!(at("normal"), [600, 3600, 120, 180, 180]);
        assert_eq!(at("late"), [1800, 10800, 120, 180, 180]);
    }

    // A server never outlives Rondell: the test runs itself again as "Rondell", which starts the embedding model's server
    // in the job, and kills that (taskkill /F, as a crash): its server goes with it. Needs the installed runtime and e5
    // file in %LOCALAPPDATA%\Rondell and starts a real llama-server: not in the normal run.
    #[test]
    #[ignore]
    fn servers_die_with_rondell() {
        use std::io::BufRead;
        use windows::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
        };
        if std::env::var_os("RONDELL_TEST_AS_RONDELL").is_some() {
            let cat = super::super::load().unwrap();
            let m = cat.models.iter().find(|m| m.role == super::super::EMBED_ROLE).unwrap();
            let file = m.files.iter().find(|f| f.kind == "model").unwrap();
            // The installed ones: a test's own paths::local_dir is a new folder in %TEMP%
            let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Rondell");
            let spec = Spec {
                model: m.id.clone(),
                name: m.name.clone(),
                exe: local.join("runtime").join(&cat.runtime.tag).join("llama-server.exe"),
                gguf: local.join("models").join(&file.name),
                sha256: String::new(),
                mmproj: None,
                args: m.args.clone(),
                embed: true,
                index: false,
                rerank: false,
            };
            let p = probe(&spec, None, None).unwrap();
            println!("llama-pid {}", p.child.id());
            std::thread::sleep(Duration::from_secs(120));
            return;
        }
        let mut rondell = Command::new(std::env::current_exe().unwrap())
            .args(["core::builtin::server::tests::servers_die_with_rondell", "--exact", "--ignored", "--nocapture"])
            .env("RONDELL_TEST_AS_RONDELL", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = std::io::BufReader::new(rondell.stdout.take().unwrap());
        let pid: u32 =
            out.lines().map_while(Result::ok).find_map(|l| l.strip_prefix("llama-pid ").and_then(|p| p.trim().parse().ok())).expect("its server loaded");
        let llama = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.unwrap();
        assert_ne!(unsafe { WaitForSingleObject(llama, 0) }, WAIT_OBJECT_0, "it runs");
        assert!(Command::new("taskkill").args(["/F", "/PID", &rondell.id().to_string()]).stdout(Stdio::null()).status().unwrap().success());
        let _ = rondell.wait();
        assert_eq!(unsafe { WaitForSingleObject(llama, 5000) }, WAIT_OBJECT_0, "its server went with it");
        let _ = unsafe { CloseHandle(llama) };
    }

    #[test]
    fn indexing_threads_and_device() {
        assert_eq!([1, 2, 4, 8, 20, 64].map(index_threads), [1, 1, 2, 4, 8, 8]);
        let list = "Available devices:\r\n  Vulkan0: AMD Radeon(TM) Graphics (512 MiB, 400 MiB free)\r\n  Vulkan1: NVIDIA GeForce RTX 4060 (8188 MiB, 7200 MiB free)\r\n";
        let dev = |list: &str, gpu: &str| vulkan_device(list, gpu).map(|(d, _)| d);
        assert_eq!(dev(list, "NVIDIA GeForce RTX 4060 ").as_deref(), Some("Vulkan1"), "by name, not by order");
        assert_eq!(
            vulkan_device(list, "NVIDIA GeForce RTX 4070"),
            Some(("Vulkan0".into(), "AMD Radeon(TM) Graphics".into())),
            "else the first: integrated graphics too"
        );
        assert_eq!(dev(list, ""), Some("Vulkan0".into()));
        assert_eq!(dev("", "NVIDIA GeForce RTX 4060"), None);
    }
}
