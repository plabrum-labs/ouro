//! A small HTTP/1.1 server: one request per connection, handled one at a
//! time. [`serve_on`] runs the accept loop on a listener the caller owns, so
//! tests can drive it directly.
//!
//! The server answers malformed or oversized requests itself (400, 408, 411,
//! 413, 431) with empty bodies. Everything else goes to the handler, which
//! returns a status and a body.

use crate::Loc;
use std::io::{self, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::Duration;

/// Size and time limits for one connection.
pub struct Limits {
    /// Largest accepted request line plus headers, in bytes (431 above it).
    pub max_header_bytes: usize,
    /// Largest accepted body, checked against `Content-Length` (413 above it).
    pub max_body_bytes: usize,
    /// Read and write timeout for a connection.
    pub timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_header_bytes: 16 * 1024,
            max_body_bytes: 1024 * 1024,
            timeout: Duration::from_secs(10),
        }
    }
}

/// The handler: method, path (query string removed), headers as sent, body.
pub type Handler<'a> = dyn FnMut(&str, &str, &[(String, String)], &str) -> (u16, String) + 'a;

/// The reason phrase for a status code.
pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        _ => "Unknown",
    }
}

/// Accepts connections until `stop` is set, answering each through `handler`.
/// A failure on one connection never ends the loop.
pub fn serve_on(
    listener: &TcpListener,
    limits: &Limits,
    stop: &AtomicBool,
    handler: &mut Handler<'_>,
) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = handle_connection(stream, limits, handler);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                sleep(Duration::from_millis(50));
            }
            Err(_) => sleep(Duration::from_millis(50)),
        }
    }
}

/// Set by the SIGINT handler; [`serve`] stops once it is true.
static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
mod sigint {
    use super::STOP;
    use std::sync::atomic::Ordering;

    const SIGINT: i32 = 2;
    const SIG_DFL: usize = 0;

    extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }

    extern "C" fn on_sigint(_sig: i32) {
        STOP.store(true, Ordering::SeqCst);
        // A second Ctrl-C kills the process. `signal` is async-signal-safe
        // enough for this on the platforms we support.
        // SAFETY: restoring the default action for SIGINT.
        unsafe {
            signal(SIGINT, SIG_DFL);
        }
    }

    /// Route SIGINT to the stop flag, once.
    pub fn install() {
        // SAFETY: the handler only touches an atomic and calls `signal`.
        unsafe {
            signal(SIGINT, on_sigint as extern "C" fn(i32) as usize);
        }
    }
}

#[cfg(not(unix))]
mod sigint {
    pub fn install() {}
}

/// Binds 127.0.0.1:`port` (0 picks a free port), prints where it listens,
/// and serves until Ctrl-C. Traps at `loc` if the port is out of range or
/// cannot be bound.
pub fn serve(port: i64, loc: &Loc, handler: &mut Handler<'_>) {
    let Ok(port) = u16::try_from(port) else {
        crate::trap(&format!("port {port} is not between 0 and 65535"), loc);
    };
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(error) => crate::trap(&format!("cannot listen on port {port}: {error}"), loc),
    };
    let actual = listener.local_addr().map_or(port, |addr| addr.port());
    println!("listening on http://127.0.0.1:{actual}");
    let _ = io::stdout().flush();
    sigint::install();
    serve_on(&listener, &Limits::default(), &STOP, handler);
}

/// A request the server could not accept, as the status it answers with.
struct Reject(u16);

/// A parsed request head.
struct Head {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

fn handle_connection(
    mut stream: TcpStream,
    limits: &Limits,
    handler: &mut Handler<'_>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(limits.timeout))?;
    stream.set_write_timeout(Some(limits.timeout))?;
    let (status, body) = match read_request(&mut stream, limits) {
        Ok(Some((head, body))) => handler(&head.method, &head.path, &head.headers, &body),
        Ok(None) => return Ok(()),
        Err(Reject(status)) => (status, String::new()),
    };
    write_response(&mut stream, status, &body)
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn read_failure(error: &io::Error) -> Reject {
    Reject(if is_timeout(error) { 408 } else { 400 })
}

/// Reads one request. `Ok(None)` means the client sent nothing and left.
fn read_request(stream: &mut TcpStream, limits: &Limits) -> Result<Option<(Head, String)>, Reject> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if buf.len() > limits.max_header_bytes {
            return Err(Reject(431));
        }
        match stream.read(&mut chunk) {
            Ok(0) if buf.is_empty() => return Ok(None),
            Ok(0) => return Err(Reject(400)),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(read_failure(&error)),
        }
    };
    if end + 4 > limits.max_header_bytes {
        return Err(Reject(431));
    }
    let head_text = std::str::from_utf8(&buf[..end]).map_err(|_| Reject(400))?;
    let head = parse_head(head_text)?;
    if head
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("transfer-encoding"))
    {
        return Err(Reject(411));
    }
    let length = content_length(&head.headers)?;
    if length > limits.max_body_bytes {
        return Err(Reject(413));
    }
    let mut body: Vec<u8> = buf[end + 4..].to_vec();
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Reject(400)),
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(read_failure(&error)),
        }
    }
    body.truncate(length);
    let body = String::from_utf8(body).map_err(|_| Reject(400))?;
    Ok(Some((head, body)))
}

fn parse_head(text: &str) -> Result<Head, Reject> {
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let parts: Vec<&str> = request_line.split(' ').collect();
    let [method, target, version] = parts[..] else {
        return Err(Reject(400));
    };
    if method.is_empty()
        || !method.bytes().all(|b| b.is_ascii_uppercase())
        || !target.starts_with('/')
        || !version.starts_with("HTTP/1.")
    {
        return Err(Reject(400));
    }
    let path = target.split(['?', '#']).next().unwrap_or(target);
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(Reject(400));
        };
        if name.is_empty()
            || name
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return Err(Reject(400));
        }
        headers.push((name.to_string(), value.trim().to_string()));
    }
    Ok(Head {
        method: method.to_string(),
        path: path.to_string(),
        headers,
    })
}

/// The `Content-Length` value, 0 when absent.
fn content_length(headers: &[(String, String)]) -> Result<usize, Reject> {
    let mut found: Option<usize> = None;
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("content-length") {
            continue;
        }
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Reject(400));
        }
        let parsed: usize = value.parse().map_err(|_| Reject(413))?;
        if found.is_some_and(|previous| previous != parsed) {
            return Err(Reject(400));
        }
        found = Some(parsed);
    }
    Ok(found.unwrap_or(0))
}

fn write_response(stream: &mut TcpStream, status: u16, body: &str) -> io::Result<()> {
    let mut out = format!(
        "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reason(status),
        body.len()
    );
    if !body.is_empty() {
        out.push_str("Content-Type: application/json\r\n");
    }
    out.push_str("\r\n");
    out.push_str(body);
    stream.write_all(out.as_bytes())?;
    stream.flush()
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
