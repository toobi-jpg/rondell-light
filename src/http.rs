// Blocking HTTP(S) through WinHTTP, for worker threads: the system's proxy settings (WPAD / PAC) and certificate store,
// TLS 1.2 / 1.3. winhttp.dll is loaded from System32 only. A CancelToken (or the deadline) closes the request handle,
// which ends a read that is waiting for the server at once.

use std::{
    ffi::c_void,
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};

use windows::{
    core::{s, w, HSTRING, PCSTR, PCWSTR},
    Win32::{
        Foundation::{FreeLibrary, GetLastError, HMODULE},
        Networking::WinHttp::{
            ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR, ERROR_WINHTTP_INVALID_SERVER_RESPONSE, ERROR_WINHTTP_NAME_NOT_RESOLVED,
            ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_TIMEOUT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
            WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_FLAG_NUMBER,
            WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_QUERY_STATUS_CODE,
        },
        System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    },
};

use crate::{brand, core::CancelToken, pure};

const CHUNK: usize = 64 * 1024;
// An error body is read for its message only: the rest is never read, so a host can't stream one until the deadline
const ERROR_MAX: usize = 1 << 20;
// A 2xx body without a sink, unless the request says less: a model's whole reply, with an image in base64, fits easily
pub const MAX_BODY: usize = 32 << 20;

// In ms, per WinHTTP stage (WinHttpSetTimeouts); the deadline, when there is one, shortens them
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    pub resolve: u32,
    pub connect: u32,
    pub send: u32,
    pub receive: u32,
}

impl Default for Timeouts {
    // For a model's reply: it may think for minutes before its first byte
    fn default() -> Self {
        Timeouts { resolve: 15_000, connect: 15_000, send: 120_000, receive: 180_000 }
    }
}

pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
    pub timeouts: Timeouts,
    pub deadline: Option<Instant>,
    pub cancel: Option<&'a CancelToken>,
    pub max_body: usize, // a 2xx body without a sink: past it, Error::TooLarge
}

impl<'a> Request<'a> {
    pub fn new(method: &'a str, url: &'a str) -> Self {
        Request { method, url, headers: &[], body: &[], timeouts: Timeouts::default(), deadline: None, cancel: None, max_body: MAX_BODY }
    }
}

#[derive(Debug, Default)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>, // empty when a 2xx body went to the sink
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn retry_after(&self) -> Option<u64> {
        self.header("retry-after").and_then(pure::retry_after)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    BadUrl,
    Cancelled,
    Deadline,
    TooLarge,            // a 2xx body past the request's max_body
    Unavailable(String), // winhttp.dll couldn't be loaded
    Net { code: u32, stage: &'static str },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::BadUrl => write!(f, "Not a web address."),
            Error::Cancelled => write!(f, "Stopped."),
            Error::Deadline => write!(f, "No answer in time."),
            Error::TooLarge => write!(f, "The answer is too large."),
            Error::Unavailable(e) => write!(f, "Windows HTTP isn't available ({e})."),
            Error::Net { code, stage } => match *code {
                ERROR_WINHTTP_TIMEOUT => write!(f, "The connection timed out ({stage})."),
                ERROR_WINHTTP_NAME_NOT_RESOLVED => write!(f, "The provider's server couldn't be found. Are you online?"),
                ERROR_WINHTTP_CANNOT_CONNECT => write!(f, "Couldn't connect to the provider. Are you online?"),
                ERROR_WINHTTP_CONNECTION_ERROR => write!(f, "The connection was closed ({stage})."),
                ERROR_WINHTTP_INVALID_SERVER_RESPONSE => write!(f, "The provider sent an invalid response."),
                ERROR_WINHTTP_SECURE_FAILURE => write!(f, "Secure connection failed (TLS)."),
                code => write!(f, "Network error {code} ({stage})."),
            },
        }
    }
}

impl Error {
    // Nothing answered at the address (for a server on this PC: it isn't running)
    pub fn cannot_connect(&self) -> bool {
        matches!(self, Error::Net { code: ERROR_WINHTTP_CANNOT_CONNECT, .. })
    }
}

type Handle = *mut c_void;

