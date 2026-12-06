use super::*;
use std::net::SocketAddr;
use std::sync::Arc;
use std::thread::JoinHandle;

type Seen = Arc<std::sync::Mutex<Vec<(String, String, Vec<(String, String)>, String)>>>;

struct Running {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    seen: Seen,
}

fn start(limits: Limits) -> Running {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = Arc::new(AtomicBool::new(false));
    let seen: Seen = Arc::default();
    let (stop2, seen2) = (stop.clone(), seen.clone());
    let thread = std::thread::spawn(move || {
        let mut handler = |method: &str, path: &str, headers: &[(String, String)], body: &str| {
            seen2.lock().expect("lock").push((
                method.to_string(),
                path.to_string(),
                headers.to_vec(),
                body.to_string(),
            ));
            (200, "{\"ok\":true}".to_string())
        };
        serve_on(&listener, &limits, &stop2, &mut handler);
    });
    Running {
        addr,
        stop,
        thread,
        seen,
    }
}

impl Running {
    fn finish(self) -> Seen {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.join().expect("join");
        self.seen
    }
}

fn exchange(addr: SocketAddr, request: &[u8]) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.write_all(request).expect("write");
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out);
    out
}

#[test]
fn passes_request_to_handler() {
    let server = start(Limits::default());
    let reply = exchange(
        server.addr,
        b"POST /posts HTTP/1.1\r\nHost: x\r\nX-Token: abc\r\nContent-Length: 5\r\n\r\nhello",
    );
    assert!(reply.starts_with("HTTP/1.1 200 OK\r\n"), "{reply}");
    assert!(reply.contains("Content-Length: 11\r\n"));
    assert!(reply.contains("Connection: close\r\n"));
    assert!(reply.contains("Content-Type: application/json\r\n"));
    assert!(reply.ends_with("\r\n\r\n{\"ok\":true}"));
    let seen = server.finish();
    let seen = seen.lock().expect("lock");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "POST");
    assert_eq!(seen[0].1, "/posts");
    assert!(seen[0]
        .2
        .contains(&("X-Token".to_string(), "abc".to_string())));
    assert_eq!(seen[0].3, "hello");
}

#[test]
fn removes_query_string() {
    let server = start(Limits::default());
    let reply = exchange(server.addr, b"GET /posts?page=2&q=a HTTP/1.1\r\n\r\n");
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    let seen = server.finish();
    assert_eq!(seen.lock().expect("lock")[0].1, "/posts");
}

#[test]
fn chunked_is_length_required() {
    let server = start(Limits::default());
    let reply = exchange(
        server.addr,
        b"POST /a HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
    );
    assert!(
        reply.starts_with("HTTP/1.1 411 Length Required\r\n"),
        "{reply}"
    );
    assert!(reply.contains("Content-Length: 0\r\n"));
    assert!(!reply.contains("Content-Type"));
    assert!(server.finish().lock().expect("lock").is_empty());
}

#[test]
fn oversized_body_is_rejected_unread() {
    let limits = Limits {
        max_body_bytes: 10,
        ..Limits::default()
    };
    let server = start(limits);
    let reply = exchange(
        server.addr,
        b"POST /a HTTP/1.1\r\nContent-Length: 11\r\n\r\n",
    );
    assert!(
        reply.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
        "{reply}"
    );
    assert!(server.finish().lock().expect("lock").is_empty());
}

#[test]
fn oversized_headers_are_rejected() {
    let limits = Limits {
        max_header_bytes: 256,
        ..Limits::default()
    };
    let server = start(limits);
    let mut request = b"GET /a HTTP/1.1\r\nX-Big: ".to_vec();
    request.extend(std::iter::repeat_n(b'a', 1000));
    request.extend_from_slice(b"\r\n\r\n");
    let reply = exchange(server.addr, &request);
    assert!(reply.starts_with("HTTP/1.1 431 "), "{reply}");
    assert!(server.finish().lock().expect("lock").is_empty());
}

#[test]
fn garbage_request_line_is_bad_request() {
    let server = start(Limits::default());
    let reply = exchange(server.addr, b"hello there\r\n\r\n");
    assert!(reply.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{reply}");
    let reply = exchange(server.addr, b"GET /a HTTP/1.1\r\nno colon here\r\n\r\n");
    assert!(reply.starts_with("HTTP/1.1 400 "), "{reply}");
    let reply = exchange(server.addr, b"GET /a HTTP/1.1\r\nContent-Length: x\r\n\r\n");
    assert!(reply.starts_with("HTTP/1.1 400 "), "{reply}");
    assert!(server.finish().lock().expect("lock").is_empty());
}

#[test]
fn slow_client_times_out_and_server_survives() {
    let limits = Limits {
        timeout: Duration::from_millis(200),
        ..Limits::default()
    };
    let server = start(limits);
    let mut slow = TcpStream::connect(server.addr).expect("connect");
    slow.write_all(b"GET /a HTTP/1.1\r\nHost:").expect("write");
    let mut out = String::new();
    let _ = slow.read_to_string(&mut out);
    assert!(out.starts_with("HTTP/1.1 408 Request Timeout\r\n"), "{out}");
    let reply = exchange(server.addr, b"GET /a HTTP/1.1\r\n\r\n");
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    server.finish();
}

#[test]
fn stop_flag_ends_the_loop() {
    let server = start(Limits::default());
    server.finish();
}

#[test]
fn reasons_cover_the_common_statuses() {
    for status in [
        200, 201, 204, 400, 401, 403, 404, 405, 408, 409, 411, 413, 422, 431, 500,
    ] {
        assert_ne!(reason(status), "Unknown", "{status}");
    }
}

#[cfg(unix)]
#[test]
fn sigint_sets_the_static_stop_flag() {
    extern "C" {
        fn raise(sig: i32) -> i32;
    }
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    STOP.store(false, Ordering::SeqCst);
    sigint::install();
    let thread = std::thread::spawn(move || {
        let mut handler = |_: &str, _: &str, _: &[(String, String)], _: &str| (200, String::new());
        serve_on(&listener, &Limits::default(), &STOP, &mut handler);
    });
    std::thread::sleep(Duration::from_millis(100));
    // The handler resets SIGINT to the default, so raise exactly once.
    // SAFETY: plain libc call; the handler is installed above.
    unsafe {
        raise(2);
    }
    thread.join().expect("join");
    assert!(STOP.load(Ordering::SeqCst));
    STOP.store(false, Ordering::SeqCst);
}
