//! A small, dependency-free HTTP/1.1 server: one thread per connection, optional TLS.
//!
//! It does exactly what 0BIDII's local servers need and nothing more:
//! fixed-length request bodies (no chunked uploads), `Expect: 100-continue`,
//! keep-alive, and streaming responses (Server-Sent Events) that are flushed as
//! they're written. Handlers are plain functions from [`Request`] to [`Response`].

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;

// ---------------------------------------------------------------------------
// Request / response
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    /// The raw request target, e.g. `/api/records?q=oil`.
    pub target: String,
    pub version: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub peer: Option<SocketAddr>,
    /// Arrived over TLS.
    pub tls: bool,
}

impl Request {
    /// First header with this name (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// Path without the query string (still percent-encoded).
    pub fn path(&self) -> &str {
        self.target.split(['?', '#']).next().unwrap_or("/")
    }

    /// Raw query string, if any.
    pub fn query_string(&self) -> &str {
        match self.target.split_once('?') {
            Some((_, q)) => q.split('#').next().unwrap_or(""),
            None => "",
        }
    }

    /// Decoded query parameters. When a key repeats, the last value wins.
    pub fn query(&self) -> HashMap<String, String> {
        parse_query(self.query_string())
    }

    /// Content-Type without parameters, lowercased.
    pub fn content_type(&self) -> String {
        self.header("Content-Type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase()
    }
}

/// Parse `a=1&b=two%20words`. `+` means space, like browsers send it.
pub fn parse_query(q: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for pair in q.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        out.insert(percent_decode(&k.replace('+', " ")), percent_decode(&v.replace('+', " ")));
    }
    out
}

/// Percent-decode, keeping invalid escapes as they are. Bad UTF-8 becomes U+FFFD.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encode everything except unreserved characters (like Python's `quote(s, safe="/")`).
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || b"-._~/".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

pub type StreamFn = Box<dyn FnOnce(&mut dyn Write) -> io::Result<()> + Send>;

pub enum Body {
    Bytes(Vec<u8>),
    /// Written after the headers, then the connection closes. Each write is flushed by the caller.
    Stream(StreamFn),
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

impl Response {
    pub fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Response { status, headers: vec![("Content-Type".into(), content_type.into())], body: Body::Bytes(body.into()) }
    }

    pub fn stream(status: u16, content_type: &str, f: StreamFn) -> Self {
        Response { status, headers: vec![("Content-Type".into(), content_type.into())], body: Body::Stream(f) }
    }

    /// A plain-text error, like Python's `send_error`.
    pub fn error(status: u16, message: &str) -> Self {
        let msg = if message.is_empty() { reason(status) } else { message };
        Response::new(status, "text/plain; charset=utf-8", format!("{status} {msg}\n"))
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_string(), value.into()));
        self
    }

    pub fn get_header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn bytes(&self) -> Option<&[u8]> {
        match &self.body {
            Body::Bytes(b) => Some(b),
            Body::Stream(_) => None,
        }
    }
}

pub fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "",
    }
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

pub type Handler = Arc<dyn Fn(Request) -> Response + Send + Sync>;

#[derive(Clone)]
pub struct Options {
    /// Bodies bigger than this get a 413 without being read.
    pub max_body: usize,
    /// Allow several requests per connection (HTTP/1.1).
    pub keep_alive: bool,
    /// Value of the `Server` header.
    pub server_name: String,
    /// How long a connection may sit idle between requests.
    pub idle_timeout: Duration,
    #[cfg(feature = "tls")]
    pub tls: Option<Arc<rustls::ServerConfig>>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            max_body: 64 * 1024,
            keep_alive: true,
            server_name: "zb-httpd".into(),
            idle_timeout: Duration::from_secs(30),
            #[cfg(feature = "tls")]
            tls: None,
        }
    }
}

/// A running server. Dropping it does not stop it; call [`ServerHandle::shutdown`].
pub struct ServerHandle {
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
    accept_thread: Option<thread::JoinHandle<()>>,
    pub active: Arc<AtomicUsize>,
}