// The few WinHTTP calls, resolved from System32's winhttp.dll (a winhttp.dll next to the exe is never loaded)
struct Api {
    open: unsafe extern "system" fn(PCWSTR, u32, PCWSTR, PCWSTR, u32) -> Handle,
    set_timeouts: unsafe extern "system" fn(Handle, i32, i32, i32, i32) -> i32,
    set_option: unsafe extern "system" fn(Handle, u32, *const c_void, u32) -> i32,
    connect: unsafe extern "system" fn(Handle, PCWSTR, u16, u32) -> Handle,
    open_request: unsafe extern "system" fn(Handle, PCWSTR, PCWSTR, PCWSTR, PCWSTR, *const PCWSTR, u32) -> Handle,
    send_request: unsafe extern "system" fn(Handle, PCWSTR, u32, *const c_void, u32, u32, usize) -> i32,
    receive_response: unsafe extern "system" fn(Handle, *mut c_void) -> i32,
    query_headers: unsafe extern "system" fn(Handle, u32, PCWSTR, *mut c_void, *mut u32, *mut u32) -> i32,
    query_data_available: unsafe extern "system" fn(Handle, *mut u32) -> i32,
    read_data: unsafe extern "system" fn(Handle, *mut c_void, u32, *mut u32) -> i32,
    close: unsafe extern "system" fn(Handle) -> i32,
}

fn api() -> Result<&'static Api, Error> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| unsafe { load() }).as_ref().map_err(|e| Error::Unavailable(e.clone()))
}

