//! `serve` end to end: build `tests/serve/app.ouro`, run it, talk HTTP to it,
//! stop it with Ctrl-C (SIGINT) and check the cleanup.
//!
//! The program builds into the shared target directory (`OURO_TARGET_DIR`,
//! or `~/repos/ouro-target`). A watchdog kills the program after 60 seconds,
//! so a hang fails the test instead of stalling it.
#![cfg(unix)]

mod common;

use common::{repo_root, text};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn target_dir() -> String {
    std::env::var("OURO_TARGET_DIR").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        format!("{home}/repos/ouro-target")
    })
}

/// Sends `request` and returns the whole response.
fn exchange(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("timeout");
    stream.write_all(request.as_bytes()).expect("send");
    let mut out: Vec<u8> = Vec::new();
    // The server closes the connection after answering; a reset after the
    // response is fine.
    let _ = stream.read_to_end(&mut out);
    text(&out)
}

fn kill_after(pid: u32, secs: u64) -> mpsc::Sender<()> {
    let (done, wait) = mpsc::channel::<()>();
    thread::spawn(move || {
        if wait.recv_timeout(Duration::from_secs(secs)).is_err() {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
    });
    done
}

fn stop(child: &Child) {
    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill");
    assert!(status.success(), "kill -INT failed");
}

#[test]
fn serves_requests_and_cleans_up_on_ctrl_c() {
    let root = repo_root();
    let exe = std::env::temp_dir().join(format!("ouro-serve-test-{}", std::process::id()));
    let build = Command::new(env!("CARGO_BIN_EXE_ouro"))
        .args(["build", "tests/serve/app.ouro", "-o"])
        .arg(&exe)
        .current_dir(&root)
        .env("OURO_TARGET_DIR", target_dir())
        .output()
        .expect("run ouro build");
    assert!(build.status.success(), "{}", text(&build.stderr));

    let mut child = Command::new(&exe)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the program");
    let watchdog = kill_after(child.id(), 60);
    let mut lines = BufReader::new(child.stdout.take().expect("stdout")).lines();

    let mut seen: Vec<String> = Vec::new();
    let port: u16 = loop {
        let line = lines
            .next()
            .unwrap_or_else(|| panic!("the program ended before listening: {seen:?}"))
            .expect("read stdout");
        if let Some(rest) = line.strip_prefix("listening on http://127.0.0.1:") {
            break rest.trim().parse().expect("a port number");
        }
        seen.push(line);
    };

    let ok = exchange(
        port,
        "POST /things/actions/show HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
    );
    assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
    assert!(ok.ends_with("{\"n\": 4}"), "{ok}");

    let big = exchange(
        port,
        "POST /things/actions/show HTTP/1.1\r\nHost: x\r\nContent-Length: 2000000\r\n\r\n",
    );
    assert!(big.starts_with("HTTP/1.1 413"), "{big}");

    stop(&child);
    seen.extend(lines.map(|l| l.expect("read stdout")));
    let status = child.wait().expect("wait");
    let _ = watchdog.send(());
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .expect("stderr")
        .read_to_string(&mut stderr)
        .expect("read stderr");
    let _ = std::fs::remove_file(&exe);

    assert!(status.success(), "{status:?}: {stderr}");
    assert_eq!(
        seen.iter().filter(|l| *l == "setup pool").count(),
        1,
        "{seen:?}"
    );
    assert_eq!(seen.last().map(String::as_str), Some("stopped"), "{seen:?}");
    assert_eq!(
        seen.iter().rev().nth(1).map(String::as_str),
        Some("cleanup pool ok"),
        "{seen:?}"
    );
}
