// An ai step whose model makes something instead of writing: which way a model goes (Route, from the model's id), the
// call per way and the reply's outputs. Only the ai arm calls run: model::request never does, so the builder and titles
// can't generate. Wire shapes: each parse takes aliases, as some were built from the docs.
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use serde_json::{json, Value};

use super::{
    model::{self, Built, Output, Reply},
    text::{uri_encode, WS},
};
use crate::{
    core::{
        provider::{self, file_part, Endpoint},
        screen, send, spawn_job, CancelToken, CoreMsg,
    },
    http, pure, qsguard,
    settings::b64_encode,
};

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Chat,
    OaiImages,
    OaiSpeech,
    GemImage,
    GemSpeech,
    GemOmni,
    Refused(&'static str), // the status pill's text; no request goes
}

impl Route {
    pub fn generates(&self) -> bool {
        !matches!(self, Route::Chat | Route::Refused(_))
    }

    // What the editor's Gives lists beside the answer (steps.js aiMade, N33: tests/fixtures/generate/gives.json)
    pub fn outs(&self) -> &'static [&'static str] {
        match self {
            Route::Chat | Route::Refused(_) => &[],
            Route::GemOmni => &["video"],
            Route::OaiSpeech | Route::GemSpeech => &["audio"],
            _ => &["picture"],
        }
    }

    // The whole call, retries included
    pub fn deadline(&self) -> Duration {
        Duration::from_secs(match self {
            Route::GemOmni => 15 * 60,
            Route::OaiSpeech | Route::GemSpeech => 180,
            _ => 300,
        })
    }

    // As Try it's lines say it: "Would paste a picture"
    pub fn what(&self) -> &'static str {
        match self {
            Route::GemOmni => "a video",
            Route::OaiSpeech | Route::GemSpeech => "a sound",
            _ => "a picture",
        }
    }

    fn provider(&self) -> &'static str {
        match self {
            Route::OaiImages | Route::OaiSpeech => "openai",
            _ => "google",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Makes {
    pub route: Route,
    pub takes_images: bool,
}

const NO_USE: &str = concat!("That model doesn't write or make anything ", crate::brand::app_name!(), " can use");
const NO_SORA: &str = "OpenAI removed Sora from its API";
const NO_VEO: &str = "Google shut down Veo in the Gemini API";
const NO_IMAGEN: &str = "Google shut down Imagen";

// By the id's last path segment: OpenAI's and Gemini's lists say nothing of what a model makes. Any other provider writes
pub fn id_route(provider: &str, model: &str) -> Route {
    let id = model.to_ascii_lowercase();
    let last = id.rsplit('/').next().unwrap_or("");
    let starts = |p: &str| last.starts_with(p);
    let openai_image = starts("gpt-image-") || starts("chatgpt-image-");
    let google_image = last.contains("-image") || last.contains("nano-banana");
    let openai_tts = starts("tts-") || (starts("gpt-") && last.contains("-tts"));
    let google_tts = last.contains("-tts");
    match provider {
        "openai" if openai_image => Route::OaiImages,
        "openai" if openai_tts => Route::OaiSpeech,
        "openai" if starts("sora-") => Route::Refused(NO_SORA),
        "google" if google_image => Route::GemImage,
        "google" if google_tts => Route::GemSpeech,
        "google" if starts("gemini-omni-") => Route::GemOmni,
        "google" if starts("veo-") => Route::Refused(NO_VEO),
        "google" if starts("imagen-") => Route::Refused(NO_IMAGEN),
        _ => Route::Chat,
    }
}

pub fn makes(provider: &str, model: &str) -> Makes {
    let route = id_route(provider, model);
    let takes_images = matches!(route, Route::OaiImages | Route::GemImage | Route::GemOmni);
    Makes { route, takes_images }
}

// A test's server (as jev::ASK_URL); no test without one touches the network
#[cfg(test)]
thread_local! {
    pub static BASE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

// A provider's base, or in a test its server
fn base_or(base: &str) -> String {
    #[cfg(test)]
    if let Some(b) = BASE.with(|b| b.borrow().clone()) {
        return b;
    }
    base.to_string()
}

// Settings' modelMakes {id, models: [{id, provider, model}]}, on a worker, so the page holds no second copy of the rule: per
// preset id what it makes, whether it takes pictures, and why it can't be used
pub fn models_reply(req: &Value) -> Value {
    let mut all = serde_json::Map::new();
    for m in req["models"].as_array().into_iter().flatten() {
        let Some(id) = m["id"].as_str() else { continue };
        let found = makes(provider::provider_of(m), m["model"].as_str().unwrap_or(""));
        let mut one = json!({"outs": found.route.outs(), "takes": found.takes_images});
        if let Route::Refused(why) = found.route {
            one["problem"] = why.into();
        }
        all.insert(id.to_string(), one);
    }
    json!({"op": "modelMakes", "id": req["id"], "makes": all})
}

// --- The call ---

// A sync reply's most: a 4K PNG is about 20 MB of base64
const BODY_MAX: usize = 64 << 20;
// A 500 after generation may already be billed
const RETRY: &[u16] = &[429, 503, 529];

// A picture that goes with the prompt: its type and base64
pub struct Input {
    pub mime: String,
    pub data: String,
}

// The attached files, then the Screenshots (N42: from memory, only into this request's body)
pub fn inputs(files: &[PathBuf], shots: &[&[u8]]) -> Result<Vec<Input>, String> {
    let mut all = Vec::new();
    for path in files {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let bytes = std::fs::read(path).map_err(|_| format!("{name} couldn't be read"))?;
        all.push(Input { mime: provider::file_type(path).1, data: b64_encode(&bytes).ok_or_else(|| format!("{name} couldn't be read"))? });
    }
    for jpeg in shots {
        all.push(Input { mime: "image/jpeg".into(), data: b64_encode(jpeg).ok_or("The screenshot couldn't be sent")? });
    }
    Ok(all)
}

// No route has a separate system field
pub fn prompt_of(instruction: &str, message: &str) -> String {
    [instruction, message].iter().map(|t| t.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n")
}

// Both ai paths ask this before a paid call: no prompt at all, or an instruction alone over an empty {selection}, is a call
// on nothing. With an instruction, a Screenshot or a file is something to send.
pub fn nothing_to_send(instruction: &str, message: &str, files: &[PathBuf], shots: usize) -> bool {
    prompt_of(instruction, message).is_empty() || (message.trim_matches(WS).is_empty() && files.is_empty() && shots == 0)
}

fn json_call(url: String, auth: (&str, String), body: Value) -> Built {
    Built { url, headers: vec![(auth.0.to_string(), auth.1), ("content-type".into(), "application/json".into())], body: body.to_string() }
}

fn bearer(ep: &Endpoint) -> (&'static str, String) {
    ("Authorization", format!("Bearer {}", ep.key))
}

fn openai_base() -> String {
    base_or("https://api.openai.com/v1")
}

fn google_base() -> String {
    base_or("https://generativelanguage.googleapis.com/v1beta")
}

// N3, N38: nothing here logs the prompt or what came back
fn built(route: &Route, ep: &Endpoint, model: &str, prompt: &str, inputs: &[Input]) -> Option<Built> {
    match route {
        Route::OaiSpeech => {
            let body = json!({"model": model, "input": prompt, "voice": "alloy", "response_format": "mp3"});
            Some(json_call(format!("{}/audio/speech", openai_base()), bearer(ep), body))
        }
        Route::GemSpeech => {
            let speech = json!({"voiceConfig": {"prebuiltVoiceConfig": {"voiceName": "Kore"}}});
            let body = json!({"contents": [{"role": "user", "parts": [{"text": prompt}]}], "generationConfig": {"responseModalities": ["AUDIO"], "speechConfig": speech}});
            Some(json_call(format!("{}/models/{}:generateContent", google_base(), uri_encode(model)), ("x-goog-api-key", ep.key.clone()), body))
        }
        Route::GemOmni => {
            let mut input = vec![json!({"type": "text", "text": prompt})];
            input.extend(inputs.iter().map(|i| json!({"type": "image", "data": i.data, "mime_type": i.mime})));
            let body = json!({"model": model, "input": input, "response_format": {"type": "video", "delivery": "uri"}});
            Some(json_call(format!("{}/interactions", google_base()), ("x-goog-api-key", ep.key.clone()), body))
        }
        Route::OaiImages => {
            let base = openai_base();
            let mut body = json!({"model": model, "prompt": prompt});
            if inputs.is_empty() {
                return Some(json_call(format!("{base}/images/generations"), bearer(ep), body));
            }
            body["images"] = inputs.iter().map(|i| json!({"image_url": format!("data:{};base64,{}", i.mime, i.data)})).collect();
            Some(json_call(format!("{base}/images/edits"), bearer(ep), body))
        }
        Route::GemImage => {
            let mut parts: Vec<Value> = inputs.iter().map(|i| file_part("google", "image", &i.mime, "", "", &i.data)).collect();
            parts.push(json!({"text": prompt}));
            let body = json!({"contents": [{"role": "user", "parts": parts}], "generationConfig": {"responseModalities": ["IMAGE"]}});
            let url = format!("{}/models/{}:generateContent", google_base(), uri_encode(model));
            Some(json_call(url, ("x-goog-api-key", ep.key.clone()), body))
        }
        Route::Chat | Route::Refused(_) => None,
    }
}

// A failed generation's time in the status pill: long enough to read a sentence, and it may name what to change
pub const ERROR_MS: u64 = 8000;
const HUD_MAX: usize = 200;

// What the status pill says of a failure: the whole first line (it wraps), not `error`'s first 40 characters
pub fn said(reply: &Reply) -> String {
    let line = reply.detail.lines().next().filter(|l| !l.trim().is_empty()).unwrap_or(&reply.error);
    line.chars().take(HUD_MAX).collect()
}

pub fn run(makes: &Makes, ep: &Endpoint, model: &str, prompt: &str, inputs: &[Input], deadline: Instant, cancel: Option<&CancelToken>) -> Reply {
    if let Some(why) = ep.missing() {
        return Reply { error: why.into(), detail: why.into(), ..Default::default() };
    }
    let Some(call) = built(&makes.route, ep, model, prompt, inputs) else { return Reply::fail(NO_USE) };
    let provider = makes.route.provider();
    let res = match model::send_raw(&call, provider, deadline, cancel, BODY_MAX, RETRY) {
        Ok(r) => r,
        Err(r) => return r,
    };
    if !res.ok() {
        return model::read(provider, res.status, &res.text());
    }
    if makes.route == Route::OaiSpeech {
        return speech_reply(res);
    }
    let v: Value = serde_json::from_slice(&res.body).unwrap_or_default();
    match makes.route {
        Route::GemImage => gemini_reply(&v, NO_PICTURE),
        Route::GemSpeech => sounds_of(gemini_reply(&v, NO_SOUND)),
        Route::GemOmni => omni_reply(&v, ep, deadline, cancel),
        _ => images_reply(&v, deadline, cancel),
    }
}

// --- Sound ---

const NO_SOUND: &str = "No sound came back";
const NO_VIDEO: &str = "No video came back";

// Audio as it plays: headerless PCM gets a WAV header (the type's rate=, else the 24 kHz mono 16-bit the providers name)
fn sound(bytes: Vec<u8>, said: &str) -> Option<Output> {
    let low = said.to_ascii_lowercase();
    let mime = low.split(';').next().unwrap_or("").trim();
    if bytes.starts_with(b"RIFF") {
        return made(bytes, Some("audio/wav"));
    }
    if matches!(mime, "audio/pcm" | "audio/l16") && !bytes.is_empty() {
        let rate = low.split(';').find_map(|p| p.trim().strip_prefix("rate=")?.parse().ok()).unwrap_or(24_000);
        return made(pure::wav_of(&bytes, rate, 1, 16), Some("audio/wav"));
    }
    made(bytes, Some(mime).filter(|m| *m != "application/octet-stream"))
}

fn speech_reply(res: http::Response) -> Reply {
    let said = res.header("content-type").unwrap_or("").to_string();
    if said.contains("json") {
        return serde_json::from_slice::<Value>(&res.body).ok().as_ref().and_then(error_in).unwrap_or_else(|| Reply::fail(NO_SOUND));
    }
    match sound(res.body, &said) {
        Some(o) => Reply { outputs: vec![o], ..Default::default() },
        None => Reply::fail(NO_SOUND),
    }
}

fn sounds_of(reply: Reply) -> Reply {
    let outputs = reply.outputs.into_iter().filter_map(|o| sound(o.bytes, &o.mime)).collect();
    Reply { outputs, ..reply }
}

// --- Video: a file to wait for, then a download. Addresses are built from the base and an id checked here, never taken from
// a reply ---

// Past this, or on a write error, a download stops
const FILE_MAX: u64 = 1 << 30;
const POLL_FAILS: u32 = 3;

#[cfg(test)]
thread_local! {
    pub static FILE_MOST: std::cell::Cell<u64> = const { std::cell::Cell::new(FILE_MAX) };
}

fn file_max() -> u64 {
    #[cfg(test)]
    return FILE_MOST.with(|m| m.get());
    #[cfg(not(test))]
    FILE_MAX
}

// A video can be ready in under a minute
fn poll_gap(since: Duration) -> Duration {
    Duration::from_secs(if since < Duration::from_secs(120) { 15 } else { 30 })
}

fn headers_of(list: &[(String, String)]) -> Vec<(&str, &str)> {
    list.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect()
}

fn timed_out(from: Instant) -> Reply {
    Reply { error: "Timed out".into(), detail: format!("Timed out after {} s", from.elapsed().as_secs()), ..Default::default() }
}

// The file's `state`. Ok: done. One it doesn't know keeps waiting to the deadline. All on the run's worker (N2); Cancel
// closes the request or wakes the sleep at once.
fn poll(url: &str, headers: &[(String, String)], deadline: Instant, cancel: Option<&CancelToken>) -> Result<(), Reply> {
    let never = CancelToken::new();
    let token = cancel.unwrap_or(&never);
    let head = headers_of(headers);
    let (from, mut fails) = (Instant::now(), 0);
    loop {
        let req = http::Request { headers: &head, deadline: Some(deadline), cancel: Some(token), ..http::Request::new("GET", url) };
        let failed = match http::send(&req, None) {
            Err(http::Error::Cancelled) => return Err(Reply::fail(http::Error::Cancelled.to_string())),
            Err(http::Error::Deadline) => return Err(timed_out(from)),
            Err(e) => Some(e.to_string()),
            Ok(res) if res.ok() => {
                let v: Value = serde_json::from_slice(&res.body).unwrap_or_default();
                match v["state"].as_str().unwrap_or("") {
                    "ACTIVE" => return Ok(()),
                    "FAILED" => return Err(error_in(&v).unwrap_or_else(|| Reply::fail(NO_VIDEO))),
                    _ => None,
                }
            }
            Ok(res) if res.status >= 500 || res.status == 429 => Some(format!("HTTP {}", res.status)),
            Ok(res) => return Err(model::read("google", res.status, &res.text())),
        };
        fails = if failed.is_some() { fails + 1 } else { 0 };
        if fails > POLL_FAILS {
            return Err(Reply::fail(failed.unwrap_or_default()));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(timed_out(from));
        }
        let gap = if cfg!(test) { Duration::from_millis(20) } else { poll_gap(from.elapsed()) };
        if !token.sleep(gap.min(left)) {
            return Err(Reply::fail(http::Error::Cancelled.to_string()));
        }
    }
}

fn secure_url(url: &str) -> bool {
    url.starts_with("https://") || (cfg!(test) && url.starts_with("http://127.0.0.1"))
}

fn same_origin(a: &str, b: &str) -> bool {
    match (pure::split_url(a), pure::split_url(b)) {
        (Some(a), Some(b)) => a.secure == b.secure && a.port == b.port && a.host.eq_ignore_ascii_case(b.host),
        _ => false,
    }
}

// A redirect's Location against the address that gave it: absolute, or a path on the same origin
fn redirected(location: &str, from: &str) -> Option<String> {
    if location.starts_with("https://") || location.starts_with("http://") {
        return Some(location.to_string());
    }
    let u = pure::split_url(from)?;
    location.starts_with('/').then(|| format!("{}://{}:{}{location}", if u.secure { "https" } else { "http" }, u.host, u.port))
}

// A .part file is gone unless it became the file, also on a panic or Cancel
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

enum Fetched {
    Whole { said: String, written: u64, head: Vec<u8> },
    Redirect(String),
    Again(String), // worth another try, from the start
    Refused(u16),
}

// One GET into `part`. The child token is the sink's way to end the request (past FILE_MAX, a write error); the run's Cancel
// reaches it too. http::send never follows a redirect (T1).
fn fetch_to(url: &str, headers: &[(String, String)], part: &Path, deadline: Instant, cancel: Option<&CancelToken>) -> Result<Fetched, String> {
    let stop = CancelToken::new();
    let hook = cancel.map(|c| {
        let child = stop.clone();
        (c, c.on_cancel(move || child.cancel()))
    });
    // on_cancel runs nothing on a token already cancelled
    if matches!(hook, Some((_, None))) {
        stop.cancel();
    }
    let mut file = std::fs::File::create(part).map_err(|_| "The download couldn't be kept")?;
    let (mut written, mut head, mut over, mut broke) = (0u64, Vec::new(), false, false);
    let names = headers_of(headers);
    let req = http::Request { headers: &names, deadline: Some(deadline), cancel: Some(&stop), ..http::Request::new("GET", url) };
    let res = http::send_to(&req, &mut |_, b| {
        written += b.len() as u64;
        if head.len() < 16 {
            head.extend_from_slice(&b[..b.len().min(16)]);
        }
        over = written > file_max();
        broke = !over && file.write_all(b).is_err();
        if over || broke {
            stop.cancel();
        }
    });
    drop(file);
    if let Some((c, Some(id))) = hook {
        c.remove(id);
    }
    if over {
        return Err("The download is too large".into());
    }
    if broke {
        return Err("The download couldn't be kept".into());
    }
    let res = match res {
        Ok(res) => res,
        Err(http::Error::Cancelled) => return Err(http::Error::Cancelled.to_string()),
        Err(http::Error::Deadline) => return Err("Timed out".into()),
        Err(_) if written > 0 => return Ok(Fetched::Again(CUT_SHORT.into())),
        Err(e) => return Ok(Fetched::Again(e.to_string())),
    };
    if res.ok() {
        if res.header("content-length").and_then(|l| l.trim().parse::<u64>().ok()).is_some_and(|l| l > written) {
            return Ok(Fetched::Again(CUT_SHORT.into()));
        }
        return Ok(Fetched::Whole { said: res.header("content-type").unwrap_or("").to_string(), written, head });
    }
    if (300..400).contains(&res.status) {
        let to = res.header("location").and_then(|l| redirected(l.trim(), url)).ok_or("The download's link went nowhere")?;
        return Ok(Fetched::Redirect(to));
    }
    if res.status >= 500 || res.status == 429 {
        return Ok(Fetched::Again(format!("HTTP {}", res.status)));
    }
    Ok(Fetched::Refused(res.status))
}

const CUT_SHORT: &str = "The download was cut short";
const REDIRECTS: u32 = 3;
// What a failed GET waits, in seconds, before it goes again from the start: what it fetches is already paid for
const DOWNLOAD_WAITS: [u64; 3] = [2, 5, 10];

// Streams a file to `<path>.part` and names it only once it's whole. Redirects are followed by hand, https only, at most
// REDIRECTS: the headers (the key) stay on the first origin and never come back once it's left (N84).
fn download(url: String, headers: &[(String, String)], or_mime: &str, deadline: Instant, cancel: Option<&CancelToken>) -> Result<Output, String> {
    let part = Part(made_dir().join(format!("{}.part", made_name("bin"))));
    let first = url.clone();
    let never = CancelToken::new();
    let token = cancel.unwrap_or(&never);
    let (mut url, mut hops, mut fails) = (url, 0, 0);
    let mut keyed = true;
    loop {
        if !secure_url(&url) {
            return Err("The download's link isn't a secure one".into());
        }
        keyed &= same_origin(&url, &first);
        let sent: &[(String, String)] = if keyed { headers } else { &[] };
        match fetch_to(&url, sent, &part.0, deadline, cancel)? {
            Fetched::Refused(401 | 403) if !keyed => return Err("The download needs a key that link can't take".into()),
            Fetched::Refused(status) => return Err(format!("HTTP {status}")),
            Fetched::Redirect(to) => {
                hops += 1;
                if hops > REDIRECTS {
                    return Err("The download's link went round too many times".into());
                }
                url = to;
            }
            Fetched::Again(why) => {
                let Some(wait) = DOWNLOAD_WAITS.get(fails) else { return Err(why) };
                fails += 1;
                let gap = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(*wait) };
                if !token.sleep(gap.min(deadline.saturating_duration_since(Instant::now()))) {
                    return Err(http::Error::Cancelled.to_string());
                }
            }
            Fetched::Whole { said, written, head } => {
                if written == 0 {
                    return Err(if or_mime.starts_with("image/") { NO_PICTURE } else { NO_VIDEO }.into());
                }
                let said = said.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
                let kind = sniff(&head);
                let mime = if ext_of(&said) != "bin" {
                    said.as_str()
                } else if !kind.is_empty() {
                    kind
                } else {
                    or_mime
                };
                let path = made_dir().join(made_name(ext_of(mime)));
                std::fs::rename(&part.0, &path).map_err(|_| "The download couldn't be kept")?;
                return Ok(Output { mime: mime.to_string(), bytes: Vec::new(), file: Some(MadeFile::temp(path)) });
            }
        }
    }
}

fn downloaded(got: Result<Output, String>) -> Reply {
    match got {
        Ok(o) => Reply { outputs: vec![o], ..Default::default() },
        Err(e) => Reply::fail(e),
    }
}

// A file's id on its way into our address: any URL-safe path segment, as its shape isn't documented and refusing a real one
// loses a paid video
fn file_id_ok(id: &str) -> bool {
    !id.is_empty() && id != "." && !id.contains("..") && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

// A file's id in a Files API uri (.../files/ID:download?alt=media)
fn file_id(uri: &str) -> Option<&str> {
    let tail = uri.split("/files/").nth(1)?;
    Some(tail.split([':', '?', '/']).next()?).filter(|id| file_id_ok(id))
}

// Omni answers in the POST itself: the video inline, or a file to wait for. The docs put the key in the download's query:
// here it stays in a header (N84)
fn omni_reply(v: &Value, ep: &Endpoint, deadline: Instant, cancel: Option<&CancelToken>) -> Reply {
    if let Some(e) = error_in(v) {
        return e;
    }
    let items: Vec<&Value> = v["steps"].as_array().into_iter().flatten().flat_map(|s| s["content"].as_array().into_iter().flatten()).collect();
    let Some(video) = items.iter().find(|i| i["type"] == "video") else { return Reply::fail(NO_VIDEO) };
    if let Some(data) = first_of(video, &DATA_KEYS) {
        let outputs: Vec<Output> = qsguard::base64_decode(data).and_then(|b| made(b, first_of(video, &MIME_KEYS).or(Some("video/mp4")))).into_iter().collect();
        return if outputs.is_empty() { Reply::fail(NO_VIDEO) } else { Reply { outputs, ..Default::default() } };
    }
    let Some(id) = first_of(video, &["uri", "url"]).and_then(file_id) else { return Reply::fail(NO_VIDEO) };
    let base = google_base();
    let auth = [("x-goog-api-key".to_string(), ep.key.clone())];
    if let Err(r) = poll(&format!("{base}/files/{id}"), &auth, deadline, cancel) {
        return r;
    }
    downloaded(download(format!("{base}/files/{id}:download?alt=media"), &auth, "video/mp4", deadline, cancel))
}

// --- Replies ---

// The first of these keys that holds some text
fn first_of<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v[*k].as_str()).filter(|s| !s.is_empty())
}

const DATA_KEYS: [&str; 3] = ["b64_json", "b64", "data"];
const MIME_KEYS: [&str; 4] = ["media_type", "mime_type", "mimeType", "mime"];

fn url_of(v: &Value) -> Option<&str> {
    v["url"].as_str().or(v["image_url"]["url"].as_str()).or(v["image_url"].as_str())
}

// Magic numbers, for a reply that doesn't say its type; "" unknown
pub fn sniff(b: &[u8]) -> &'static str {
    match b {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', ..] => "audio/wav",
        [b'I', b'D', b'3', ..] => "audio/mpeg",
        [0xFF, x, ..] if x & 0xE0 == 0xE0 => "audio/mpeg",
        [b'O', b'g', b'g', b'S', ..] => "audio/ogg",
        [b'f', b'L', b'a', b'C', ..] => "audio/flac",
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => "video/mp4",
        [0x1A, 0x45, 0xDF, 0xA3, ..] => "video/webm",
        _ => "",
    }
}