unsafe fn load() -> Result<Api, String> {
    let dll = LoadLibraryExW(w!("winhttp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| e.message())?;
    unsafe fn get<F>(dll: HMODULE, name: PCSTR) -> Result<F, String> {
        let f = GetProcAddress(dll, name).ok_or_else(|| format!("{} missing", name.display()))?;
        Ok(std::mem::transmute_copy(&f))
    }
    let api = (|| {
        Ok(Api {
            open: get(dll, s!("WinHttpOpen"))?,
            set_timeouts: get(dll, s!("WinHttpSetTimeouts"))?,
            set_option: get(dll, s!("WinHttpSetOption"))?,
            connect: get(dll, s!("WinHttpConnect"))?,
            open_request: get(dll, s!("WinHttpOpenRequest"))?,
            send_request: get(dll, s!("WinHttpSendRequest"))?,
            receive_response: get(dll, s!("WinHttpReceiveResponse"))?,
            query_headers: get(dll, s!("WinHttpQueryHeaders"))?,
            query_data_available: get(dll, s!("WinHttpQueryDataAvailable"))?,
            read_data: get(dll, s!("WinHttpReadData"))?,
            close: get(dll, s!("WinHttpCloseHandle"))?,
        })
    })();
    if api.is_err() {
        let _ = FreeLibrary(dll);
    }
    api // the library stays loaded for the app's life
}

// A request's handles (session, connection, request); whoever takes them closes them: the request when it's done, or
// the cancel token / nobody else, so they're never closed twice
#[derive(Clone, Default)]
struct Handles(Arc<Mutex<Option<[usize; 3]>>>);

impl Handles {
    fn close(&self, api: &Api) {
        if let Some(hs) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            for h in hs.into_iter().rev().filter(|h| *h != 0) {
                unsafe { (api.close)(h as Handle) };
            }
        }
    }

    // The request handle, if it's still open (a cancel closes it)
    fn request(&self) -> Option<Handle> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).map(|hs| hs[2] as Handle)
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

// `sink`: a 2xx body's bytes as they arrive (then Response.body stays empty); other bodies are always collected (their
// first ERROR_MAX bytes), so the caller can read the provider's error
pub fn send(req: &Request, sink: Option<&mut dyn FnMut(&[u8])>) -> Result<Response, Error> {
    match sink {
        Some(sink) => transfer(req, Some(&mut |_: &Response, b: &[u8]| sink(b))),
        None => transfer(req, None),
    }
}

// As send, with the reply's status and headers next to each piece of a 2xx body (a download resumed with Range must know
// a 206 from a whole file's 200 before it writes the first byte)
pub fn send_to(req: &Request, sink: &mut dyn FnMut(&Response, &[u8])) -> Result<Response, Error> {
    transfer(req, Some(sink))
}

type Sink<'a> = &'a mut dyn FnMut(&Response, &[u8]);

fn transfer(req: &Request, sink: Option<Sink>) -> Result<Response, Error> {
    let api = api()?;
    let url = pure::split_url(req.url).ok_or(Error::BadUrl)?;
    let handles = Handles::default();
    let hook = match req.cancel {
        Some(c) => {
            let closer = handles.clone();
            match c.on_cancel(move || closer.close(api)) {
                Some(id) => Some((c, id)),
                None => return Err(Error::Cancelled),
            }
        }
        None => None,
    };
    // The deadline closes the handles like a cancel does (WinHTTP's own timeouts don't bound waiting for the headers)
    let watchdog = req.deadline.map(|d| {
        let (done, closer) = (CancelToken::new(), handles.clone());
        let wait = done.clone();
        let _ = std::thread::Builder::new().name("http deadline".into()).spawn(move || {
            if wait.sleep(d.saturating_duration_since(Instant::now())) {
                closer.close(api);
            }
        });
        done
    });
    let result = unsafe { exchange(api, req, &url, &handles, sink) };
    if let Some(done) = watchdog {
        done.cancel();
    }
    if let Some((c, id)) = hook {
        c.remove(id);
    }
    handles.close(api);
    match result {
        Err(_) if req.cancel.is_some_and(CancelToken::is_cancelled) => Err(Error::Cancelled),
        Err(_) if req.deadline.is_some_and(|d| Instant::now() >= d) => Err(Error::Deadline),
        r => r,
    }
}

unsafe fn exchange(api: &Api, req: &Request, url: &pure::Url, handles: &Handles, mut sink: Option<Sink>) -> Result<Response, Error> {
    let fail = |stage: &'static str| Error::Net { code: GetLastError().0, stage };
    // This PC (a local model server): never through a proxy, which a PAC file could pick for it, prompt and key included
    let loopback = url.host == "127.0.0.1" || url.host.eq_ignore_ascii_case("localhost");
    let access = if loopback { WINHTTP_ACCESS_TYPE_NO_PROXY } else { WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY };
    let agent = HSTRING::from(brand::NAME);
    let mut session = (api.open)(PCWSTR(agent.as_ptr()), access.0, PCWSTR::null(), PCWSTR::null(), 0);
    if session.is_null() && !loopback {
        // Before Windows 8.1: no automatic proxy
        session = (api.open)(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY.0, PCWSTR::null(), PCWSTR::null(), 0);
    }
    if session.is_null() {
        return Err(fail("WinHttpOpen"));
    }
    *handles.0.lock().unwrap_or_else(|e| e.into_inner()) = Some([session as usize, 0, 0]);
    let tls = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
    if (api.set_option)(session, WINHTTP_OPTION_SECURE_PROTOCOLS, &tls as *const u32 as _, 4) == 0 {
        // No TLS 1.3 in this Windows
        let tls12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
        (api.set_option)(session, WINHTTP_OPTION_SECURE_PROTOCOLS, &tls12 as *const u32 as _, 4);
    }
    let host = wide(url.host);
    let connect = (api.connect)(session, PCWSTR(host.as_ptr()), url.port, 0);
    if connect.is_null() {
        return Err(fail("connect"));
    }
    let (method, path) = (wide(req.method), wide(url.path));
    let flags = if url.secure { WINHTTP_FLAG_SECURE.0 } else { 0 };
    let request = (api.open_request)(connect, PCWSTR(method.as_ptr()), PCWSTR(path.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags);
    if request.is_null() {
        let _ = (api.close)(connect);
        return Err(fail("request"));
    }
    {
        let mut slot = handles.0.lock().unwrap_or_else(|e| e.into_inner());
        match slot.as_mut() {
            Some(hs) => *hs = [session as usize, connect as usize, request as usize],
            // Cancelled meanwhile: the session is closed already
            None => {
                let _ = (api.close)(request);
                let _ = (api.close)(connect);
                return Err(Error::Cancelled);
            }
        }
    }
    // Closed by a cancel or the deadline (also one that came before the handles were stored): stop here
    let live = || {
        let stopped = req.cancel.is_some_and(CancelToken::is_cancelled) || req.deadline.is_some_and(|d| Instant::now() >= d);
        handles.request().filter(|_| !stopped).ok_or(Error::Cancelled)
    };
    // A redirect is the response, never followed, so a request's key can't be taken elsewhere (T1)
    let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    if (api.set_option)(live()?, WINHTTP_OPTION_REDIRECT_POLICY, &policy as *const u32 as _, 4) == 0 {
        return Err(fail("request"));
    }
    set_timeouts(api, live()?, req)?;
    let headers: String = req.headers.iter().map(|(n, v)| format!("{n}: {v}\r\n")).collect();
    let headers: Vec<u16> = headers.encode_utf16().collect();
    let len = req.body.len() as u32;
    let body = if req.body.is_empty() { std::ptr::null() } else { req.body.as_ptr() as *const c_void };
    let header_ptr = if headers.is_empty() { PCWSTR::null() } else { PCWSTR(headers.as_ptr()) };
    if (api.send_request)(live()?, header_ptr, headers.len() as u32, body, len, len, 0) == 0 {
        return Err(fail("send"));
    }
    if (api.receive_response)(live()?, std::ptr::null_mut()) == 0 {
        return Err(fail("receive"));
    }
    let mut status = 0u32;
    let mut size = 4u32;
    let number = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
    if (api.query_headers)(live()?, number, PCWSTR::null(), &mut status as *mut u32 as _, &mut size, std::ptr::null_mut()) == 0 {
        return Err(fail("receive"));
    }
    let mut res = Response { status: status as u16, headers: raw_headers(api, live()?), body: Vec::new() };
    let mut buf = vec![0u8; CHUNK];
    loop {
        set_timeouts(api, live()?, req)?;
        let mut available = 0u32;
        if (api.query_data_available)(live()?, &mut available) == 0 {
            return Err(fail("read"));
        }
        if available == 0 {
            break;
        }
        let mut read = 0u32;
        if (api.read_data)(live()?, buf.as_mut_ptr() as _, available.min(CHUNK as u32), &mut read) == 0 {
            return Err(fail("read"));
        }
        if read == 0 {
            break;
        }
        let bytes = &buf[..read as usize];
        match sink.as_mut() {
            Some(sink) if res.ok() => sink(&res, bytes),
            // never a cut 2xx body: its caller would read a part as the whole
            _ if res.ok() && res.body.len() + bytes.len() > req.max_body => return Err(Error::TooLarge),
            _ if res.ok() => res.body.extend_from_slice(bytes),
            _ => {
                res.body.extend_from_slice(&bytes[..bytes.len().min(ERROR_MAX - res.body.len())]);
                if res.body.len() == ERROR_MAX {
                    break;
                }
            }
        }
    }
    Ok(res)
}

// Each wait is cut short by the deadline, so a server that stops sending can't hold the request past it
unsafe fn set_timeouts(api: &Api, request: Handle, req: &Request) -> Result<(), Error> {
    let t = req.timeouts;
    let left = match req.deadline {
        Some(d) => {
            let left = d.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Deadline);
            }
            left.as_millis().min(u32::MAX as u128) as u32
        }
        None => u32::MAX,
    };
    let ms = |v: u32| v.min(left).min(i32::MAX as u32) as i32;
    if (api.set_timeouts)(request, ms(t.resolve), ms(t.connect), ms(t.send), ms(t.receive)) == 0 {
        return Err(Error::Net { code: GetLastError().0, stage: "request" });
    }
    Ok(())
}