impl ServerHandle {
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Stop accepting connections. Requests already being served finish on their own.
    pub fn shutdown(&mut self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        // Unblock accept() with a throwaway connection.
        let wake = if self.addr.ip().is_unspecified() {
            SocketAddr::new(
                if self.addr.is_ipv4() { [127, 0, 0, 1].into() } else { std::net::Ipv6Addr::LOCALHOST.into() },
                self.addr.port(),
            )
        } else {
            self.addr
        };
        let _ = TcpStream::connect_timeout(&wake, Duration::from_millis(500));
        if let Some(t) = self.accept_thread.take() {
            let _ = t.join();
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// Bind and start serving in the background.
pub fn serve(addr: impl ToSocketAddrs, handler: Handler, opts: Options) -> io::Result<ServerHandle> {
    let listener = TcpListener::bind(addr)?;
    serve_listener(listener, handler, opts)
}

pub fn serve_listener(listener: TcpListener, handler: Handler, opts: Options) -> io::Result<ServerHandle> {
    let addr = listener.local_addr()?;
    let stop = Arc::new(AtomicBool::new(false));
    let active = Arc::new(AtomicUsize::new(0));
    let (stop2, active2) = (stop.clone(), active.clone());
    let accept_thread = thread::Builder::new().name(format!("httpd-{}", addr.port())).spawn(move || {
        for conn in listener.incoming() {
            if stop2.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = conn else { continue };
            let (h, o, a) = (handler.clone(), opts.clone(), active2.clone());
            a.fetch_add(1, Ordering::SeqCst);
            let _ = thread::Builder::new().name("httpd-conn".into()).spawn(move || {
                let _ = handle_connection(stream, h, o);
                a.fetch_sub(1, Ordering::SeqCst);
            });
        }
    })?;
    Ok(ServerHandle { addr, stop, accept_thread: Some(accept_thread), active })
}

trait Conn: Read + Write + Send {}
impl<T: Read + Write + Send> Conn for T {}

fn handle_connection(stream: TcpStream, handler: Handler, opts: Options) -> io::Result<()> {
    let peer = stream.peer_addr().ok();
    stream.set_nodelay(true).ok();
    stream.set_read_timeout(Some(opts.idle_timeout))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let raw = stream.try_clone()?;

    #[cfg(feature = "tls")]
    if let Some(cfg) = &opts.tls {
        let conn = rustls::ServerConnection::new(cfg.clone()).map_err(io::Error::other)?;
        let tls = rustls::StreamOwned::new(conn, stream);
        let r = serve_requests(Box::new(tls), peer, true, &handler, &opts);
        let _ = raw.shutdown(Shutdown::Both);
        return r;
    }
    let r = serve_requests(Box::new(stream), peer, false, &handler, &opts);
    let _ = raw.shutdown(Shutdown::Both);
    r
}

fn serve_requests(conn: Box<dyn Conn>, peer: Option<SocketAddr>, tls: bool, handler: &Handler, opts: &Options) -> io::Result<()> {
    let mut reader = BufReader::new(conn);
    loop {
        let head = match read_head(&mut reader) {
            Ok(Some(h)) => h,
            Ok(None) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                write_simple(reader.get_mut(), 400, "Bad request", &opts.server_name)?;
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let (method, target, version, headers) = head;
        let mut req = Request { method, target, version, headers, body: Vec::new(), peer, tls };

        let length: usize = match req.header("Content-Length").map(|v| v.trim().parse::<usize>()) {
            None => 0,
            Some(Ok(n)) => n,
            Some(Err(_)) => {
                write_simple(reader.get_mut(), 400, "Bad Content-Length", &opts.server_name)?;
                return Ok(());
            }
        };
        if req.header("Transfer-Encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
            write_simple(reader.get_mut(), 411, "Send a Content-Length", &opts.server_name)?;
            return Ok(());
        }
        if length > opts.max_body {
            write_simple(reader.get_mut(), 413, "Too big", &opts.server_name)?;
            return Ok(());
        }
        if length > 0 {
            if req.header("Expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
                reader.get_mut().write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
                reader.get_mut().flush()?;
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body)?;
            req.body = body;
        }

        let wants_close = req.header("Connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
        let http11 = req.version == "HTTP/1.1";
        let keep = opts.keep_alive && http11 && !wants_close;
        let is_head = req.method == "HEAD";

        let resp = handler(req);
        let streaming = matches!(resp.body, Body::Stream(_));
        write_response(reader.get_mut(), resp, keep && !streaming, is_head, &opts.server_name)?;
        if !keep || streaming {
            return Ok(());
        }
    }
}

type Head = (String, String, String, Vec<(String, String)>);

fn read_head(r: &mut BufReader<Box<dyn Conn>>) -> io::Result<Option<Head>> {
    let mut lines: Vec<String> = Vec::new();
    let mut total = 0usize;
    loop {
        let mut buf = Vec::new();
        let n = match r.read_until(b'\n', &mut buf) {
            Ok(n) => n,
            Err(e)
                if lines.is_empty()
                    && matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof
                    ) =>
            {
                return Ok(None)
            }
            Err(e) => return Err(e),
        };
        if n == 0 {
            if lines.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "connection closed mid-request"));
        }
        total += n;
        if total > MAX_HEADER_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "headers too large"));
        }
        let line = String::from_utf8_lossy(&buf).trim_end_matches(['\r', '\n']).to_string();
        if line.is_empty() {
            if lines.is_empty() {
                continue; // stray CRLF between requests
            }
            break;
        }
        lines.push(line);
    }
    let mut parts = lines[0].split_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad request line"));
    };
    if !version.starts_with("HTTP/1.") {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "unsupported HTTP version"));
    }
    let mut headers = Vec::new();
    for l in &lines[1..] {
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Ok(Some((method.to_string(), target.to_string(), version.to_string(), headers)))
}