fn data_url(url: &str) -> Option<(&str, Vec<u8>)> {
    let (head, data) = url.strip_prefix("data:")?.split_once(',')?;
    Some((head.strip_suffix(";base64")?, qsguard::base64_decode(data)?))
}

// Bytes with the type the reply says, else their magic number's
fn made(bytes: Vec<u8>, said: Option<&str>) -> Option<Output> {
    (!bytes.is_empty()).then(|| Output { mime: said.filter(|m| !m.is_empty()).unwrap_or_else(|| sniff(&bytes)).to_ascii_lowercase(), bytes, file: None })
}

// One output: base64 under any of its keys, a data: URL, or a link. Ok(None): nothing in it
fn output_of(item: &Value, said: Option<&str>, deadline: Instant, cancel: Option<&CancelToken>) -> Result<Option<Output>, String> {
    let said = first_of(item, &MIME_KEYS).or(said);
    if let Some(b64) = first_of(item, &DATA_KEYS) {
        return Ok(qsguard::base64_decode(b64).and_then(|b| made(b, said)));
    }
    let Some(url) = url_of(item) else { return Ok(None) };
    if url.starts_with("data:") {
        return Ok(data_url(url).and_then(|(mime, b)| made(b, said.or(Some(mime)))));
    }
    // With no key: a model's reply names the address
    download(url.to_string(), &[], said.unwrap_or("image/png"), deadline, cancel).map(Some)
}