unsafe fn raw_headers(api: &Api, request: Handle) -> Vec<(String, String)> {
    let mut len = 0u32;
    (api.query_headers)(request, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), std::ptr::null_mut(), &mut len, std::ptr::null_mut());
    if len == 0 {
        return Vec::new();
    }
    let mut buf = vec![0u16; len as usize / 2 + 1];
    len = (buf.len() * 2) as u32;
    if (api.query_headers)(request, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), buf.as_mut_ptr() as _, &mut len, std::ptr::null_mut()) == 0 {
        return Vec::new();
    }
    let text = String::from_utf16_lossy(&buf[..len as usize / 2]);
    // The first line is the status line
    text.split("\r\n").skip(1).filter_map(|l| l.split_once(':')).map(|(n, v)| (n.trim().to_string(), v.trim().to_string())).collect()
}

// A test server's read of a whole request, lowercase: closing with some of it unread resets the connection, which can take
// the reply with it, and WinHTTP sends a POST's body apart from its headers
#[cfg(test)]
pub fn read_request(s: &mut std::net::TcpStream) -> String {
    use std::io::Read;
    let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
    loop {
        let text = String::from_utf8_lossy(&got).to_lowercase();
        let len = text.split("content-length:").nth(1).and_then(|l| l.lines().next()).and_then(|l| l.trim().parse::<usize>().ok()).unwrap_or(0);
        if text.find("\r\n\r\n").is_some_and(|end| got.len() >= end + 4 + len) {
            return text;
        }
        match s.read(&mut buf) {
            Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
            _ => return text,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Duration,
    };

    use super::*;

    // A server on 127.0.0.1 that answers each connection with the next reply (None: reads the request, never answers)
    fn server(replies: Vec<Option<&'static str>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/v1/x?y=1", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for reply in replies {
                let Ok((mut s, _)) = listener.accept() else { return };
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                match reply {
                    Some(r) => {
                        let _ = s.write_all(r.as_bytes());
                    }
                    None => std::thread::sleep(Duration::from_secs(20)),
                }
            }
        });
        url
    }

    // A server on 127.0.0.1 that answers with `head`, then sends a body without end until the client goes
    fn flood(head: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            let Ok((mut s, _)) = listener.accept() else { return };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = s.write_all(head.as_bytes());
            let chunk = [b'x'; CHUNK];
            while s.write_all(&chunk).is_ok() {}
        });
        url
    }

    #[test]
    fn an_endless_error_body_is_cut_at_a_megabyte() {
        let url = flood("HTTP/1.1 500 Internal Server Error\r\nConnection: close\r\n\r\n");
        let req = Request { deadline: Some(Instant::now() + Duration::from_secs(10)), ..Request::new("GET", &url) };
        let r = send(&req, None).unwrap();
        assert_eq!((r.status, r.body.len()), (500, 1 << 20));
    }

    #[test]
    fn a_body_past_max_body_is_an_error() {
        let url = flood("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        let req = Request { deadline: Some(Instant::now() + Duration::from_secs(10)), max_body: 100_000, ..Request::new("GET", &url) };
        assert_eq!(send(&req, None).unwrap_err(), Error::TooLarge);
        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
        let url = server(vec![Some(ok), Some(ok)]);
        assert_eq!(send(&Request { max_body: 5, ..Request::new("GET", &url) }, None).unwrap().text(), "hello");
        assert_eq!(send(&Request { max_body: 4, ..Request::new("GET", &url) }, None).unwrap_err(), Error::TooLarge);
    }

    #[test]
    fn streams_a_body_into_the_sink() {
        let url = server(vec![Some("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 22\r\n\r\ndata: one\n\ndata: two\n\n")]);
        let mut events = Vec::new();
        let mut sse = pure::SseParser::default();
        let mut sink = |b: &[u8]| events.extend(sse.feed(b).into_iter().map(|e| e.data));
        let r = send(&Request::new("POST", &url), Some(&mut sink)).unwrap();
        assert_eq!((r.status, r.header("content-type"), r.body.len()), (200, Some("text/event-stream"), 0));
        assert_eq!(events, ["one", "two"]);
    }

    #[test]
    fn cancel_ends_a_waiting_request() {
        let url = server(vec![None]);
        let token = CancelToken::new();
        let t = token.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            t.cancel();
        });
        let start = Instant::now();
        let req = Request { cancel: Some(&token), ..Request::new("GET", &url) };
        assert_eq!(send(&req, None).unwrap_err(), Error::Cancelled);
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        // Cancelled already: nothing is sent
        assert_eq!(send(&req, None).unwrap_err(), Error::Cancelled);
    }

    #[test]
    fn the_deadline_ends_a_waiting_request() {
        let url = server(vec![None]);
        let start = Instant::now();
        let req = Request { deadline: Some(Instant::now() + Duration::from_millis(500)), ..Request::new("GET", &url) };
        assert_eq!(send(&req, None).unwrap_err(), Error::Deadline);
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn retry_after_is_read() {
        let busy = "HTTP/1.1 503 Service Unavailable\r\nretry-after: 0\r\nContent-Length: 4\r\n\r\nbusy";
        let url = server(vec![Some(busy)]);
        let r = send(&Request::new("GET", &url), None).unwrap();
        assert_eq!((r.status, r.retry_after(), r.text()), (503, Some(0), "busy".to_string()));
    }

    #[test]
    fn redirects_are_never_followed() {
        let moved = "HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let url = server(vec![Some(moved)]);
        let r = send(&Request::new("GET", &url), None).unwrap();
        assert_eq!((r.status, r.header("location")), (302, Some("/elsewhere")));
    }

    #[test]
    fn errors_keep_their_body() {
        let url = server(vec![Some("HTTP/1.1 400 Bad Request\r\nContent-Length: 13\r\n\r\n{\"error\":\"x\"}")]);
        let mut sink = |_: &[u8]| panic!("an error body isn't streamed");
        let r = send(&Request::new("GET", &url), Some(&mut sink)).unwrap();
        assert_eq!((r.status, r.text()), (400, "{\"error\":\"x\"}".to_string()));
        assert_eq!(send(&Request::new("GET", "ftp://example.com/"), None).unwrap_err(), Error::BadUrl);
    }
}
