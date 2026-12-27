//! One short-lived loopback session. Only static assets are public. The session
//! key lives in the URL fragment, never in an HTTP target, cookie or log.
use crate::store::Store;
use anyhow::Result;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

const IDLE: Duration = Duration::from_secs(30 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CLIENTS: usize = 16;
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 256 * 1024;
const JSON: &str = "application/json";

pub fn run(store: &Store, no_open: bool) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let session = Session::new(&listener)?;
    let url = format!("{}/#{}", session.origin, session.key);
    println!("{url}");
    io::stdout().flush()?;
    if !no_open && !open_url(&url) {
        eprintln!("上のアドレスをこのPCのブラウザで開いてください。");
    }
    serve(listener, session, |api| {
        super::handle(store, &api.action, &api.args)
    })
}

#[cfg(windows)]
fn open_url(url: &str) -> bool {
    use std::ptr::null;
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    let wide: Vec<u16> = url.encode_utf16().chain([0]).collect();
    // SAFETY: wide contains a terminated, internally generated loopback URL.
    // ShellExecute uses its default operation, without invoking a shell command.
    unsafe { ShellExecuteW(0, null(), wide.as_ptr(), null(), null(), 1) > 32 }
}

#[cfg(not(windows))]
fn open_url(_: &str) -> bool {
    false
}

struct Session {
    host: String,
    origin: String,
    key: String,
}

impl Session {
    fn new(listener: &TcpListener) -> io::Result<Self> {
        let host = listener.local_addr()?.to_string();
        // Two independent 80-bit random suffixes. Do not rely on ULID time bits.
        let key = format!("{}{}", ulid::Ulid::new(), ulid::Ulid::new());
        Ok(Self {
            origin: format!("http://{host}"),
            host,
            key,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Api {
    action: String,
    #[serde(default = "empty_args")]
    args: Value,
}

fn empty_args() -> Value {
    json!({})
}

enum Request {
    Asset(&'static str, &'static str),
    Call(Api),
}

const BAD: &str = "400 Bad Request";
const DENIED: &str = "403 Forbidden";
const LARGE: &str = "413 Payload Too Large";

fn header<'a>(
    headers: &[httparse::Header<'a>],
    name: &str,
) -> Result<Option<&'a str>, &'static str> {
    let mut matches = headers.iter().filter(|h| h.name.eq_ignore_ascii_case(name));
    let Some(first) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(BAD);
    }
    Ok(Some(std::str::from_utf8(first.value).map_err(|_| BAD)?))
}

/// One request per connection. Reject ambiguous framing, absolute targets,
/// cross-site requests, and duplicate security headers before parsing the body.
fn parse(bytes: &[u8], session: &Session) -> Result<Option<Request>, &'static str> {
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut request = httparse::Request::new(&mut headers);
    let head = match request.parse(bytes).map_err(|_| BAD)? {
        httparse::Status::Partial if bytes.len() < MAX_HEAD => return Ok(None),
        httparse::Status::Complete(n) if n <= MAX_HEAD => n,
        _ => return Err(LARGE),
    };
    let h = request.headers;
    if request.version != Some(1) || header(h, "transfer-encoding")?.is_some() {
        return Err(BAD);
    }
    let origin = header(h, "origin")?;
    if header(h, "host")? != Some(&session.host)
        || origin.is_some_and(|o| o != session.origin)
        || header(h, "sec-fetch-site")?.is_some_and(|site| !matches!(site, "same-origin" | "none"))
    {
        return Err(DENIED);
    }
    let size = header(h, "content-length")?.unwrap_or("0");
    if !size.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD);
    }
    let size: usize = size.parse().map_err(|_| BAD)?;
    if size > MAX_BODY {
        return Err(LARGE);
    }
    if bytes.len() > head + size {
        return Err(BAD);
    }
    match (request.method, request.path) {
        (Some("GET"), Some(path)) if size == 0 => Ok(Some(match path {
            "/" => Request::Asset("text/html", include_str!("index.html")),
            "/app.css" => Request::Asset("text/css", concat!(include_str!("app.css"),"\n",include_str!("forecast.css"),
                "\n",include_str!("report.css"),"\n",include_str!("insights.css"),"\n",include_str!("decisions.css"),
                "\n",include_str!("jobs.css"),"\n",include_str!("day.css"),"\n",include_str!("keys.css"))),
            "/app.js" => Request::Asset("text/javascript", concat!(
                include_str!("app.js"), "\n", include_str!("entry.js"), "\n", include_str!("carry.js"), "\n",
                include_str!("replies.js"), "\n", include_str!("deliveries.js"), "\n",
                include_str!("requirements.js"), "\n", include_str!("calendar.js"), "\n",
                include_str!("impact.js"), "\n", include_str!("brief.js"), "\n",
                include_str!("resume.js"), "\n", include_str!("forecast.js"), "\n",
                include_str!("report_changes.js"), "\n", include_str!("report.js"),
                "\n",include_str!("insights.js"), "\n",include_str!("timing.js"), "\n", include_str!("decisions.js"),
                "\n", include_str!("jobs.js"), "\n", include_str!("day.js"), "\n", include_str!("keys.js")
            )),
            _ => return Err("404 Not Found"),
        })),
        (Some("POST"), Some("/api")) => {
            if origin != Some(&session.origin) || header(h, "x-dayloop-key")? != Some(&session.key)
            {
                return Err(DENIED);
            }
            let content_type = header(h, "content-type")?.unwrap_or("");
            if !content_type
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case(JSON)
            {
                return Err("415 Unsupported Media Type");
            }
            if bytes.len() < head + size {
                return Ok(None);
            }
            let call: Api = serde_json::from_slice(&bytes[head..]).map_err(|_| BAD)?;
            if call.action.is_empty() || !call.args.is_object() {
                return Err(BAD);
            }
            Ok(Some(Request::Call(call)))
        }
        _ => Err("404 Not Found"),
    }
}