// A 200 can still carry an error
fn error_in(v: &Value) -> Option<Reply> {
    v["error"]["message"].as_str().or(v["error"].as_str()).map(Reply::fail)
}

fn no_picture() -> Reply {
    Reply::fail(NO_PICTURE)
}

// OpenAI's Image API: data[], and the type once, as output_format
fn images_reply(v: &Value, deadline: Instant, cancel: Option<&CancelToken>) -> Reply {
    if let Some(e) = error_in(v) {
        return e;
    }
    let said = v["output_format"].as_str().map(|f| format!("image/{f}"));
    let mut outputs = Vec::new();
    for item in v["data"].as_array().into_iter().flatten() {
        match output_of(item, said.as_deref(), deadline, cancel) {
            Ok(Some(o)) => outputs.push(o),
            Ok(None) => {}
            Err(e) => return Reply::fail(e),
        }
    }
    if outputs.is_empty() {
        return no_picture();
    }
    Reply { outputs, ..Default::default() }
}

const REFUSALS: [&str; 10] = [
    "IMAGE_SAFETY",
    "IMAGE_PROHIBITED_CONTENT",
    "IMAGE_RECITATION",
    "IMAGE_OTHER",
    "NO_IMAGE",
    "SAFETY",
    "PROHIBITED_CONTENT",
    "BLOCKLIST",
    "SPII",
    "RECITATION",
];