fn write_simple(w: &mut dyn Conn, status: u16, msg: &str, server: &str) -> io::Result<()> {
    write_response(w, Response::error(status, msg), false, false, server)
}

fn write_response(w: &mut dyn Conn, resp: Response, keep_alive: bool, is_head: bool, server: &str) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {} {}\r\nServer: {}\r\n", resp.status, reason(resp.status), server);
    for (k, v) in &resp.headers {
        if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
            continue; // never let a value split the header block
        }
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    match resp.body {
        Body::Bytes(body) => {
            head.push_str(&format!("Content-Length: {}\r\n", body.len()));
            head.push_str(if keep_alive { "Connection: keep-alive\r\n\r\n" } else { "Connection: close\r\n\r\n" });
            w.write_all(head.as_bytes())?;
            if !is_head {
                w.write_all(&body)?;
            }
            w.flush()
        }
        Body::Stream(f) => {
            head.push_str("Connection: close\r\n\r\n");
            w.write_all(head.as_bytes())?;
            w.flush()?;
            if is_head {
                return Ok(());
            }
            let mut fw = FlushingWriter(w);
            f(&mut fw)
        }
    }
}

/// Flushes after every write so streamed events go out immediately.
struct FlushingWriter<'a>(&'a mut dyn Conn);

impl Write for FlushingWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write_all(buf)?;
        self.0.flush()?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_and_decoding() {
        let q = parse_query("filename=..%2F..%2Fevil%20receipt.jpg&a=1&a=2&x=a+b");
        assert_eq!(q["filename"], "../../evil receipt.jpg");
        assert_eq!(q["a"], "2");
        assert_eq!(q["x"], "a b");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_encode("evil receipt.jpg"), "evil%20receipt.jpg");
    }

    #[test]
    fn round_trip_and_keep_alive() {
        let h: Handler = Arc::new(|r: Request| {
            Response::new(200, "text/plain", format!("{} {} {}", r.method, r.path(), String::from_utf8_lossy(&r.body)))
        });
        let mut srv = serve("127.0.0.1:0", h, Options::default()).unwrap();
        let mut s = TcpStream::connect(srv.addr).unwrap();
        s.write_all(
            b"POST /a?b=1 HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\nhiGET /two HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.contains("POST /a hi"), "{out}");
        assert!(out.contains("GET /two "), "{out}");
        srv.shutdown();
    }

    #[test]
    fn too_big_body_is_refused() {
        let h: Handler = Arc::new(|_r: Request| Response::new(200, "text/plain", "ok"));
        let mut srv = serve("127.0.0.1:0", h, Options { max_body: 10, ..Default::default() }).unwrap();
        let mut s = TcpStream::connect(srv.addr).unwrap();
        s.write_all(b"POST / HTTP/1.1\r\nContent-Length: 99\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 413"), "{out}");
        srv.shutdown();
    }
}