fn reply(mut stream: TcpStream, status: &str, mime: &str, body: &str) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {mime}; charset=utf-8\r\n\
        Content-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\
        X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n\
        Cross-Origin-Resource-Policy: same-origin\r\nCross-Origin-Opener-Policy: same-origin\r\n\
        Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; \
        font-src 'self'; img-src 'self' data:; connect-src 'self'; form-action 'none'; \
        base-uri 'none'; frame-ancestors 'none'\r\n\r\n", body.len())?;
    stream.write_all(body.as_bytes())
}

struct Client {
    stream: TcpStream,
    accepted: Instant,
    bytes: Vec<u8>,
}

impl Client {
    fn poll(&mut self, session: &Session) -> Result<Option<Request>, &'static str> {
        if self.accepted.elapsed() >= REQUEST_TIMEOUT {
            return Err("408 Request Timeout");
        }
        let mut chunk = [0; 8192];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(BAD),
                Ok(n) => self.bytes.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(_) => return Err(BAD),
            }
            if let Some(req) = parse(&self.bytes, session)? {
                return Ok(Some(req));
            }
        }
    }
}

/// Keep SQLite access serial while tolerating browser preconnects that have
/// opened a socket but have not sent any request yet.
fn serve(
    listener: TcpListener,
    session: Session,
    dispatch: impl Fn(Api) -> Result<Value>,
) -> Result<()> {
    listener.set_nonblocking(true)?;
    let mut clients = Vec::new();
    let mut active = Instant::now();
    while active.elapsed() < IDLE {
        while clients.len() < MAX_CLIENTS {
            match listener.accept() {
                Ok((stream, addr)) if addr.ip().is_loopback() => {
                    stream.set_nonblocking(true)?;
                    clients.push(Client {
                        stream,
                        bytes: Vec::new(),
                        accepted: Instant::now(),
                    });
                }
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        let mut i = 0;
        while i < clients.len() {
            let req = clients[i].poll(&session);
            if matches!(req, Ok(None)) {
                i += 1;
                continue;
            }
            let stream = clients.swap_remove(i).stream;
            // A closed tab or malformed request must not terminate the server.
            match req {
                Ok(Some(Request::Asset(mime, body))) => {
                    let _ = reply(stream, "200 OK", mime, body);
                }
                Ok(Some(Request::Call(api))) => {
                    if api.action == "shutdown" {
                        let _ = reply(stream, "200 OK", JSON, r#"{"ok":true}"#);
                        return Ok(());
                    }
                    // Refreshes explicitly requested by the person count.
                    // Polling from an abandoned tab must not renew a session.
                    let user_action = !matches!(api.action.as_str(), "snapshot" | "reminder_status");
                    let output = dispatch(api).unwrap_or_else(|e| json!({"error":e.to_string()}));
                    let _ = reply(stream, "200 OK", JSON, &output.to_string());
                    if user_action {
                        active = Instant::now();
                    }
                }
                Err(status) => {
                    let _ = reply(
                        stream,
                        status,
                        JSON,
                        r#"{"error":"リクエストを受け付けられません"}"#,
                    );
                }
                Ok(None) => unreachable!(),
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session {
            host: "127.0.0.1:12345".into(),
            origin: "http://127.0.0.1:12345".into(),
            key: "example-session".into(),
        }
    }

    fn post(s: &Session, body: &str) -> String {
        format!(
            "POST /api HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nX-Dayloop-Key: {}\r\n\
            Content-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
            s.host,
            s.origin,
            s.key,
            body.len()
        )
    }

    #[test]
    fn partial_headers_and_split_utf8_do_not_dispatch_early() {
        let s = session();
        let raw = post(&s, r#"{"action":"add_task","args":{"title":"下書き"}}"#);
        for n in 0..raw.len() {
            assert!(matches!(parse(&raw.as_bytes()[..n], &s), Ok(None)));
        }
        let Some(Request::Call(call)) = parse(raw.as_bytes(), &s).unwrap() else {
            panic!()
        };
        assert_eq!(call.action, "add_task");
        assert_eq!(call.args["title"], "下書き");
    }

    #[test]
    fn only_the_local_page_with_its_session_key_can_call_the_api() {
        let s = session();
        let raw = post(&s, r#"{"action":"shutdown"}"#);
        for request in [
            raw.replace("Host: 127.0.0.1", "Host: localhost"),
            raw.replace("Origin: http://127.0.0.1", "Origin: http://localhost"),
            raw.replace("Origin:", "Ignored:"),
            raw.replace("X-Dayloop-Key:", "Ignored:"),
            raw.replace("example-session", "wrong-key"),
            raw.replace("Origin:", "Origin: null\r\nOrigin:"),
            raw.replace("Host:", "Host: 127.0.0.1:12345\r\nhost:"),
            raw.replace("Host:", "Sec-Fetch-Site: cross-site\r\nHost:"),
            raw.replace("/api ", "/api?key=example-session "),
            raw.replace("application/json", "text/plain"),
            raw.replace(
                "Content-Length:",
                "Transfer-Encoding: chunked\r\nContent-Length:",
            ),
            raw.replace("Content-Length:", "Content-Length: 0\r\nContent-Length:"),
            format!("{raw}{raw}"),
            post(&s, r#"{"action":"add_task","args":[]}"#),
            post(&s, r#"{"action":"","args":{}}"#),
            post(&s, "invalid"),
        ] {
            assert!(parse(request.as_bytes(), &s).is_err());
        }
    }

    #[test]
    fn request_limits_and_static_allowlist() {
        let s = session();
        let head = format!(
            "GET / HTTP/1.1\r\nHost: {}\r\nX: {}",
            s.host,
            "x".repeat(MAX_HEAD)
        );
        assert!(matches!(parse(head.as_bytes(), &s), Err(LARGE)));
        let body = post(&s, "").replace(
            "Content-Length: 0",
            &format!("Content-Length: {}", MAX_BODY + 1),
        );
        assert!(matches!(parse(body.as_bytes(), &s), Err(LARGE)));
        for path in [
            "/",
            "/app.css",
            "/app.js",
            "/dayloop.db",
            "/../config.toml",
            "/api",
        ] {
            let get = format!("GET {path} HTTP/1.1\r\nHost: {}\r\n\r\n", s.host);
            assert_eq!(
                matches!(parse(get.as_bytes(), &s), Ok(Some(Request::Asset(_, _)))),
                matches!(path, "/" | "/app.css" | "/app.js")
            );
        }
    }

    #[test]
    fn local_socket_handles_preconnect_then_shuts_down_explicitly() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let s = Session::new(&listener).unwrap();
        let address = listener.local_addr().unwrap();
        let call = post(&s, r#"{"action":"view","args":{"key":5}}"#);
        let stop = post(&s, r#"{"action":"shutdown"}"#);
        let _idle = TcpStream::connect(address).unwrap();
        let thread = std::thread::spawn(move || {
            serve(listener, s, |api| {
                assert_eq!(api.action, "view");
                Ok(api.args)
            })
        });
        let send = |message: &str| {
            let mut c = TcpStream::connect(address).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            c.write_all(message.as_bytes()).unwrap();
            let mut response = String::new();
            c.read_to_string(&mut response).unwrap();
            response
        };
        let response = send(&call);
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Cache-Control: no-store"));
        assert!(response.contains("frame-ancestors 'none'"));
        assert!(response.contains("Referrer-Policy: no-referrer"));
        assert!(!response.contains("Access-Control-Allow-Origin"));
        assert!(response.ends_with(r#"{"key":5}"#));
        assert!(send(&stop).ends_with(r#"{"ok":true}"#));
        thread.join().unwrap().unwrap();
    }
}