// generateContent: the parts that aren't thoughts, as model::read takes its text. none: what nothing at all says
fn gemini_reply(v: &Value, none: &str) -> Reply {
    if let Some(e) = error_in(v) {
        return e;
    }
    let cand = &v["candidates"][0];
    let (mut text, mut outputs) = (String::new(), Vec::new());
    for part in cand["content"]["parts"].as_array().into_iter().flatten().filter(|p| !crate::store::truthy(&p["thought"])) {
        text.push_str(part["text"].as_str().unwrap_or(""));
        let data = if part["inlineData"].is_object() { &part["inlineData"] } else { &part["inline_data"] };
        outputs.extend(first_of(data, &DATA_KEYS).and_then(qsguard::base64_decode).and_then(|b| made(b, first_of(data, &MIME_KEYS))));
    }
    let text = text.trim().to_string();
    if !outputs.is_empty() {
        return Reply { text, outputs, ..Default::default() };
    }
    let refused = cand["finishReason"].as_str().is_some_and(|r| REFUSALS.contains(&r)) || v["promptFeedback"]["blockReason"].is_string();
    if refused {
        return Reply { error: "Refused".into(), detail: "Refused".into(), ..Default::default() };
    }
    if text.is_empty() {
        return Reply::fail(none);
    }
    Reply { text, ..Default::default() }
}

// A made file's extension: from this list only, so a reply's type can't make a runnable name
pub fn ext_of(mime: &str) -> &'static str {
    match mime.split(';').next().unwrap_or("").trim() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/ogg" => "ogg",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/aac" => "aac",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "m4a",
        _ => "bin",
    }
}

// A picture takes a Screenshot's place for the steps after it; anything else is a file (WIC can't read an SVG)
pub fn is_picture(mime: &str) -> bool {
    mime.starts_with("image/") && ext_of(mime) != "svg"
}

// --- A made file ---

static MADE_N: AtomicU64 = AtomicU64::new(1);

// A test's own folder, so it can see what's left in it
#[cfg(test)]
thread_local! {
    pub static MADE_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn made_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(d) = MADE_DIR.with(|d| d.borrow().clone()) {
        return d;
    }
    std::env::temp_dir()
}

fn made_name(ext: &str) -> String {
    format!("{}{}-{}.{ext}", crate::brand::MADE_PREFIX, std::process::id(), MADE_N.fetch_add(1, Ordering::Relaxed))
}

// A file on disk that a run holds: gone when its last holder is, unless something outside needs it. Its path never reaches a
// template or a model.
#[derive(Debug)]
pub struct MadeFile {
    pub path: PathBuf,
    keep: AtomicBool,
}

impl MadeFile {
    fn temp(path: PathBuf) -> Arc<Self> {
        Arc::new(MadeFile { path, keep: AtomicBool::new(false) })
    }

    // One that outlives the run: a page's .files
    pub fn kept(path: PathBuf) -> Arc<Self> {
        Arc::new(MadeFile { path, keep: AtomicBool::new(true) })
    }

    pub fn write(bytes: &[u8], mime: &str) -> Result<Arc<Self>, String> {
        let path = made_dir().join(made_name(ext_of(mime)));
        match std::fs::write(&path, bytes) {
            Ok(()) => Ok(Self::temp(path)),
            Err(_) => {
                let _ = std::fs::remove_file(&path);
                Err("What it made couldn't be kept".into())
            }
        }
    }

    // A clipboard names it now (Paste, Copy): sweep_made takes it in the end
    pub fn keep(&self) {
        self.keep.store(true, Ordering::Relaxed);
    }
}

impl PartialEq for MadeFile {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

impl Drop for MadeFile {
    fn drop(&mut self) {
        if !self.keep.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

// At startup and hourly (main.rs): what a crash or a clipboard left. Another copy's may be a live run's for an hour (one call
// ends within 15 min), and a clipboard still naming a file of ours gets a day
pub fn sweep_made() {
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for e in dir.flatten() {
        let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|age| made_stale(&e.file_name().to_string_lossy(), std::process::id(), age)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// Exactly `Rondell.made-<pid>-<n>.<ext>`, a .part too, past its time
fn made_stale(name: &str, own: u32, age: Duration) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let Some((pid, rest)) = name.strip_prefix(crate::brand::MADE_PREFIX).and_then(|r| r.split_once('-')) else { return false };
    let Some((n, _)) = rest.split_once('.') else { return false };
    if !digits(pid) || !digits(n) {
        return false;
    }
    age > Duration::from_secs(24 * 3600) || (age > Duration::from_secs(3600) && pid.parse::<u32>().is_ok_and(|p| p != own))
}

const NO_PICTURE: &str = "No picture came back";

// A made picture as a PNG at its own size. Model output: its header is checked before anything is decoded whole
pub fn png_of(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let (w, h) = screen::picture_size(&bytes).ok_or(NO_PICTURE)?;
    if !pure::pixels_fit(w, h) {
        return Err("The picture is too large".into());
    }
    let kind = sniff(&bytes);
    if !whole(&bytes, kind) {
        return Err(NO_PICTURE.into());
    }
    if kind == "image/png" {
        Ok(bytes)
    } else {
        screen::to_png(&bytes).map_err(|_| NO_PICTURE.into())
    }
}

// WIC decodes a picture cut short without complaint, its missing rows blank: a PNG's chunks must reach IEND, a JPEG's end
// mark must be near its end (entropy data can't hold one; a thumbnail's is far earlier)
fn whole(b: &[u8], kind: &str) -> bool {
    match kind {
        "image/png" => png_whole(b),
        "image/jpeg" => b[b.len().saturating_sub(1024)..].windows(2).any(|w| w == [0xFF, 0xD9]),
        _ => true,
    }
}

fn png_whole(b: &[u8]) -> bool {
    let mut at = 8;
    while let Some(head) = b.get(at..at + 8) {
        let end = (at + 12).saturating_add(u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize);
        if end > b.len() {
            return false;
        }
        if &head[4..8] == b"IEND" {
            return true;
        }
        at = end;
    }
    false
}

// What a made picture becomes for the steps after it (Exec::take_made): its PNG and the JPEG a Screenshot has
pub fn picture_datum(bytes: Vec<u8>) -> Result<(Vec<u8>, Vec<u8>), String> {
    let png = png_of(bytes)?;
    let (w, h) = screen::picture_size(&png).ok_or(NO_PICTURE)?;
    // too narrow to send on: no JPEG, as a thin Screenshot has none
    let jpeg = if pure::shot_size(w, h).is_some() { screen::fit_picture(&png).map_err(|_| NO_PICTURE)? } else { Vec::new() };
    Ok((png, jpeg))
}

// An output with a picture's type as that datum. A downloaded one is read in when it fits and reads as a picture; Ok(None):
// it stays a file, as it's paid for
pub fn picture_of(o: &Output) -> Result<Option<(Vec<u8>, Vec<u8>)>, String> {
    let Some(file) = o.file.as_ref().filter(|_| o.bytes.is_empty()) else { return picture_datum(o.bytes.clone()).map(Some) };
    let fits = std::fs::metadata(&file.path).is_ok_and(|m| m.len() <= BODY_MAX as u64);
    Ok(fits.then(|| std::fs::read(&file.path).ok()).flatten().and_then(|b| picture_datum(b).ok()))
}

// --- The status pill ---

pub const TICK: Duration = Duration::from_secs(15);

// `tick`: the App shows it only while the status pill is free or still this pill's (pure::tick_shows)
fn tick_command(pill: &Value, label: &str, secs: u64) -> Value {
    json!({"cmd": "hud", "text": super::busy_elapsed(label, secs), "ms": 1100, "pill": pill, "tick": true})
}

// A busy pill hides 60 s after its last text and these calls take minutes: its time, every TICK, until dropped. The gate
// keeps a last tick from coming after the run's end cleared the pill.
pub struct Ticker {
    stop: CancelToken,
    gate: Arc<Mutex<()>>,
}

impl Ticker {
    pub fn start(pill: Value, label: String) -> Self {
        let (stop, gate) = (CancelToken::new(), Arc::new(Mutex::new(())));
        let (stopped, held) = (stop.clone(), gate.clone());
        let from = Instant::now();
        spawn_job("busy ticker", move || {
            while stopped.sleep(TICK) {
                let _gate = held.lock().unwrap_or_else(|e| e.into_inner());
                if stopped.is_cancelled() {
                    break;
                }
                send(CoreMsg::Command(tick_command(&pill, &label, from.elapsed().as_secs())));
            }
        });
        Ticker { stop, gate }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        let _gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        self.stop.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::engine::tests::{fake_server, raw_server};

    fn fixture(name: &str) -> Value {
        serde_json::from_str(&std::fs::read_to_string(format!("{}/tests/fixtures/generate/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap()
    }

    fn ep() -> Endpoint {
        Endpoint { key: "SECRETKEY".into(), ..Default::default() }
    }

    fn at_base<T>(port: u16, f: impl FnOnce() -> T) -> T {
        BASE.with(|b| *b.borrow_mut() = Some(format!("http://127.0.0.1:{port}/v1")));
        let out = f();
        BASE.with(|b| *b.borrow_mut() = None);
        out
    }

    fn call(route: Route, inputs: &[Input], replies: Vec<(u16, String)>) -> (Reply, Vec<String>) {
        let (port, server) = fake_server(replies);
        let makes = Makes { route, takes_images: true };
        let r = at_base(port, || run(&makes, &ep(), "m/x", "Draw", inputs, Instant::now() + Duration::from_secs(20), None));
        (r, server.join().unwrap())
    }

    fn sent_body(seen: &str) -> Value {
        serde_json::from_str(seen.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    fn jpeg_in() -> Vec<Input> {
        vec![Input { mime: "image/jpeg".into(), data: "QQ==".into() }, Input { mime: "image/jpeg".into(), data: "Qg==".into() }]
    }

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    #[test]
    fn id_patterns() {
        let name = |r: Route| format!("{r:?}").split('(').next().unwrap().to_string();
        for case in fixture("id-routes.json").as_array().unwrap() {
            let (provider, model) = (case["provider"].as_str().unwrap(), case["model"].as_str().unwrap());
            assert_eq!(name(id_route(provider, model)), case["route"], "{provider} {model}");
        }
        let takes = |provider: &str, model: &str| makes(provider, model).takes_images;
        assert!(takes("openai", "gpt-image-2.5-sunburst") && takes("google", "gemini-omni-1.1-flash"));
        assert!(!takes("google", "gemini-3.8-flash-tts") && !takes("openai", "gpt-5"));
        assert!(Route::OaiImages.generates() && !Route::Chat.generates() && !Route::Refused("x").generates());
        assert_eq!(id_route("openai", "sora-2"), Route::Refused(NO_SORA));
    }

    // What each kind of model makes, as the editor's Gives read it (N33); engine/mod.rs holds the keys to what a step gives
    #[test]
    fn model_makes_reply_is_the_fixture() {
        let cases = fixture("gives.json");
        let cases = cases.as_array().unwrap();
        let models: Vec<Value> =
            cases.iter().enumerate().map(|(i, c)| json!({"id": format!("m{i}"), "provider": c["provider"], "model": c["model"]})).collect();
        let reply = models_reply(&json!({"id": 5, "models": models}));
        assert_eq!((&reply["op"], &reply["id"]), (&json!("modelMakes"), &json!(5)));
        for (i, c) in cases.iter().enumerate() {
            let one = &reply["makes"][format!("m{i}")];
            assert_eq!(one["outs"], c["outs"], "{}", c["model"]);
            assert_eq!(one["problem"], c["problem"], "{}", c["model"]);
        }
        assert_eq!(reply["makes"]["m0"]["takes"], true);
        assert_eq!(reply["makes"]["m2"]["takes"], false);
    }

    #[test]
    fn a_tick_says_whose_it_is() {
        let c = tick_command(&json!("p1"), "Gen Edit", 80);
        assert_eq!(c, json!({"cmd": "hud", "text": "Gen Edit 1:20...", "ms": 1100, "pill": "p1", "tick": true}));
    }

    #[test]
    fn images_parse_tolerantly() {
        let long = || Instant::now() + Duration::from_secs(10);
        let read = |v: Value| images_reply(&v, long(), None);
        let r = read(fixture("oai-images.reconstructed.json"));
        assert_eq!(r.outputs, vec![Output { mime: "image/png".into(), bytes: PNG.to_vec(), file: None }]);
        let b64 = "iVBORw0KGgo=";
        for item in [
            json!({"b64": b64}),
            json!({"data": b64, "mime_type": "image/png"}),
            json!({"b64_json": b64, "mimeType": "IMAGE/PNG"}),
            json!({"url": format!("data:image/png;base64,{b64}")}),
            json!({"image_url": {"url": format!("data:image/png;base64,{b64}")}}),
            json!({"image_url": format!("data:image/png;base64,{b64}")}),
        ] {
            assert_eq!(read(json!({"data": [item]})).outputs, vec![Output { mime: "image/png".into(), bytes: PNG.to_vec(), file: None }], "{item}");
        }
        // A link: fetched with no key; a plain http one never
        let (port, server) = fake_server(vec![(200, "GIF8abc".into())]);
        let r = read(json!({"data": [{"url": format!("http://127.0.0.1:{port}/made.gif")}]}));
        assert_eq!(r.outputs[0].mime, "image/gif", "no type said: its magic number");
        assert_eq!(std::fs::read(&r.outputs[0].file.as_ref().unwrap().path).unwrap(), b"GIF8abc");
        assert!(!server.join().unwrap()[0].to_ascii_lowercase().contains("authorization"));
        assert_eq!(read(json!({"data": [{"url": "http://example.test/x.png"}]})).detail, "The download's link isn't a secure one");
        let (port, server) = fake_server(vec![(200, String::new())]);
        assert_eq!(read(json!({"data": [{"url": format!("http://127.0.0.1:{port}/empty.png")}]})).detail, "No picture came back");
        server.join().unwrap();
        assert_eq!(read(json!({"error": {"message": "Blocked by policy"}})).detail, "Blocked by policy", "a 200 with an error");
        assert_eq!(read(json!({"error": "Nope"})).detail, "Nope");
        for empty in [json!({}), json!({"data": []}), json!({"data": [{"b64_json": ""}]}), json!({"data": [{"b64_json": "@@@"}]})] {
            assert_eq!(read(empty.clone()).detail, "No picture came back", "{empty}");
        }
    }

    // A long refusal is said whole, not its first 40 characters
    #[test]
    fn a_refusal_is_said_whole() {
        let long = "The model can't take this picture because it is larger than the size it accepts today";
        let (r, _) = call(Route::OaiImages, &[], vec![(400, json!({"error": {"message": format!("{long}\nDetails")}}).to_string())]);
        assert_eq!(said(&r), long);
        assert_eq!(said(&Reply::fail("Short")), "Short");
        assert_eq!(said(&Reply { error: "Only this".into(), ..Default::default() }), "Only this");
    }

    #[test]
    fn openai_generations_and_edits() {
        let ok = fixture("oai-images.reconstructed.json").to_string();
        let (r, seen) = call(Route::OaiImages, &[], vec![(200, ok.clone())]);
        assert_eq!(r.outputs, vec![Output { mime: "image/png".into(), bytes: PNG.to_vec(), file: None }], "its type from output_format");
        assert!(seen[0].starts_with("POST /v1/images/generations HTTP"), "{}", seen[0]);
        assert_eq!(sent_body(&seen[0]), json!({"model": "m/x", "prompt": "Draw"}));
        let (_, seen) = call(Route::OaiImages, &jpeg_in(), vec![(200, ok)]);
        assert!(seen[0].starts_with("POST /v1/images/edits HTTP"), "{}", seen[0]);
        assert_eq!(sent_body(&seen[0])["images"], json!([{"image_url": "data:image/jpeg;base64,QQ=="}, {"image_url": "data:image/jpeg;base64,Qg=="}]));
        assert!(sent_body(&seen[0]).get("response_format").is_none(), "never sent to GPT image models");
        let blocked = json!({"error": {"code": "moderation_blocked", "message": "Your request was rejected"}}).to_string();
        let (r, _) = call(Route::OaiImages, &[], vec![(400, blocked)]);
        assert_eq!((r.detail.as_str(), r.status, r.outputs.len()), ("Your request was rejected", 400, 0));
    }

    #[test]
    fn gemini_image_and_refusals() {
        let (r, seen) = call(Route::GemImage, &jpeg_in(), vec![(200, fixture("gem-image.reconstructed.json").to_string())]);
        assert_eq!((r.text.as_str(), r.outputs.len()), ("", 1), "a thought isn't its text");
        assert_eq!(r.outputs[0].mime, "image/png");
        assert!(seen[0].starts_with("POST /v1/models/m%2Fx:generateContent HTTP"), "{}", seen[0]);
        let b = sent_body(&seen[0]);
        assert_eq!(b["generationConfig"], json!({"responseModalities": ["IMAGE"]}));
        let parts = &b["contents"][0]["parts"];
        assert_eq!(
            (parts[0]["inline_data"]["data"].as_str(), parts[1]["inline_data"]["data"].as_str(), parts[2]["text"].as_str()),
            (Some("QQ=="), Some("Qg=="), Some("Draw"))
        );
        let both =
            json!({"candidates": [{"content": {"parts": [{"text": "Here it is"}, {"inline_data": {"mime_type": "image/png", "data": "iVBORw0KGgo="}}]}}]});
        let read = |v: &Value| gemini_reply(v, NO_PICTURE);
        assert_eq!(read(&both).text, "Here it is");
        assert_eq!(read(&both).outputs.len(), 1, "snake_case too");
        for reason in ["IMAGE_SAFETY", "IMAGE_PROHIBITED_CONTENT", "IMAGE_RECITATION", "IMAGE_OTHER", "NO_IMAGE"] {
            assert_eq!(read(&json!({"candidates": [{"finishReason": reason}]})).error, "Refused", "{reason}");
        }
        assert_eq!(read(&json!({"promptFeedback": {"blockReason": "PROHIBITED_CONTENT"}})).error, "Refused");
        assert_eq!(read(&json!({"candidates": [{"finishReason": "STOP"}]})).detail, "No picture came back");
        let said = json!({"candidates": [{"content": {"parts": [{"text": "I can't draw"}]}, "finishReason": "STOP"}]});
        assert_eq!((read(&said).text.as_str(), read(&said).error.as_str()), ("I can't draw", ""), "text alone stays text");
    }

    // N84: the key only ever in a header, on every route; never in the request line or the body
    #[test]
    fn key_only_in_a_header() {
        let check = |route: &Route, seen: &[String], header: &str| {
            for s in seen {
                let (head, body) = s.split_once("\r\n\r\n").unwrap();
                let (line, headers) = head.split_once("\r\n").unwrap();
                assert!(headers.to_ascii_lowercase().contains(header), "{route:?}: {line}");
                assert!(!line.contains("SECRETKEY") && !body.contains("SECRETKEY"), "{route:?}: {line}");
            }
        };
        let (bearer, google) = ("authorization: bearer secretkey", "x-goog-api-key: secretkey");
        for (route, header) in [(Route::OaiImages, bearer), (Route::GemImage, google), (Route::OaiSpeech, bearer), (Route::GemSpeech, google)] {
            let (_, seen) = call(route.clone(), &jpeg_in(), vec![(200, "{}".into())]);
            check(&route, &seen, header);
        }
        // The poll and the download too; Gemini's docs put this one's key in the query
        let uri = "https://generativelanguage.googleapis.com/v1beta/files/abc:download?alt=media&key=SECRETKEY";
        let (port, server) = raw_server(vec![video_at(uri), plain(200, json!({"state": "ACTIVE"})), typed(200, "video/mp4", b"V")]);
        let (r, _) = in_folder(port, || make(Route::GemOmni, "m/x", &jpeg_in(), None));
        assert_eq!(r.outputs.len(), 1, "{}", r.detail);
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 3);
        check(&Route::GemOmni, &seen, google);
    }

    #[test]
    fn generation_retries_only_unstarted() {
        let ok = fixture("oai-images.reconstructed.json").to_string();
        let (r, seen) = call(Route::OaiImages, &[], vec![(500, "{}".into())]);
        assert_eq!((r.status, seen.len()), (500, 1), "a 500 may already be billed");
        let (r, seen) = call(Route::OaiImages, &[], vec![(503, "{}".into()), (200, ok)]);
        assert_eq!((r.outputs.len(), seen.len()), (1, 2));
    }

    #[test]
    fn no_key_says_so_and_sends_nothing() {
        let ep = Endpoint { why: "No OpenAI key".into(), ..Default::default() };
        let makes = Makes { route: Route::OaiImages, takes_images: true };
        let r = run(&makes, &ep, "m", "p", &[], Instant::now() + Duration::from_secs(1), None);
        assert_eq!(r.detail, "No OpenAI key");
    }

    // A reply with its own type: bytes that aren't text, or a body cut short of what it announces
    fn typed(status: u16, kind: &str, body: &[u8]) -> Vec<u8> {
        [format!("HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes(), body].concat()
    }

    fn plain(status: u16, body: Value) -> Vec<u8> {
        typed(status, "application/json", body.to_string().as_bytes())
    }

    // Omni's reply that names its video as a file: at `uri`, or file `f`
    fn video_at(uri: &str) -> Vec<u8> {
        plain(200, json!({"steps": [{"content": [{"type": "video", "uri": uri}]}]}))
    }

    fn video_file() -> Vec<u8> {
        video_at("https://generativelanguage.googleapis.com/v1beta/files/f:download?alt=media")
    }

    // `f` on `port` with made files in a folder of its own: its result, and what's left in the folder
    fn in_folder<T>(port: u16, f: impl FnOnce() -> T) -> (T, Vec<String>) {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("rondell-made-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        MADE_DIR.with(|d| *d.borrow_mut() = Some(dir.clone()));
        let out = at_base(port, f);
        MADE_DIR.with(|d| *d.borrow_mut() = None);
        let left = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let _ = std::fs::remove_dir_all(&dir);
        (out, left)
    }

    fn make(route: Route, model: &str, inputs: &[Input], cancel: Option<&CancelToken>) -> Reply {
        let m = Makes { route, takes_images: true };
        run(&m, &ep(), model, "Say hi", inputs, Instant::now() + Duration::from_secs(20), cancel)
    }

    fn request_lines(seen: &[String]) -> Vec<String> {
        seen.iter().map(|s| s.lines().next().unwrap_or("").trim_end_matches(" HTTP/1.1").to_string()).collect()
    }

    #[test]
    fn openai_speech_sends_its_voice() {
        let refused = json!({"error": {"message": "That format isn't offered"}});
        let (port, server) = raw_server(vec![
            typed(200, "audio/mpeg", b"ID3 x"),
            typed(200, "audio/pcm;rate=16000", &[1, 2, 3, 4]),
            plain(200, json!({"ok": true})),
            plain(400, refused),
        ]);
        let say = || at_base(port, || make(Route::OaiSpeech, "tts-1", &[], None));
        assert_eq!(say().outputs, vec![Output { mime: "audio/mpeg".into(), bytes: b"ID3 x".to_vec(), file: None }]);
        let wav = pure::wav_of(&[1, 2, 3, 4], 16_000, 1, 16);
        assert_eq!(say().outputs, vec![Output { mime: "audio/wav".into(), bytes: wav, file: None }], "its rate from its type");
        assert_eq!(say().detail, "No sound came back", "a JSON reply with no sound");
        assert_eq!(say().detail, "That format isn't offered");
        let seen = server.join().unwrap();
        assert_eq!(request_lines(&seen), ["POST /v1/audio/speech"; 4], "a refusal isn't asked again");
        assert_eq!(sent_body(&seen[0]), json!({"model": "tts-1", "input": "Say hi", "voice": "alloy", "response_format": "mp3"}));
    }

    #[test]
    fn gemini_tts_wraps_pcm() {
        let reply = |mime: &str| json!({"candidates": [{"content": {"parts": [{"inlineData": {"mimeType": mime, "data": "AQIDBA=="}}]}}]});
        let (r, seen) = call(Route::GemSpeech, &[], vec![(200, reply("audio/L16;codec=pcm;rate=24000").to_string())]);
        assert!(seen[0].starts_with("POST /v1/models/m%2Fx:generateContent "), "{}", seen[0]);
        let b = sent_body(&seen[0]);
        assert_eq!(b["generationConfig"]["responseModalities"], json!(["AUDIO"]));
        assert_eq!(b["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"], "Kore");
        assert_eq!(r.outputs, vec![Output { mime: "audio/wav".into(), bytes: pure::wav_of(&[1, 2, 3, 4], 24_000, 1, 16), file: None }]);
        let (r, _) = call(Route::GemSpeech, &[], vec![(200, reply("audio/pcm;rate=8000").to_string())]);
        assert_eq!(r.outputs[0].bytes, pure::wav_of(&[1, 2, 3, 4], 8_000, 1, 16));
        let (r, _) = call(Route::GemSpeech, &[], vec![(200, json!({"candidates": [{"finishReason": "STOP"}]}).to_string())]);
        assert_eq!(r.detail, "No sound came back");
    }

    // Its shape isn't documented: any URL-safe path segment goes, nothing that leaves the path
    #[test]
    fn file_ids_are_url_safe_segments() {
        for id in ["file-1", "gen_abc.12", "a.b"] {
            assert!(file_id_ok(id), "{id}");
        }
        for id in ["", ".", "..", "a..b", "../x", "a/b", "a:b", "a?b", "a#b", "a%2Fb", "a b", "é"] {
            assert!(!file_id_ok(id), "{id}");
        }
        let long = format!("https://generativelanguage.googleapis.com/v1beta/files/{}:download", "x".repeat(300));
        let (port, server) = raw_server(vec![video_at(&long), plain(200, json!({"state": "ACTIVE"})), typed(200, "video/mp4", b"V")]);
        let (r, _) = in_folder(port, || make(Route::GemOmni, "g", &[], None));
        server.join().unwrap();
        assert_eq!((r.error.as_str(), r.outputs.len()), ("", 1), "no length it must fit");
    }

    #[test]
    fn video_failed_says_why() {
        let (port, server) = raw_server(vec![video_file(), plain(200, json!({"state": "FAILED", "error": {"message": "The prompt was blocked"}}))]);
        let (r, left) = in_folder(port, || make(Route::GemOmni, "g", &[], None));
        server.join().unwrap();
        assert_eq!((r.detail.as_str(), left.len()), ("The prompt was blocked", 0));
        let (port, server) = raw_server(vec![video_file(), plain(200, json!({"state": "FAILED"}))]);
        let r = at_base(port, || make(Route::GemOmni, "g", &[], None));
        server.join().unwrap();
        assert_eq!(r.detail, "No video came back");
        // A provider's refusal while polling: its own words, no more polls
        let (port, server) = raw_server(vec![video_file(), plain(404, json!({"error": {"message": "No such file"}}))]);
        let r = at_base(port, || make(Route::GemOmni, "g", &[], None));
        assert_eq!((r.detail.as_str(), server.join().unwrap().len()), ("No such file", 2));
    }

    #[test]
    fn poll_tolerates_three_blips() {
        let blip = || plain(503, json!({}));
        let (port, server) = raw_server(vec![video_file(), blip(), blip(), blip(), plain(200, json!({"state": "ACTIVE"})), typed(200, "video/mp4", b"V")]);
        let (r, _) = in_folder(port, || make(Route::GemOmni, "g", &[], None));
        server.join().unwrap();
        assert_eq!((r.error.as_str(), r.outputs.len()), ("", 1));
        let (port, server) = raw_server(vec![video_file(), blip(), blip(), blip(), blip()]);
        let r = at_base(port, || make(Route::GemOmni, "g", &[], None));
        assert_eq!((r.detail.as_str(), server.join().unwrap().len()), ("HTTP 503", 5));
    }

    // Cancel ends a wait between polls at once (N2: the worker comes back), and nothing stays on disk
    #[test]
    fn cancel_during_poll_leaves_nothing() {
        let mut replies = vec![video_file()];
        replies.extend((0..2000).map(|_| plain(200, json!({"state": "PROCESSING"}))));
        let (port, _forever) = raw_server(replies);
        let cancel = CancelToken::new();
        let later = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            later.cancel();
        });
        let from = Instant::now();
        let (r, left) = in_folder(port, || make(Route::GemOmni, "g", &[], Some(&cancel)));
        assert!(from.elapsed() < Duration::from_secs(1), "{:?}", from.elapsed());
        assert_eq!((r.detail.as_str(), r.outputs.len(), left.len()), (http::Error::Cancelled.to_string().as_str(), 0, 0), "{left:?}");
    }

    // During the download itself: the request closes and the .part goes
    #[test]
    fn cancel_during_download_leaves_nothing() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sent, started) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = s.read(&mut [0u8; 4096]);
            let _ = s.write_all(b"HTTP/1.1 200 X\r\nContent-Type: video/mp4\r\nContent-Length: 100000\r\n\r\nSTART");
            let _ = sent.send(());
            std::thread::sleep(Duration::from_secs(10));
        });
        let cancel = CancelToken::new();
        let later = cancel.clone();
        std::thread::spawn(move || {
            let _ = started.recv();
            std::thread::sleep(Duration::from_millis(150));
            later.cancel();
        });
        let from = Instant::now();
        let (got, left) =
            in_folder(port, || download(format!("http://127.0.0.1:{port}/x"), &[], "video/mp4", Instant::now() + Duration::from_secs(20), Some(&cancel)));
        assert!(from.elapsed() < Duration::from_secs(2), "{:?}", from.elapsed());
        assert_eq!((got.err(), left.len()), (Some(http::Error::Cancelled.to_string()), 0), "{left:?}");
    }

    #[test]
    fn download_past_limit_stops() {
        let (port, server) = raw_server(vec![typed(200, "video/mp4", &[7; 5000])]);
        FILE_MOST.with(|m| m.set(1000));
        let (got, left) = in_folder(port, || download(format!("http://127.0.0.1:{port}/x"), &[], "video/mp4", Instant::now() + Duration::from_secs(20), None));
        FILE_MOST.with(|m| m.set(FILE_MAX));
        server.join().unwrap();
        assert_eq!((got.err().as_deref(), left.len()), (Some("The download is too large"), 0), "{left:?}");
    }

    fn cut_short() -> Vec<u8> {
        b"HTTP/1.1 200 X\r\nContent-Type: video/mp4\r\nContent-Length: 100\r\n\r\nonly a bit".to_vec()
    }

    #[test]
    fn short_download_fails() {
        let (port, server) = raw_server(vec![cut_short(), cut_short(), cut_short(), cut_short()]);
        let (got, left) = in_folder(port, || download(format!("http://127.0.0.1:{port}/x"), &[], "video/mp4", Instant::now() + Duration::from_secs(20), None));
        assert_eq!(server.join().unwrap().len(), 4, "the first try and three more");
        assert_eq!((got.err().as_deref(), left.len()), (Some("The download was cut short"), 0), "{left:?}");
    }

    // A finished video is paid for: a busy server and a body cut short each go again, from the start, after a wait
    #[test]
    fn download_tries_again() {
        let busy = || typed(503, "text/plain", b"busy");
        for (replies, tries) in [(vec![busy(), busy(), typed(200, "video/mp4", b"VIDEO")], 3), (vec![cut_short(), typed(200, "video/mp4", b"VIDEO")], 2)] {
            let (port, server) = raw_server(replies);
            let from = Instant::now();
            let (_, left) = in_folder(port, || {
                let got = download(format!("http://127.0.0.1:{port}/x"), &[], "video/mp4", Instant::now() + Duration::from_secs(20), None).unwrap();
                assert_eq!(std::fs::read(&got.file.as_ref().unwrap().path).unwrap(), b"VIDEO", "no bytes of the try before");
            });
            assert!(from.elapsed() >= Duration::from_millis(20 * (tries - 1)), "{:?}", from.elapsed());
            assert_eq!((server.join().unwrap().len(), left.len()), (tries as usize, 0), "{left:?}");
        }
    }

    // A token cancelled before the download starts stops it too: its hook never runs, and no request goes
    #[test]
    fn an_already_cancelled_download_sends_nothing() {
        let (port, server) = raw_server(Vec::new());
        let cancel = CancelToken::new();
        cancel.cancel();
        let (got, left) =
            in_folder(port, || download(format!("http://127.0.0.1:{port}/x"), &[], "video/mp4", Instant::now() + Duration::from_secs(20), Some(&cancel)));
        assert!(server.join().unwrap().is_empty());
        assert_eq!((got.err(), left.len()), (Some(http::Error::Cancelled.to_string()), 0), "{left:?}");
    }

    // A CDN's 302 on a picture's link is followed, with no key anywhere; the steps after it read the picture from its file
    #[test]
    fn a_linked_picture_follows_a_redirect() {
        let png = crate::core::screen::shot_of([0, 0, 40, 30], &[200u8; 4 * 40 * 30], true).unwrap().bmp.unwrap();
        let (cdn, cdn_seen) = raw_server(vec![typed(200, "image/png", &png)]);
        let moved = format!("HTTP/1.1 302 X\r\nLocation: http://127.0.0.1:{cdn}/made.png\r\nContent-Length: 0\r\n\r\n").into_bytes();
        let (port, seen) = raw_server(vec![moved]);
        let r = images_reply(&json!({"data": [{"url": format!("http://127.0.0.1:{port}/x")}]}), Instant::now() + Duration::from_secs(20), None);
        let sent = [seen.join().unwrap(), cdn_seen.join().unwrap()].concat();
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|s| !s.to_ascii_lowercase().contains("authorization")), "{sent:?}");
        let o = &r.outputs[0];
        assert_eq!((o.mime.as_str(), o.bytes.len()), ("image/png", 0));
        assert_eq!(picture_of(o).unwrap().map(|(kept, _)| kept), Some(png));
    }

    // A picture that can't be read, or is too large to read in, stays the file it is
    #[test]
    fn a_downloaded_picture_that_wont_read_stays_a_file() {
        let (_, left) = in_folder(1, || {
            let bad = MadeFile::write(b"GIF8 not one", "image/gif").unwrap();
            assert_eq!(picture_of(&Output { mime: "image/gif".into(), bytes: Vec::new(), file: Some(bad.clone()) }), Ok(None));
            let big = MadeFile::write(b"x", "image/png").unwrap();
            std::fs::File::options().write(true).open(&big.path).unwrap().set_len(BODY_MAX as u64 + 1).unwrap();
            assert_eq!(picture_of(&Output { mime: "image/png".into(), bytes: Vec::new(), file: Some(big) }), Ok(None));
            // bytes came with the reply: nothing else holds them, so a bad one is said
            assert_eq!(picture_of(&Output { mime: "image/png".into(), bytes: b"no".to_vec(), file: None }).err().as_deref(), Some("No picture came back"));
        });
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn nothing_to_send_is_one_rule() {
        let file = [PathBuf::from("a.png")];
        assert!(nothing_to_send("", " \r\n\t", &[], 0));
        assert!(!nothing_to_send("", "Draw", &[], 0));
        assert!(!nothing_to_send("Be bold", "Draw", &[], 0));
        assert!(nothing_to_send("Be bold", "", &[], 0), "an instruction with nothing to look at");
        assert!(!nothing_to_send("Be bold", "", &[], 1), "a Screenshot");
        assert!(!nothing_to_send("Be bold", "", &file, 0), "a file");
        assert!(nothing_to_send("", "", &[], 1), "a Screenshot with no prompt at all");
        assert!(nothing_to_send(" ", " \r\n\t", &file, 0), "a file with no prompt at all");
        assert!(!nothing_to_send("", "Draw", &[], 1));
    }

    // N84: the key stays on its origin. Off it no header at all, and it doesn't come back; a plain http link is never followed
    #[test]
    fn redirect_off_origin_drops_the_key() {
        let moved = |to: &str| format!("HTTP/1.1 302 X\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n").into_bytes();
        let keyed = [("Authorization".to_string(), "Bearer SECRETKEY".to_string())];
        let fetch =
            |port: u16| in_folder(port, || download(format!("http://127.0.0.1:{port}/a"), &keyed, "video/mp4", Instant::now() + Duration::from_secs(20), None));
        let has_key = |s: &str| s.to_ascii_lowercase().contains("authorization") || s.contains("SECRETKEY");

        // Another origin, then back to the first: the key is gone for good
        let (other, other_seen) = raw_server(vec![moved("/b"), typed(200, "video/mp4", b"V")]);
        let (port, seen) = raw_server(vec![moved(&format!("http://127.0.0.1:{other}/elsewhere"))]);
        let (got, left) = fetch(port);
        assert!(got.is_ok(), "{:?}", got.as_ref().err());
        assert_eq!(left.len(), 1);
        assert!(has_key(&seen.join().unwrap()[0]), "the first origin has it");
        let off = other_seen.join().unwrap();
        assert!(off.iter().all(|s| !has_key(s)), "{off:?}");

        // The same origin keeps it
        let (port, seen) = raw_server(vec![moved("/b"), typed(200, "video/mp4", b"V")]);
        let (got, _) = fetch(port);
        assert!(got.is_ok(), "{:?}", got.as_ref().err());
        assert!(seen.join().unwrap().iter().all(|s| has_key(s)));

        // No https: refused before any request
        let (port, seen) = raw_server(vec![moved("http://example.test/x")]);
        let (got, left) = fetch(port);
        seen.join().unwrap();
        assert_eq!((got.err().as_deref(), left.len()), (Some("The download's link isn't a secure one"), 0));

        // A link that asks for what it can't have, and one that goes round and round
        let (off, off_seen) = raw_server(vec![typed(401, "text/plain", b"no")]);
        let (port, seen) = raw_server(vec![moved(&format!("http://127.0.0.1:{off}/x"))]);
        let (got, _) = fetch(port);
        seen.join().unwrap();
        off_seen.join().unwrap();
        assert_eq!(got.err().as_deref(), Some("The download needs a key that link can't take"));
        let (port, seen) = raw_server(vec![moved("/1"), moved("/2"), moved("/3"), moved("/4")]);
        let (got, left) = fetch(port);
        assert_eq!(seen.join().unwrap().len(), 4);
        assert_eq!((got.err().as_deref(), left.len()), (Some("The download's link went round too many times"), 0));
    }

    // The reply's own address is never followed: the file's id goes on the base
    #[test]
    fn omni_uri_then_file_active() {
        let uri = "http://127.0.0.1:1/evil/files/abc-1:download?alt=media";
        let (port, server) = raw_server(vec![
            plain(200, json!({"status": "completed", "steps": [{"content": [{"type": "text", "text": "Done"}, {"type": "video", "uri": uri}]}]})),
            plain(200, json!({"state": "PROCESSING"})),
            plain(200, json!({"state": "SOMETHING_NEW"})),
            plain(200, json!({"state": "ACTIVE"})),
            typed(200, "video/mp4", b"OMNI"),
        ]);
        let (r, left) = in_folder(port, || {
            let r = make(Route::GemOmni, "gemini-omni-1.1-flash", &jpeg_in(), None);
            assert_eq!(std::fs::read(&r.outputs[0].file.as_ref().unwrap().path).unwrap(), b"OMNI");
            r
        });
        let seen = server.join().unwrap();
        let get = "GET /v1/files/abc-1";
        assert_eq!(request_lines(&seen), ["POST /v1/interactions", get, get, get, "GET /v1/files/abc-1:download?alt=media"]);
        let b = sent_body(&seen[0]);
        assert_eq!(b["response_format"], json!({"type": "video", "delivery": "uri"}));
        let image = |d: &str| json!({"type": "image", "data": d, "mime_type": "image/jpeg"});
        assert_eq!(b["input"], json!([{"type": "text", "text": "Say hi"}, image("QQ=="), image("Qg==")]));
        assert!(seen.iter().all(|s| s.to_ascii_lowercase().contains("x-goog-api-key: secretkey")), "its key in a header");
        assert_eq!(r.outputs[0].mime, "video/mp4");
        assert!(r.outputs[0].bytes.is_empty(), "a video stays on disk");
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(left[0].starts_with(&format!("{}{}-", crate::brand::MADE_PREFIX, std::process::id())) && left[0].ends_with(".mp4"), "{left:?}");
        // A uri with no id that fits ends it there
        let bad = json!({"steps": [{"content": [{"type": "video", "uri": "https://evil.test/files/..%2Fx:download"}]}]});
        let (r, seen) = call(Route::GemOmni, &[], vec![(200, bad.to_string())]);
        assert_eq!((r.detail.as_str(), seen.len()), ("No video came back", 1));
    }

    #[test]
    fn omni_inline_data() {
        let reply = json!({"steps": [{"content": [{"type": "video", "data": "T01OSQ==", "mime_type": "video/mp4"}]}]});
        let (r, seen) = call(Route::GemOmni, &[], vec![(200, reply.to_string())]);
        assert_eq!(seen.len(), 1);
        assert_eq!(r.outputs, vec![Output { mime: "video/mp4".into(), bytes: b"OMNI".to_vec(), file: None }]);
        let (r, _) = call(Route::GemOmni, &[], vec![(200, json!({"steps": []}).to_string())]);
        assert_eq!(r.detail, "No video came back");
    }

    // A reply's type can't make a runnable name; both lists agree (qsguard compiles alone); none of them runs
    #[test]
    fn made_names_come_from_a_list() {
        for (mime, ext) in [
            ("video/mp4", "mp4"),
            ("audio/mpeg", "mp3"),
            ("audio/wav; x=1", "wav"),
            ("application/x-msdownload", "bin"),
            ("text/x-bat", "bin"),
            ("../evil", "bin"),
            ("", "bin"),
        ] {
            assert_eq!(ext_of(mime), ext, "{mime}");
        }
        for ext in qsguard::MADE_EXTS {
            assert!(!crate::core::files::rules::runs_when_opened(ext), "{ext}");
        }
        for mime in [
            "image/png",
            "image/jpeg",
            "image/webp",
            "image/gif",
            "image/svg+xml",
            "video/mp4",
            "video/webm",
            "video/quicktime",
            "audio/mpeg",
            "audio/wav",
            "audio/ogg",
            "audio/flac",
            "audio/aac",
            "audio/mp4",
            "x/y",
        ] {
            assert!(qsguard::made_name_ok(&format!("made 1.{}", ext_of(mime))), "{mime}");
        }
    }

    #[test]
    fn sweep_takes_only_ours_past_its_time() {
        let hour = Duration::from_secs(3600);
        let own = 7;
        for (name, age, stale) in [
            ("Rondell.made-7-1.mp4", hour * 2, false),
            ("Rondell.made-7-1.mp4", hour * 25, true),
            ("Rondell.made-8-1.mp4", hour / 2, false),
            ("Rondell.made-8-1.mp4", hour * 2, true),
            ("Rondell.made-8-1.bin.part", hour * 2, true),
            ("Rondell.made-x-1.mp4", hour * 99, false),
            ("Rondell.made-8.mp4", hour * 99, false),
            ("Rondell.other.mp4", hour * 99, false),
            ("Notes.mp4", hour * 99, false),
        ] {
            assert_eq!(made_stale(&crate::brand::named(name), own, age), stale, "{name} {age:?}");
        }
    }

    // The temp file goes when its last holder does, but for one a clipboard names or a page's own
    #[test]
    fn a_made_file_goes_with_its_last_holder() {
        let (_, left) = in_folder(1, || {
            let f = MadeFile::write(b"x", "audio/mpeg").unwrap();
            let held = f.clone();
            drop(f);
            assert!(held.path.exists());
            drop(held);
        });
        assert!(left.is_empty(), "{left:?}");
        let (_, left) = in_folder(1, || {
            let f = MadeFile::write(b"x", "audio/mpeg").unwrap();
            f.keep();
        });
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[test]
    fn picture_datum_keeps_a_png_and_makes_the_rest_one() {
        let px = [200u8; 4 * 40 * 30];
        let shot = crate::core::screen::shot_of([0, 0, 40, 30], &px, true).unwrap();
        let png = shot.bmp.unwrap();
        let (kept, jpeg) = picture_datum(png.clone()).unwrap();
        assert_eq!(kept, png, "as it is");
        assert_eq!(sniff(&jpeg), "image/jpeg");
        let size = crate::core::screen::picture_size(&shot.jpeg);
        let (made, _) = picture_datum(shot.jpeg).unwrap();
        assert_eq!(sniff(&made), "image/png");
        assert_eq!(crate::core::screen::picture_size(&made), size);
        assert_eq!(picture_datum(b"<svg></svg>".to_vec()).err().as_deref(), Some("No picture came back"));
    }

    // A reply cut short keeps a good header: never stored as a picture no step can read
    #[test]
    fn a_truncated_picture_is_no_picture() {
        let noise = |n: usize| (0..n).map(|i| (i * i % 251) as u8).collect::<Vec<u8>>();
        let png = crate::core::screen::shot_of([0, 0, 200, 150], &noise(4 * 200 * 150), true).unwrap().bmp.unwrap();
        let cut = png[..png.len() * 3 / 4].to_vec();
        assert!(crate::core::screen::picture_size(&cut).is_some(), "its header reads");
        assert_eq!(picture_datum(cut).err().as_deref(), Some("No picture came back"));
        let thin = crate::core::screen::shot_of([0, 0, 2000, 1], &noise(4 * 2000), true).unwrap().bmp.unwrap();
        assert_eq!(picture_datum(thin.clone()).map(|(_, jpeg)| jpeg.is_empty()), Ok(true), "too narrow, but whole: no JPEG");
        assert_eq!(picture_datum(thin[..thin.len() * 3 / 4].to_vec()).err().as_deref(), Some("No picture came back"));
        assert_eq!(png_of(png[..png.len() - 1].to_vec()).err().as_deref(), Some("No picture came back"), "a Copy from the page too");
        let jpeg = crate::core::screen::shot_of([0, 0, 200, 150], &noise(4 * 200 * 150), false).unwrap().jpeg;
        assert_eq!(picture_datum(jpeg[..jpeg.len() * 3 / 4].to_vec()).err().as_deref(), Some("No picture came back"));
        assert!(picture_datum(jpeg).is_ok());
    }

    #[test]
    fn inputs_are_files_then_screenshots() {
        let path = std::env::temp_dir().join(format!("rondell-generate-input-{}.png", std::process::id()));
        std::fs::write(&path, b"A").unwrap();
        let got = inputs(std::slice::from_ref(&path), &[b"B", b"C"]).unwrap();
        let _ = std::fs::remove_file(&path);
        let got: Vec<(&str, &str)> = got.iter().map(|i| (i.mime.as_str(), i.data.as_str())).collect();
        assert_eq!(got, [("image/png", "QQ=="), ("image/jpeg", "Qg=="), ("image/jpeg", "Qw==")]);
        assert_eq!(prompt_of(" Be bold ", "Draw"), "Be bold\n\nDraw");
        assert_eq!(prompt_of("", "Draw"), "Draw");
    }
}
