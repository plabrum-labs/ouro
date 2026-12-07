//! The language server, driven over JSON-RPC through the real `ouro lsp`
//! binary, plus a no-panic sweep of the analysis entry points over every
//! prefix of every fixture.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use serde_json::{json, Value};

const TIMEOUT: Duration = Duration::from_secs(20);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

/// A running `ouro lsp` with a reader thread that decodes its output.
struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    incoming: Receiver<Value>,
    next_id: i64,
}

impl Client {
    fn start() -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ouro"))
            .arg("lsp")
            .env("OURO_TEST_LIBRARY", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("failed to start `ouro lsp`");
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                let mut length = None;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.strip_prefix("Content-Length: ") {
                        length = Some(v.parse::<usize>().unwrap());
                    }
                }
                let mut body = vec![0; length.expect("no Content-Length")];
                r.read_exact(&mut body).unwrap();
                if tx.send(serde_json::from_slice(&body).unwrap()).is_err() {
                    return;
                }
            }
        });
        let stdin = child.stdin.take();
        Client {
            child,
            stdin,
            incoming: rx,
            next_id: 0,
        }
    }

    fn send_raw(&mut self, body: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str, params: Value) {
        let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.send_raw(&msg.to_string());
    }

    /// Send a request and return its response (the whole message).
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send_raw(&msg.to_string());
        self.recv_until(|m| m["id"] == json!(id))
    }

    fn recv(&self) -> Value {
        self.incoming
            .recv_timeout(TIMEOUT)
            .expect("no message from the server")
    }

    fn recv_until(&self, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            let m = self.recv();
            if pred(&m) {
                return m;
            }
        }
    }

    /// The next `publishDiagnostics` for `uri`.
    fn diagnostics(&self, uri: &str) -> Vec<Value> {
        let m = self.recv_until(|m| {
            m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
        });
        m["params"]["diagnostics"].as_array().unwrap().clone()
    }

    fn initialize(&mut self) -> Value {
        let r = self.request(
            "initialize",
            json!({ "processId": null, "capabilities": {} }),
        );
        self.notify("initialized", json!({}));
        r
    }

    fn open(&mut self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({ "textDocument": { "uri": uri, "languageId": "ouro", "version": 1, "text": text } }),
        );
    }

    fn change(&mut self, uri: &str, version: i64, text: &str) {
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": text }],
            }),
        );
    }

    /// Close stdin and wait for the exit code.
    fn wait(mut self) -> Option<i32> {
        drop(self.stdin.take());
        for _ in 0..200 {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        panic!("`ouro lsp` did not exit");
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A fresh scratch file path (in the system temp directory).
fn temp_file(name: &str, text: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "ouro-lsp-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn ouro(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ouro"))
        .args(args)
        .output()
        .expect("failed to run ouro")
}

/// `(message, line, column)` (1-based, as printed) of each diagnostic
/// `ouro check` reports for `text`.
fn check_cli(text: &str) -> Vec<(String, usize, usize)> {
    let path = temp_file("check.ouro", text);
    let out = ouro(&["check", path.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let stderr = String::from_utf8(out.stderr).unwrap();
    let mut found = Vec::new();
    let mut lines = stderr.lines();
    while let Some(line) = lines.next() {
        let msg = line
            .strip_prefix("error: ")
            .or_else(|| line.strip_prefix("warning: "));
        if let Some(msg) = msg {
            let loc = lines
                .next()
                .unwrap()
                .trim_start()
                .strip_prefix("--> ")
                .unwrap();
            let mut parts = loc.rsplitn(3, ':');
            let col = parts.next().unwrap().parse().unwrap();
            let line = parts.next().unwrap().parse().unwrap();
            found.push((msg.to_string(), line, col));
        }
    }
    found
}

/// `(message, line, column)` of LSP diagnostics, converted to 1-based
/// positions. Only for ASCII text, where UTF-16 columns are characters.
fn lsp_summary(diags: &[Value]) -> Vec<(String, usize, usize)> {
    diags
        .iter()
        .map(|d| {
            let start = &d["range"]["start"];
            (
                d["message"].as_str().unwrap().to_string(),
                start["line"].as_u64().unwrap() as usize + 1,
                start["character"].as_u64().unwrap() as usize + 1,
            )
        })
        .collect()
}

const VALID: &str = "\
def add(a: int, b: int) -> int:
    return a + b


def main() -> None:
    print(add(1, 2))
";

const TYPE_ERROR: &str = "\
def add(a: int, b: int) -> int:
    return a + b


def main() -> None:
    x: str = add(1, 2)
    print(x)
";

#[test]
fn initialize_diagnostics_formatting_shutdown() {
    let mut c = Client::start();
    let init = c.initialize();
    let caps = &init["result"]["capabilities"];
    assert_eq!(caps["textDocumentSync"]["change"], 1, "{init}");
    assert_eq!(caps["textDocumentSync"]["openClose"], true);
    assert_eq!(caps["documentFormattingProvider"], true);
    assert_eq!(caps["hoverProvider"], true);
    assert_eq!(caps["definitionProvider"], true);
    assert_eq!(
        caps["semanticTokensProvider"]["legend"]["tokenModifiers"],
        json!(["raises"])
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "ouro");

    let uri = "file:///tmp/example.ouro";
    c.open(uri, VALID);
    assert_eq!(c.diagnostics(uri), Vec::<Value>::new());

    // A type error: same message and position as `ouro check`.
    c.change(uri, 2, TYPE_ERROR);
    let diags = c.diagnostics(uri);
    let expected = check_cli(TYPE_ERROR);
    assert_eq!(expected.len(), 1, "{expected:?}");
    assert_eq!(lsp_summary(&diags), expected);
    assert_eq!(diags[0]["severity"], 1);
    assert_eq!(diags[0]["source"], "ouro");

    // Half-typed code: a syntax error and an independent type error.
    let half = "\
def add(a: int, b: int) -> int:
    return a +


def wrong(n: int) -> str:
    return n
";
    c.change(uri, 3, half);
    let diags = c.diagnostics(uri);
    let expected = check_cli(half);
    assert_eq!(expected.len(), 2, "{expected:?}");
    assert_eq!(lsp_summary(&diags), expected);
    // The type error's secondary label points at the declared return type.
    let related = &diags[1]["relatedInformation"];
    assert!(
        related
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["message"] == "return type declared here"
                && r["location"]["range"]["start"] == json!({ "line": 4, "character": 21 })
                && r["location"]["uri"] == uri),
        "{related}"
    );

    // Formatting a broken file: no edits.
    let r = c.request(
        "textDocument/formatting",
        json!({ "textDocument": { "uri": uri }, "options": { "tabSize": 4, "insertSpaces": true } }),
    );
    assert_eq!(r["result"], json!([]), "{r}");

    // Formatting: identical to `ouro fmt`.
    let messy =
        "def add(a:int,b:int)->int:\n    return a+b\ndef main()->None:\n    print(add(1,2))\n";
    c.change(uri, 4, messy);
    c.diagnostics(uri);
    let r = c.request(
        "textDocument/formatting",
        json!({ "textDocument": { "uri": uri }, "options": { "tabSize": 4, "insertSpaces": true } }),
    );
    let edits = r["result"].as_array().unwrap();
    assert_eq!(edits.len(), 1, "{r}");
    assert_eq!(
        edits[0]["range"],
        json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 4, "character": 0 } })
    );
    let path = temp_file("fmt.ouro", messy);
    assert!(ouro(&["fmt", path.to_str().unwrap()]).status.success());
    let formatted = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    assert_eq!(edits[0]["newText"], formatted);

    // Closing clears the diagnostics.
    c.change(uri, 5, TYPE_ERROR);
    assert_eq!(c.diagnostics(uri).len(), 1);
    c.notify(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": uri } }),
    );
    assert_eq!(c.diagnostics(uri), Vec::<Value>::new());

    let r = c.request("shutdown", Value::Null);
    assert_eq!(r["result"], Value::Null);
    assert!(r.get("error").is_none(), "{r}");
    c.notify("exit", Value::Null);
    assert_eq!(c.wait(), Some(0));
}

#[test]
fn exit_without_shutdown_is_status_1() {
    let mut c = Client::start();
    c.initialize();
    c.notify("exit", Value::Null);
    assert_eq!(c.wait(), Some(1));
}

#[test]
fn bad_messages_get_errors_and_the_server_keeps_going() {
    let mut c = Client::start();
    // Before `initialize`.
    let r = c.request("textDocument/formatting", json!({}));
    assert_eq!(r["error"]["code"], -32002, "{r}");
    c.initialize();
    // Malformed JSON.
    c.send_raw("{not json");
    let r = c.recv();
    assert_eq!(r["error"]["code"], -32700, "{r}");
    // Not a JSON-RPC message.
    c.send_raw("[1, 2]");
    let r = c.recv();
    assert_eq!(r["error"]["code"], -32600, "{r}");
    // Unknown method, missing params, unknown document.
    let r = c.request("textDocument/references", json!({}));
    assert_eq!(r["error"]["code"], -32601, "{r}");
    let r = c.request("textDocument/formatting", json!({}));
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = c.request(
        "textDocument/formatting",
        json!({ "textDocument": { "uri": "file:///nowhere.ouro" } }),
    );
    assert_eq!(r["result"], Value::Null, "{r}");
    // Garbage notifications are ignored.
    c.notify("textDocument/didOpen", json!({ "textDocument": 3 }));
    c.notify("textDocument/didChange", json!(null));
    c.notify("$/cancelRequest", json!({ "id": 1 }));
    // Still works.
    let uri = "file:///still.ouro";
    c.open(uri, TYPE_ERROR);
    assert_eq!(c.diagnostics(uri).len(), 1);
    let r = c.request("shutdown", Value::Null);
    assert_eq!(r["result"], Value::Null);
    // Requests after shutdown are refused.
    let r = c.request(
        "textDocument/formatting",
        json!({ "textDocument": { "uri": uri } }),
    );
    assert_eq!(r["error"]["code"], -32600, "{r}");
    c.notify("exit", Value::Null);
    assert_eq!(c.wait(), Some(0));
}

#[test]
fn columns_are_utf16() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///utf16.ouro";
    // '😀' is one character for `ouro check` but two UTF-16 code units.
    let text = "def main() -> None:\n    s: str = \"😀\"\n    print(s + 1)\n";
    c.open(uri, text);
    let diags = c.diagnostics(uri);
    assert!(!diags.is_empty());
    let text2 = "def main() -> None:\n    print(\"😀\", 1 + \"a\")\n";
    c.change(uri, 2, text2);
    let diags = c.diagnostics(uri);
    let expected = check_cli(text2);
    assert_eq!(diags.len(), expected.len());
    let (msg, line, col) = &expected[0];
    assert_eq!(diags[0]["message"], msg.as_str());
    assert_eq!(diags[0]["range"]["start"]["line"], line - 1);
    // One extra unit for the emoji, which comes before the error.
    assert_eq!(diags[0]["range"]["start"]["character"], *col);
}

/// Feed prefixes of every fixture through the analysis, formatting and hover
/// entry points. Any panic fails the test.
///
/// Each file is cut at every line boundary plus a fixed, evenly spaced sample
/// of character offsets, so the run is deterministic and fast. The
/// deliberately huge deep-nesting fixtures (`*too_deep*`, covered by
/// `tests/deep.rs`) get only a few cuts. Set `OURO_EXHAUSTIVE_PREFIX=1` to
/// cut every file at every line and every 3rd character instead.
#[test]
fn no_panic_on_any_prefix() {
    const SAMPLED_OFFSETS: usize = 20;
    let exhaustive = std::env::var_os("OURO_EXHAUSTIVE_PREFIX").is_some_and(|v| v == "1");
    let mut files = Vec::new();
    for construct in std::fs::read_dir(repo_root().join("tests/fixtures")).unwrap() {
        for kind in ["pass", "fail"] {
            let dir = construct.as_ref().unwrap().path().join(kind);
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for e in entries {
                let path = e.unwrap().path();
                if path.extension().is_some_and(|e| e == "ouro") {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    assert!(!files.is_empty());

    let cuts_for = |path: &std::path::Path, text: &str| -> Vec<usize> {
        let huge = path.to_string_lossy().contains("too_deep");
        let mut cuts: Vec<usize> = vec![text.len()];
        if huge && !exhaustive {
            cuts.push(text.len() / 2);
            cuts.push(text.len() / 3);
            return cuts;
        }
        cuts.extend(text.match_indices('\n').map(|(i, _)| i));
        cuts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        let chars: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        if exhaustive {
            cuts.extend(chars.iter().copied().step_by(3));
        } else if !chars.is_empty() {
            let n = SAMPLED_OFFSETS.min(chars.len());
            cuts.extend((0..n).map(|k| chars[k * chars.len() / n]));
        }
        cuts.sort();
        cuts.dedup();
        cuts
    };

    // One worker per core pulls work items (a file and a chunk of its cuts)
    // off a shared counter, so one huge file doesn't serialize the run. Each
    // worker runs on a single large stack, so the library entry points
    // (which use the current thread when it is already large) don't spawn a
    // thread per call.
    const CHUNK: usize = 40;
    let mut items: Vec<(usize, Vec<usize>)> = Vec::new();
    let texts: Vec<String> = files
        .iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    for (i, (path, text)) in files.iter().zip(&texts).enumerate() {
        for chunk in cuts_for(path, text).chunks(CHUNK) {
            items.push((i, chunk.to_vec()));
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let count = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                ouro::driver::stack::with_large_stack(|| loop {
                    let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((i, cuts)) = items.get(n) else { break };
                    let (path, text) = (&files[*i], &texts[*i]);
                    for &cut in cuts {
                        let prefix = &text[..cut];
                        let result = std::panic::catch_unwind(|| {
                            ouro::lsp::analyze("file:///prefix.ouro", prefix);
                            ouro::lsp::format(prefix);
                            // Hover with the cursor where typing stopped.
                            let (line, character) = ouro::lsp::LineIndex::new(prefix).line_col(cut);
                            ouro::lsp::hover(
                                prefix,
                                &serde_json::json!({ "line": line, "character": character }),
                            );
                        });
                        assert!(
                            result.is_ok(),
                            "panic on {} cut at byte {cut}:\n{prefix}",
                            path.display()
                        );
                        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            });
        }
    });
    let count = count.into_inner();
    assert!(count > 1000, "only {count} prefixes");
}

const NAV: &str = "\
def lookup(key: str, fallback: int | None) -> int | None:
    found: int | None = fallback
    if found is not None:
        return found + 1
    return found


def main() -> None:
    result = lookup(\"a\", fallback=3)
    print(result)
";

/// A position `(line, character)` as an LSP `TextDocumentPositionParams`.
fn at(uri: &str, line: u64, character: u64) -> Value {
    json!({ "textDocument": { "uri": uri }, "position": { "line": line, "character": character } })
}

fn range(line: u64, start: u64, end: u64) -> Value {
    json!({ "start": { "line": line, "character": start }, "end": { "line": line, "character": end } })
}

fn hover_text(c: &mut Client, uri: &str, line: u64, character: u64) -> Value {
    let r = c.request("textDocument/hover", at(uri, line, character));
    r["result"]["contents"]["value"].clone()
}

#[test]
fn hover_shows_types() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/nav.ouro";
    c.open(uri, NAV);
    c.diagnostics(uri);

    // A parameter use: its type, in Ouro syntax, with the name's range.
    let r = c.request("textDocument/hover", at(uri, 1, 25));
    assert_eq!(
        r["result"],
        json!({
            "contents": { "kind": "markdown", "value": "```ouro\nfallback: int | None\n```" },
            "range": range(1, 24, 32),
        })
    );
    // A narrowed use shows the narrowed type.
    assert_eq!(hover_text(&mut c, uri, 3, 16), "```ouro\nfound: int\n```");
    assert_eq!(
        hover_text(&mut c, uri, 4, 11),
        "```ouro\nfound: int | None\n```"
    );
    // A function call: the full signature.
    assert_eq!(
        hover_text(&mut c, uri, 8, 14),
        "```ouro\ndef lookup(key: str, fallback: int | None) -> int | None\n```"
    );
    // A built-in: its signature and a description.
    assert_eq!(
        hover_text(&mut c, uri, 9, 5),
        "```ouro\nprint(x, ...) -> None\n```\n\nPrints its arguments separated by one space, then a newline."
    );
    // A literal, a keyword: nothing.
    for (line, character) in [(8, 21), (3, 9)] {
        let r = c.request("textDocument/hover", at(uri, line, character));
        assert_eq!(r["result"], Value::Null, "{line}:{character}");
    }
}

#[test]
fn hover_shows_str_methods_and_now() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/strmethods.ouro";
    let text = "def check(s: str) -> bool:\n    t = s.lower()\n    n = now()\n    return s.startswith(\"a\")\n";
    c.open(uri, text);
    c.diagnostics(uri);
    assert_eq!(
        hover_at(&mut c, uri, text, "startswith", 0),
        "```ouro\ndef startswith(self, prefix: str) -> bool\n```\n\nWhether the string begins with `prefix`."
    );
    assert_eq!(
        hover_at(&mut c, uri, text, "lower", 0),
        "```ouro\ndef lower(self) -> str\n```\n\nThe string with every letter in lower case."
    );
    assert_eq!(
        hover_at(&mut c, uri, text, "now", 0),
        "```ouro\nnow() -> DateTime\n```\n\nThe current time in UTC."
    );
}

#[test]
fn definition_jumps_within_the_file() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/nav.ouro";
    c.open(uri, NAV);
    c.diagnostics(uri);
    let def = |c: &mut Client, line, character| {
        c.request("textDocument/definition", at(uri, line, character))["result"].clone()
    };
    // A parameter use, a local use, a narrowed use, a call, a keyword arg.
    assert_eq!(
        def(&mut c, 1, 25),
        json!({ "uri": uri, "range": range(0, 21, 29) })
    );
    assert_eq!(
        def(&mut c, 4, 12),
        json!({ "uri": uri, "range": range(1, 4, 9) })
    );
    assert_eq!(
        def(&mut c, 3, 16),
        json!({ "uri": uri, "range": range(1, 4, 9) })
    );
    assert_eq!(
        def(&mut c, 8, 14),
        json!({ "uri": uri, "range": range(0, 4, 10) })
    );
    assert_eq!(
        def(&mut c, 8, 25),
        json!({ "uri": uri, "range": range(0, 21, 29) })
    );
    assert_eq!(
        def(&mut c, 9, 11),
        json!({ "uri": uri, "range": range(8, 4, 10) })
    );
    // A built-in has no definition in the file.
    assert_eq!(def(&mut c, 9, 5), Value::Null);
}

const RECORDS: &str = "\
record Invoice implements Eq:
    id: str
    total: int

def main() -> None:
    inv = Invoice(id=\"a\", total=3)
    print(inv.total)
";

/// Records: hover on a field access shows the field's type and on a record
/// name its declaration header; go-to-definition goes from a field use or a
/// constructor keyword to the field, and from a type name to the record.
#[test]
fn records_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/records.ouro";
    c.open(uri, RECORDS);
    assert_eq!(c.diagnostics(uri), Vec::<Value>::new());
    let r = c.request("textDocument/hover", at(uri, 6, 15));
    assert_eq!(
        r["result"],
        json!({
            "contents": { "kind": "markdown", "value": "```ouro\ntotal: int\n```" },
            "range": range(6, 14, 19),
        })
    );
    let header = "```ouro\nrecord Invoice implements Eq\n```";
    assert_eq!(hover_text(&mut c, uri, 5, 11), header);
    assert_eq!(hover_text(&mut c, uri, 0, 9), header);
    let def = |c: &mut Client, line, character| {
        c.request("textDocument/definition", at(uri, line, character))["result"].clone()
    };
    let total = json!({ "uri": uri, "range": range(2, 4, 9) });
    assert_eq!(def(&mut c, 6, 15), total);
    assert_eq!(def(&mut c, 5, 29), total);
    assert_eq!(
        def(&mut c, 5, 11),
        json!({ "uri": uri, "range": range(0, 7, 14) })
    );
}

const ENUMS: &str = "\
enum Shape:
    Circle(radius: int)
    Empty

def identity[T](x: T) -> T:
    return x

def area(s: Shape) -> int:
    match s:
        case Circle(radius=r):
            return r
        case Empty:
            return identity(0)

record ParseError:
    message: str

def parse(n: int) -> int raises ParseError:
    if n < 0:
        raise ParseError(message=\"negative\")
    return n
";

/// Hover and go-to-definition over enum cases, patterns, generics and the
/// signatures that `raise`, through the real server.
#[test]
fn enums_and_generics_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/enums.ouro";
    c.open(uri, ENUMS);
    assert_eq!(c.diagnostics(uri), Vec::<Value>::new());
    let block = |t: &str| format!("```ouro\n{t}\n```");
    // A case in a pattern, a binding bound by it, a generic call.
    assert_eq!(
        hover_text(&mut c, uri, 9, 14),
        block("Shape.Circle(radius: int)")
    );
    assert_eq!(hover_text(&mut c, uri, 10, 19), block("r: int"));
    assert_eq!(
        hover_text(&mut c, uri, 12, 21),
        block("def identity(x: int) -> int")
    );
    assert_eq!(
        hover_text(&mut c, uri, 4, 6),
        block("def identity[T](x: T) -> T")
    );
    // A signature shows what the function can raise.
    assert_eq!(
        hover_text(&mut c, uri, 17, 4),
        block("def parse(n: int) -> int raises ParseError")
    );
    let def = |c: &mut Client, line, character| {
        c.request("textDocument/definition", at(uri, line, character))["result"].clone()
    };
    // A pattern's case and field go to the declaration; a binding to itself.
    assert_eq!(
        def(&mut c, 9, 14),
        json!({ "uri": uri, "range": range(1, 4, 10) })
    );
    assert_eq!(
        def(&mut c, 9, 21),
        json!({ "uri": uri, "range": range(1, 11, 17) })
    );
    assert_eq!(
        def(&mut c, 10, 19),
        json!({ "uri": uri, "range": range(9, 27, 28) })
    );
    assert_eq!(
        def(&mut c, 12, 21),
        json!({ "uri": uri, "range": range(4, 4, 12) })
    );
    // An error type in `raises` goes to its declaration.
    assert_eq!(
        def(&mut c, 17, 34),
        json!({ "uri": uri, "range": range(14, 7, 17) })
    );
}

/// Hover and go-to-definition keep working while an unrelated function
/// has a syntax error.
#[test]
fn navigation_works_with_a_syntax_error_elsewhere() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/broken.ouro";
    let text = "\
def broken(x: int) -> int:
    return x +


def scale(amount: int, factor: int) -> int:
    total = amount * factor
    return total


def main() -> None:
    print(scale(2, factor=3))
";
    c.open(uri, text);
    let diags = c.diagnostics(uri);
    assert!(diags.iter().any(|d| d["severity"] == 1), "{diags:?}");

    assert_eq!(hover_text(&mut c, uri, 5, 13), "```ouro\namount: int\n```");
    assert_eq!(hover_text(&mut c, uri, 6, 12), "```ouro\ntotal: int\n```");
    assert_eq!(
        hover_text(&mut c, uri, 10, 10),
        "```ouro\ndef scale(amount: int, factor: int) -> int\n```"
    );
    let def = c.request("textDocument/definition", at(uri, 6, 12));
    assert_eq!(
        def["result"],
        json!({ "uri": uri, "range": range(5, 4, 9) })
    );
    let def = c.request("textDocument/definition", at(uri, 10, 20));
    assert_eq!(
        def["result"],
        json!({ "uri": uri, "range": range(4, 23, 29) })
    );
}

/// Warnings are published with warning severity, with the message and
/// position `ouro check` prints.
#[test]
fn warnings_have_warning_severity() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/warn.ouro";
    let text = "\
def helper() -> int:
    return 1


def main() -> None:
    unused = 2
";
    c.open(uri, text);
    let diags = c.diagnostics(uri);
    assert_eq!(diags.len(), 2, "{diags:?}");
    assert!(diags.iter().all(|d| d["severity"] == 2), "{diags:?}");
    assert_eq!(lsp_summary(&diags), check_cli(text));
    assert_eq!(
        diags[1]["relatedInformation"][0]["message"],
        "note: prefix it with `_` if this is intentional"
    );
}

#[test]
fn hover_and_definition_need_a_position() {
    let mut c = Client::start();
    c.initialize();
    let r = c.request(
        "textDocument/hover",
        json!({ "textDocument": { "uri": "file:///x.ouro" } }),
    );
    assert_eq!(r["error"]["code"], -32602);
    // An unknown document, or a position past the end: no result.
    let r = c.request("textDocument/definition", at("file:///x.ouro", 0, 0));
    assert_eq!(r["result"], Value::Null);
    c.open("file:///x.ouro", "def main() -> None:\n    pass\n");
    let r = c.request("textDocument/hover", at("file:///x.ouro", 99, 0));
    assert_eq!(r["result"], Value::Null);
}

/// JC-017/JC-018: no diagnostics on `.Nf` and `str * int`, and hovering a
/// name bound to a repetition shows `str`; a float in a `.1f` spec shows its
/// type.
#[test]
fn precision_and_repeat_hover() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/precision.ouro";
    c.open(
        uri,
        "def row(n: int, avg: float) -> str:\n    bars = \"#\" * n\n    return f\"{bars} {avg:>6.1f}\"\n",
    );
    assert_eq!(c.diagnostics(uri), Vec::<Value>::new());
    assert_eq!(hover_text(&mut c, uri, 1, 5), "```ouro\nbars: str\n```");
    assert_eq!(hover_text(&mut c, uri, 2, 22), "```ouro\navg: float\n```");
}

// ---- Multi-module checks over copies of the examples ----

/// Copy `examples/<name>` into a scratch directory so a test can edit it.
fn copy_example(name: &str) -> PathBuf {
    let tmp = temp_file("marker", "");
    let dir = tmp.parent().unwrap().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let src = repo_root().join("examples").join(name);
    for entry in std::fs::read_dir(src).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().is_some_and(|e| e == "ouro") {
            std::fs::copy(&p, dir.join(p.file_name().unwrap())).unwrap();
        }
    }
    dir
}

fn file_uri(p: &Path) -> String {
    format!("file://{}", p.display())
}

/// The (line, UTF-16 column) of the `nth` (0-based) occurrence of `needle`.
fn find(text: &str, needle: &str, nth: usize) -> (u64, u64) {
    let (offset, _) = text
        .match_indices(needle)
        .nth(nth)
        .expect("needle not found");
    let before = &text[..offset];
    let line = before.matches('\n').count() as u64;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, before[start..].encode_utf16().count() as u64)
}

/// A definition result as (file name, line, start column, end column).
fn def_at(
    c: &mut Client,
    uri: &str,
    text: &str,
    needle: &str,
    nth: usize,
) -> (String, u64, u64, u64) {
    let (l, ch) = find(text, needle, nth);
    let r = c.request("textDocument/definition", at(uri, l, ch))["result"].clone();
    let file = r["uri"]
        .as_str()
        .expect("no definition found")
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    let n = |k: &str, f: &str| r["range"][k][f].as_u64().unwrap();
    (
        file,
        n("start", "line"),
        n("start", "character"),
        n("end", "character"),
    )
}

/// The next diagnostics for `uri` that satisfy `pred` (earlier ones, such as
/// the re-publish when another file is opened, are skipped).
fn diagnostics_where(c: &Client, uri: &str, pred: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    loop {
        let d = c.diagnostics(uri);
        if pred(&d) {
            return d;
        }
    }
}

fn hover_at(c: &mut Client, uri: &str, text: &str, needle: &str, nth: usize) -> String {
    let (l, ch) = find(text, needle, nth);
    hover_text(c, uri, l, ch).as_str().unwrap_or("").to_string()
}

/// Go-to-definition and hover on names imported from another module
/// (`examples/orders`): function, type, record constructor, keyword
/// argument (record field), enum variant and a record that wraps a value.
#[test]
fn orders_definition_and_hover_across_modules() {
    let dir = copy_example("orders");
    let main = std::fs::read_to_string(dir.join("main.ouro")).unwrap();
    let uri = file_uri(&dir.join("main.ouro"));
    let mut c = Client::start();
    c.initialize();
    c.open(&uri, &main);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    // The imported function: in the import list and at the call.
    for nth in [0, 1] {
        let d = def_at(&mut c, &uri, &main, "price", nth);
        assert_eq!(d, ("pricing.ouro".into(), 83, 4, 9));
    }
    assert_eq!(
        hover_at(&mut c, &uri, &main, "price", 1),
        "```ouro\ndef price(catalog: PricingCatalog, order: Order, subtotal: int) -> Quote\n```"
    );
    // The imported type (an annotation) and the record constructor.
    assert_eq!(
        def_at(&mut c, &uri, &main, "Order,", 0),
        ("model.ouro".into(), 21, 7, 12)
    );
    assert_eq!(
        def_at(&mut c, &uri, &main, "Order(", 0),
        ("model.ouro".into(), 21, 7, 12)
    );
    assert_eq!(
        hover_at(&mut c, &uri, &main, "Order(", 0),
        "```ouro\nrecord Order\n```"
    );
    // A keyword argument names a field of the imported record.
    assert_eq!(
        def_at(&mut c, &uri, &main, "lines=", 0),
        ("model.ouro".into(), 23, 4, 9)
    );
    assert_eq!(
        hover_at(&mut c, &uri, &main, "lines=", 0),
        "```ouro\nlines: list[Line]\n```"
    );
    // An enum variant and the constructor of a record that wraps a value.
    assert_eq!(
        def_at(&mut c, &uri, &main, "Draft", 0),
        ("model.ouro".into(), 15, 4, 9)
    );
    assert_eq!(
        hover_at(&mut c, &uri, &main, "Draft", 0),
        "```ouro\nOrderState.Draft\n```"
    );
    assert_eq!(
        def_at(&mut c, &uri, &main, "OrderId(", 0),
        ("model.ouro".into(), 4, 7, 14)
    );
    assert_eq!(
        hover_at(&mut c, &uri, &main, "OrderId(", 0),
        "```ouro\nrecord OrderId(int)\n```"
    );
}

/// The same for `examples/ledger`, including a field read through a value
/// of an imported record type and an imported enum's variant.
#[test]
fn ledger_definition_and_hover_across_modules() {
    let dir = copy_example("ledger");
    let main = std::fs::read_to_string(dir.join("main.ouro")).unwrap();
    let uri = file_uri(&dir.join("main.ouro"));
    let ledger = std::fs::read_to_string(dir.join("ledger.ouro")).unwrap();
    let line_of = |needle: &str| find(&ledger, needle, 0);
    let mut c = Client::start();
    c.initialize();
    c.open(&uri, &main);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    let (l, ch) = line_of("def balance");
    assert_eq!(
        def_at(&mut c, &uri, &main, "balance(ledger5", 0),
        ("ledger.ouro".into(), l, ch + 4, ch + 11)
    );
    assert_eq!(
        hover_at(&mut c, &uri, &main, "balance(ledger5", 0),
        "```ouro\ndef balance(ledger: Ledger, account: Account) -> int\n```"
    );
    let (l, ch) = line_of("record Ledger");
    assert_eq!(
        def_at(&mut c, &uri, &main, "Ledger,", 0),
        ("ledger.ouro".into(), l, ch + 7, ch + 13)
    );
    let (l, ch) = line_of("SUPPLIES_EXPENSE");
    assert_eq!(
        def_at(&mut c, &uri, &main, "SUPPLIES_EXPENSE", 0),
        ("ledger.ouro".into(), l, ch, ch + 16)
    );
    // `posted.entry`: a field of the imported `PostedEntry`.
    let (l, ch) = line_of("    entry: Entry");
    assert_eq!(
        def_at(&mut c, &uri, &main, "entry\n    movement", 0),
        ("ledger.ouro".into(), l, ch + 4, ch + 9)
    );
    assert_eq!(
        hover_at(&mut c, &uri, &main, "e.debit", 0),
        "```ouro\ne: Entry\n```"
    );
}

/// Renaming an exported function in an open imported module leaves one
/// error in the importer (at the import, not at every use), and fixing it
/// clears the error; a syntax error in the imported module does not
/// cascade into the importer either.
#[test]
fn breaking_an_imported_module_gives_one_error_then_clears() {
    let dir = copy_example("orders");
    let main = std::fs::read_to_string(dir.join("main.ouro")).unwrap();
    let pricing = std::fs::read_to_string(dir.join("pricing.ouro")).unwrap();
    let (uri, puri) = (
        file_uri(&dir.join("main.ouro")),
        file_uri(&dir.join("pricing.ouro")),
    );
    let mut c = Client::start();
    c.initialize();
    c.open(&uri, &main);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    c.open(&puri, &pricing);
    c.change(&puri, 2, &pricing.replace("def price(", "def price_it("));
    let diags = diagnostics_where(&c, &uri, |d| !d.is_empty());
    let (l, ch) = find(&main, "price", 0);
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!(diags[0]["message"], "module `pricing` has no name `price`");
    assert_eq!(
        diags[0]["range"]["start"],
        json!({ "line": l, "character": ch })
    );
    // Fix it: the error goes away.
    c.change(&puri, 3, &pricing);
    assert_eq!(
        diagnostics_where(&c, &uri, |d| d.is_empty()),
        Vec::<Value>::new()
    );
    // A syntax error in the imported module is reported once, in that
    // file; the importer gets no cascade. Fixing it clears everything.
    c.change(&puri, 4, &pricing.replace("def price(", "def price(("));
    let diags = diagnostics_where(&c, &puri, |d| !d.is_empty());
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!(diags[0]["message"], "`(` was never closed");
    c.change(&puri, 5, &pricing);
    assert_eq!(
        diagnostics_where(&c, &puri, |d| d.is_empty()),
        Vec::<Value>::new()
    );
}

/// The same break on `examples/ledger`, where the name is used many times.
#[test]
fn renamed_export_in_ledger_is_one_error() {
    let dir = copy_example("ledger");
    let main = std::fs::read_to_string(dir.join("main.ouro")).unwrap();
    let ledger = std::fs::read_to_string(dir.join("ledger.ouro")).unwrap();
    let (uri, luri) = (
        file_uri(&dir.join("main.ouro")),
        file_uri(&dir.join("ledger.ouro")),
    );
    let mut c = Client::start();
    c.initialize();
    c.open(&uri, &main);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    c.open(&luri, &ledger);
    c.change(&luri, 2, &ledger.replace("def balance(", "def balance_of("));
    let diags = diagnostics_where(&c, &uri, |d| !d.is_empty());
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!(diags[0]["message"], "module `ledger` has no name `balance`");
    c.change(&luri, 3, &ledger);
    assert_eq!(
        diagnostics_where(&c, &uri, |d| d.is_empty()),
        Vec::<Value>::new()
    );
}

#[test]
fn builtins_and_date_fields_hover() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/builtins.ouro";
    let text = "\
def main() -> None:
    xs = [1, 2]
    n = len(xs)
    f = min
    m = max(n, 3)
    d = Date.of(2026, 2, 14)
    if d is not None:
        print(d.weekday, d.year, checked_pow(2, 3), m, f)
";
    c.open(uri, text);
    c.diagnostics(uri);
    let mut hover = |needle: &str, nth: usize, off: u64| {
        let (line, col) = find(text, needle, nth);
        hover_text(&mut c, uri, line, col + off)
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    let len = hover("len", 0, 1);
    assert!(
        len.contains("len(s: str) -> int\nlen(xs: list[T]) -> int"),
        "{len}"
    );
    assert!(len.contains("number of code points"), "{len}");
    let bare = hover("min", 0, 1);
    assert!(
        bare.contains("min(xs: list[T]) -> T | None\nmin(a: T, b: T) -> T"),
        "{bare}"
    );
    let max = hover("max", 0, 1);
    assert!(max.contains("max(a: T, b: T) -> T"), "{max}");
    let pow = hover("checked_pow", 0, 3);
    assert!(
        pow.contains("checked_pow(base: int, exp: int) -> int | None"),
        "{pow}"
    );
    let wd = hover("weekday", 0, 2);
    assert!(
        wd.contains("weekday: int") && wd.contains("Monday = 0"),
        "{wd}"
    );
    let year = hover("year", 0, 1);
    assert!(year.contains("year: int"), "{year}");
}

/// Check every diagnostic range lies inside `text` (LSP positions: line, and
/// UTF-16 column no greater than the line's length).
fn ranges_inside(text: &str, diags: &[Value]) -> Result<(), String> {
    let lines: Vec<&str> = text.split('\n').collect();
    for d in diags {
        for end in ["start", "end"] {
            let p = &d["range"][end];
            let (l, c) = (
                p["line"].as_u64().unwrap(),
                p["character"].as_u64().unwrap(),
            );
            let Some(line) = lines.get(l as usize) else {
                return Err(format!("{end} line {l} of {}: {d}", lines.len()));
            };
            let len = line.trim_end_matches('\r').encode_utf16().count() as u64;
            if c > len {
                return Err(format!(
                    "{end} column {c} > line length {len} on line {l}: {d}"
                ));
            }
        }
    }
    Ok(())
}

/// Typing simulation through the real server: every example file, cut at
/// every line boundary (every second one for files over 100 lines, to bound
/// the runtime; plus five pseudo-random columns per line for one
/// file), is sent as a `didChange`. Each must be answered within 2 s with
/// diagnostics whose ranges lie inside the document, and the server must
/// still answer a hover afterwards (no crash, no hang).
#[test]
fn truncated_examples_get_prompt_in_range_diagnostics() {
    let mut files: Vec<(String, String)> = Vec::new(); // (example dir, file)
    for dir in std::fs::read_dir(repo_root().join("examples")).unwrap() {
        let dir = dir.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        for f in std::fs::read_dir(&dir).unwrap() {
            let p = f.unwrap().path();
            if p.extension().is_some_and(|e| e == "ouro") {
                files.push((
                    dir.file_name().unwrap().to_string_lossy().into_owned(),
                    p.file_name().unwrap().to_string_lossy().into_owned(),
                ));
            }
        }
    }
    files.sort();
    assert!(files.len() >= 10);

    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut sent = 0;
    let mut c = Client::start();
    c.initialize();
    let mut version = 1;
    let mut opened = std::collections::HashSet::new();
    for (dir_name, file) in &files {
        let dir = copy_example(dir_name);
        let path = dir.join(file);
        let uri = file_uri(&path);
        let full = std::fs::read_to_string(&path).unwrap();
        if opened.insert(dir_name.clone()) {
            // Open every module so imports are served from the editor's view
            // of them, as in a real session.
            for f in files.iter().filter(|(d, _)| d == dir_name) {
                let p = dir.join(&f.1);
                c.open(&file_uri(&p), &std::fs::read_to_string(&p).unwrap());
                let _ = c.diagnostics(&file_uri(&p));
            }
        }
        // Every line boundary; every second one in files over 100 lines, to
        // keep the test near 15 s (each cut re-analyses the whole project).
        let stride = if full.lines().count() > 100 { 2 } else { 1 };
        let mut cuts: Vec<usize> = full
            .match_indices('\n')
            .map(|(i, _)| i + 1)
            .step_by(stride)
            .collect();
        if file == "main.ouro" && dir_name == "life" {
            let starts: Vec<usize> = std::iter::once(0)
                .chain(full.match_indices('\n').map(|(i, _)| i + 1))
                .collect();
            for (n, &s) in starts.iter().enumerate() {
                let end = starts.get(n + 1).map_or(full.len(), |e| e - 1);
                let chars: Vec<usize> = full[s..end].char_indices().map(|(i, _)| s + i).collect();
                for _ in 0..5 {
                    seed = seed
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    if !chars.is_empty() {
                        cuts.push(chars[(seed >> 33) as usize % chars.len()]);
                    }
                }
            }
        }
        cuts.push(0);
        cuts.sort();
        cuts.dedup();
        for cut in cuts.into_iter().chain([full.len()]) {
            let prefix = &full[..cut];
            version += 1;
            c.change(&uri, version, prefix);
            sent += 1;
            let start = std::time::Instant::now();
            let diags = loop {
                let left = Duration::from_secs(2).saturating_sub(start.elapsed());
                let m = c.incoming.recv_timeout(left).unwrap_or_else(|_| {
                    panic!("{dir_name}/{file}: no diagnostics within 2 s for a cut at byte {cut}:\n{prefix}")
                });
                if m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri {
                    break m["params"]["diagnostics"].as_array().unwrap().clone();
                }
            };
            if let Err(e) = ranges_inside(prefix, &diags) {
                panic!("{dir_name}/{file}: cut at byte {cut}: {e}\n{prefix}");
            }
        }
        // Restore the file, and prove the server is alive.
        version += 1;
        c.change(&uri, version, &full);
        let _ = c.diagnostics(&uri);
        let r = c.request(
            "textDocument/hover",
            json!({
            "textDocument": { "uri": uri }, "position": { "line": 0, "character": 0 } }),
        );
        assert!(
            r.get("error").is_none(),
            "{dir_name}/{file}: hover failed: {r}"
        );
    }
    assert!(sent > 800, "only {sent} cuts");
    assert_eq!(c.request("shutdown", json!(null))["result"], Value::Null);
}

// ---- Cross-module checks on `examples/parse` and `examples/payroll` ----

/// A definition result must land at `(file, line of needle in that file,
/// column of the name)`; `src` is that file's text.
fn assert_def(got: (String, u64, u64, u64), file: &str, src: &str, anchor: &str, name_off: u64) {
    let (l, ch) = find(src, anchor, 0);
    let len = got.3 - got.2;
    assert_eq!(
        got,
        (file.to_string(), l, ch + name_off, ch + name_off + len)
    );
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

/// `examples/parse`: imported functions, types, enum variants (also in a
/// `match` pattern), a field read through an imported value, and a built-in.
#[test]
fn parse_definition_and_hover_across_modules() {
    let dir = copy_example("parse");
    let main = read(&dir, "main.ouro");
    let syntax = read(&dir, "syntax.ouro");
    let parser = read(&dir, "parser.ouro");
    let evaluator = read(&dir, "evaluator.ouro");
    let lexer = read(&dir, "lexer.ouro");
    let (uri, puri) = (
        file_uri(&dir.join("main.ouro")),
        file_uri(&dir.join("parser.ouro")),
    );
    let mut c = Client::start();
    c.initialize();
    c.open(&uri, &main);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    // Imported functions: in the import list and at the call.
    for needle in ["evaluate\n", "evaluate(expr"] {
        let d = def_at(&mut c, &uri, &main, needle, 0);
        assert_def(d, "evaluator.ouro", &evaluator, "def evaluate", 4);
    }
    let d = def_at(&mut c, &uri, &main, "tokenize(", 0);
    assert_def(d, "lexer.ouro", &lexer, "def tokenize", 4);
    let d = def_at(&mut c, &uri, &main, "parse_line(", 0);
    assert_def(d, "parser.ouro", &parser, "def parse_line", 4);
    let d = def_at(&mut c, &uri, &main, "show(expr)", 0);
    assert_def(d, "syntax.ouro", &syntax, "def show", 4);
    assert_eq!(
        hover_at(&mut c, &uri, &main, "evaluate(expr", 0),
        "```ouro\ndef evaluate(expr: Expr, env: Env) -> int raises Failure\n```\n\ncan raise Failure"
    );
    // Imported types: an annotation and a variant of an imported enum.
    let d = def_at(&mut c, &uri, &main, "Env,", 0);
    assert_def(d, "evaluator.ouro", &evaluator, "enum Env", 5);
    let d = def_at(&mut c, &uri, &main, "Failure)", 0);
    assert_def(d, "syntax.ouro", &syntax, "record Failure", 7);
    assert_eq!(
        hover_at(&mut c, &uri, &main, "Failure)", 0),
        "```ouro\nrecord Failure\n```"
    );
    let d = def_at(&mut c, &uri, &main, "Bind(", 0);
    assert_def(d, "evaluator.ouro", &evaluator, "Bind", 0);
    // `Let(name, expr)` in a `match`: the variant of the imported `Stmt`.
    let d = def_at(&mut c, &uri, &main, "Let(name", 0);
    assert_def(d, "syntax.ouro", &syntax, "    Let(", 4);
    let h = hover_at(&mut c, &uri, &main, "Let(name", 0);
    assert!(h.contains("Stmt.Let"), "{h}");
    // A field read through an imported value: `failure.col`.
    let d = def_at(&mut c, &uri, &main, "col}", 0);
    assert_def(d, "syntax.ouro", &syntax, "    col: int", 4);
    assert_eq!(
        hover_at(&mut c, &uri, &main, "col}", 0),
        "```ouro\ncol: int\n```"
    );
    // A built-in.
    let h = hover_at(&mut c, &uri, &main, "chars(", 0);
    assert!(h.contains("chars(s: str) -> list[str]"), "{h}");
    // In the parser: `Token.Symbol(...)` and the pattern `Symbol(text)`.
    c.open(&puri, &parser);
    c.diagnostics(&puri);
    for (needle, nth) in [("Symbol(\")\")", 0), ("Symbol(text)", 0)] {
        let d = def_at(&mut c, &puri, &parser, needle, nth);
        assert_def(d, "syntax.ouro", &syntax, "    Symbol(", 4);
    }
    let h = hover_at(&mut c, &puri, &parser, "Symbol(text)", 0);
    assert!(h.contains("Token.Symbol"), "{h}");
    // `s.token`: a field of the imported `Spanned`.
    let d = def_at(&mut c, &puri, &parser, "token)", 0);
    assert_def(d, "syntax.ouro", &syntax, "    token: Token", 4);
}

/// Renaming `tokenize` in the open lexer leaves one error in `main`, at the
/// import; undoing clears it. A syntax error in the lexer is one error in
/// the lexer only.
#[test]
fn parse_breaking_an_imported_module() {
    let dir = copy_example("parse");
    let main = read(&dir, "main.ouro");
    let lexer = read(&dir, "lexer.ouro");
    let (uri, luri) = (
        file_uri(&dir.join("main.ouro")),
        file_uri(&dir.join("lexer.ouro")),
    );
    let mut c = Client::start();
    c.initialize();
    c.open(&uri, &main);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    c.open(&luri, &lexer);
    c.change(&luri, 2, &lexer.replace("def tokenize(", "def tokenise("));
    let diags = diagnostics_where(&c, &uri, |d| !d.is_empty());
    let (l, ch) = find(&main, "tokenize\n", 0);
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!(diags[0]["message"], "module `lexer` has no name `tokenize`");
    assert_eq!(
        diags[0]["range"]["start"],
        json!({ "line": l, "character": ch })
    );
    c.change(&luri, 3, &lexer);
    assert_eq!(
        diagnostics_where(&c, &uri, |d| d.is_empty()),
        Vec::<Value>::new()
    );
    c.change(&luri, 4, &lexer.replace("def tokenize(", "def tokenize(("));
    let diags = diagnostics_where(&c, &luri, |d| !d.is_empty());
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!(diags[0]["message"], "`(` was never closed");
    c.change(&luri, 5, &lexer);
    assert_eq!(
        diagnostics_where(&c, &luri, |d| d.is_empty()),
        Vec::<Value>::new()
    );
}

/// `examples/payroll`: an imported function, wrapping record, contract and module
/// that implements it, the catalog builder, a field through an imported
/// value, plus `d.weekday` and a built-in in the files that use them.
#[test]
fn payroll_definition_and_hover_across_modules() {
    let dir = copy_example("payroll");
    let main = read(&dir, "main.ouro");
    let cents = read(&dir, "cents.ouro");
    let deductions = read(&dir, "deductions.ouro");
    let rules = read(&dir, "rules.ouro");
    let model = read(&dir, "model.ouro");
    let (uri, ruri, muri) = (
        file_uri(&dir.join("main.ouro")),
        file_uri(&dir.join("rules.ouro")),
        file_uri(&dir.join("model.ouro")),
    );
    let mut c = Client::start();
    c.initialize();
    c.open(&uri, &main);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    // The catalog builder: import list and call.
    for nth in [0, 1] {
        let d = def_at(&mut c, &uri, &main, "build_catalog", nth);
        assert_def(d, "deductions.ouro", &deductions, "def build_catalog", 4);
    }
    let h = hover_at(&mut c, &uri, &main, "build_catalog(", 0);
    assert!(h.contains("def build_catalog("), "{h}");
    // An imported function and the record `Cents`, which wraps an `int`.
    let d = def_at(&mut c, &uri, &main, "dollars", 0);
    assert_def(d, "cents.ouro", &cents, "def dollars", 4);
    let d = def_at(&mut c, &uri, &main, "Cents,", 0);
    assert_def(d, "cents.ouro", &cents, "record Cents", 7);
    assert_eq!(
        hover_at(&mut c, &uri, &main, "Cents,", 0),
        "```ouro\nrecord Cents(int)\n```"
    );
    // An imported record and an imported module that implements the contract.
    let d = def_at(&mut c, &uri, &main, "DeductionCatalog,", 0);
    assert_def(
        d,
        "deductions.ouro",
        &deductions,
        "record DeductionCatalog",
        7,
    );
    let d = def_at(&mut c, &uri, &main, "Pension,", 0);
    assert_def(d, "rules.ouro", &rules, "module Pension", 7);
    let d = def_at(&mut c, &uri, &main, "Pension, IncomeTax, Health]", 0);
    assert_def(d, "rules.ouro", &rules, "module Pension", 7);
    // A field read through an imported value: `emp.name` (an `Employee`).
    let d = def_at(&mut c, &uri, &main, "pay,\n", 0);
    // `Employee.pay` (not `Row.pay`, which comes first in the file).
    let (l, _) = find(&model, "record Employee", 0);
    assert_eq!(d, ("model.ouro".to_string(), l + 3, 4, 7));
    assert_eq!(
        hover_at(&mut c, &uri, &main, "pay,\n", 0),
        "```ouro\npay: Pay\n```"
    );
    // Rules: the contract in the `implements` clause, and a built-in.
    c.open(&ruri, &rules);
    assert_eq!(c.diagnostics(&ruri), Vec::<Value>::new());
    let d = def_at(&mut c, &ruri, &rules, "DeductionRule:", 0);
    assert_def(
        d,
        "deductions.ouro",
        &deductions,
        "contract DeductionRule",
        9,
    );
    let d = def_at(&mut c, &ruri, &rules, "DeductionRule:", 1);
    assert_def(
        d,
        "deductions.ouro",
        &deductions,
        "contract DeductionRule",
        9,
    );
    let d = def_at(&mut c, &ruri, &rules, "round_div", 1);
    assert_def(d, "cents.ouro", &cents, "def round_div", 4);
    let d = def_at(&mut c, &ruri, &rules, "Cents:", 0);
    assert_def(d, "cents.ouro", &cents, "record Cents", 7);
    let h = hover_at(&mut c, &ruri, &rules, "min(", 0);
    assert!(h.contains("min(a: T, b: T) -> T"), "{h}");
    // Model: `d.weekday` on a `Date`.
    c.open(&muri, &model);
    assert_eq!(c.diagnostics(&muri), Vec::<Value>::new());
    let h = hover_at(&mut c, &muri, &model, "weekday", 0);
    assert!(
        h.contains("weekday: int") && h.contains("Monday = 0"),
        "{h}"
    );
}

/// Renaming an exported function in the open `deductions` module leaves one
/// error in `main`, at the import; a syntax error there is one error in
/// that file only.
#[test]
fn payroll_breaking_an_imported_module() {
    let dir = copy_example("payroll");
    let main = read(&dir, "main.ouro");
    let ded = read(&dir, "deductions.ouro");
    let (uri, duri) = (
        file_uri(&dir.join("main.ouro")),
        file_uri(&dir.join("deductions.ouro")),
    );
    let mut c = Client::start();
    c.initialize();
    c.open(&uri, &main);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    c.open(&duri, &ded);
    c.change(
        &duri,
        2,
        &ded.replace("def build_catalog(", "def make_catalog("),
    );
    let diags = diagnostics_where(&c, &uri, |d| !d.is_empty());
    let (l, ch) = find(&main, "build_catalog", 0);
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!(
        diags[0]["message"],
        "module `deductions` has no name `build_catalog`"
    );
    assert_eq!(
        diags[0]["range"]["start"],
        json!({ "line": l, "character": ch })
    );
    c.change(&duri, 3, &ded);
    assert_eq!(
        diagnostics_where(&c, &uri, |d| d.is_empty()),
        Vec::<Value>::new()
    );
    c.change(&duri, 4, &ded.replace("def deduct(", "def deduct(("));
    let diags = diagnostics_where(&c, &duri, |d| !d.is_empty());
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!(diags[0]["message"], "`(` was never closed");
    c.change(&duri, 5, &ded);
    assert_eq!(
        diagnostics_where(&c, &duri, |d| d.is_empty()),
        Vec::<Value>::new()
    );
}

#[test]
fn math_module_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/math_hover.ouro";
    c.open(
        uri,
        "from math import exp\n\ndef main() -> None:\n    print(exp(0.0))\n",
    );
    assert!(c.diagnostics(uri).is_empty());
    let want = "```ouro\nexp(x: float) -> float\n```";
    // On the import and on the use.
    for (line, character) in [(0, 19), (3, 11)] {
        let text = hover_text(&mut c, uri, line, character);
        assert!(text.as_str().unwrap().starts_with(want), "{text}");
        // Nothing to jump to, and nothing breaks.
        let r = c.request("textDocument/definition", at(uri, line, character));
        assert!(r.get("error").is_none(), "{r}");
    }
}

/// A name imported from an embedded library module jumps to the extracted
/// copy of its source.
#[test]
fn library_module_definition() {
    let mut c = Client::start();
    c.initialize();
    let dir = std::env::temp_dir().join(format!("ouro-lsp-library-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text =
        "from ouro_testlib import greet\n\ndef main() -> None:\n    print(greet(\"x\").text)\n";
    let path = dir.join("main.ouro");
    std::fs::write(&path, text).unwrap();
    let uri = file_uri(&path);
    c.open(&uri, text);
    assert!(c.diagnostics(&uri).is_empty());
    let (file, line, _, _) = def_at(&mut c, &uri, text, "greet(", 0);
    assert_eq!(file, "ouro_testlib.ouro");
    assert_eq!(line, 10); // `def greet` in ouro_testlib.ouro
    let hover = hover_at(&mut c, &uri, text, "greet(", 0);
    assert!(
        hover.contains("def greet(name: str) -> Greeting"),
        "{hover}"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// Calls that can raise: a semantic token on the callee name and a hover
/// that says what can be raised.
#[test]
fn raising_calls_are_tokens_and_hover_says_what_they_raise() {
    let src = "\
record ParseError:
    message: str

record Other:
    message: str

def parse(n: int) -> int raises ParseError:
    if n < 0:
        raise ParseError(message=\"negative\")
    return n

record Box:
    n: int

    def get(self) -> int raises Other:
        raise Other(message=\"x\")

def safe(n: int) -> int:
    return n

def run() -> None raises ParseError | Other:
    b = Box(n=1)
    print(safe(1) + parse(2) + b.get())
";
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/raising.ouro";
    c.open(uri, src);
    assert_eq!(c.diagnostics(uri), Vec::<Value>::new());
    let r = c.request(
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": uri } }),
    );
    // `parse` and `get` on line 24, as (line delta, start delta, length).
    let line = src.lines().position(|l| l.contains("print(safe")).unwrap();
    let l = src.lines().nth(line).unwrap();
    let parse_col = l.find("parse").unwrap();
    let get_col = l.find("get").unwrap();
    assert_eq!(
        r["result"]["data"],
        json!([line, parse_col, 5, 0, 1, 0, get_col - parse_col, 3, 0, 1,])
    );
    let hover = hover_text(&mut c, uri, line as u64, parse_col as u64 + 1);
    assert_eq!(
        hover,
        "```ouro\ndef parse(n: int) -> int raises ParseError\n```\n\ncan raise ParseError"
    );
    let hover = hover_text(&mut c, uri, line as u64, get_col as u64);
    assert!(
        hover.as_str().unwrap().ends_with("\n\ncan raise Other"),
        "{hover}"
    );
    // A call that cannot raise, and a declaration, have neither.
    let safe_col = l.find("safe").unwrap();
    assert!(!hover_text(&mut c, uri, line as u64, safe_col as u64)
        .to_string()
        .contains("can raise"));
    assert!(!hover_text(&mut c, uri, 6, 5)
        .to_string()
        .contains("can raise"));
}

/// Error type parameters: inside generic code a call can raise `E`; at a
/// call, the type the argument binds; with `None`, nothing, so no token.
#[test]
fn error_parameters_show_in_hover_and_tokens() {
    let src = "\
record OrderError:
    reason: str

contract Rule[S, E]:
    id: str
    def check(source: S) -> bool raises E

module Positive implements Rule[int, OrderError]:
    id = \"positive\"

    def check(source: int) -> bool raises OrderError:
        raise OrderError(reason=\"no\")

module Always implements Rule[int, None]:
    id = \"always\"

    def check(source: int) -> bool:
        return True

def run[S, E](rule: Rule[S, E], x: S) -> bool raises E:
    return rule.check(x)

def main() -> None:
    print(run(Always, 1))
    try:
        print(run(Positive, 1))
    except OrderError:
        print(\"failed\")
";
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/error_params.ouro";
    c.open(uri, src);
    assert_eq!(c.diagnostics(uri), Vec::<Value>::new());
    let pos = |needle: &str| {
        let line = src.lines().position(|l| l.contains(needle)).unwrap();
        let col = src.lines().nth(line).unwrap().find(needle).unwrap();
        (line as u64, col as u64)
    };
    // In the generic body the hook raises `E`.
    let (l, col) = pos("rule.check(x)");
    let hover = hover_text(&mut c, uri, l, col + 6);
    assert!(
        hover.as_str().unwrap().ends_with("\n\ncan raise E"),
        "{hover}"
    );
    // At a call, the argument fixes it.
    let (l, col) = pos("run(Positive, 1)");
    let hover = hover_text(&mut c, uri, l, col);
    assert!(
        hover
            .as_str()
            .unwrap()
            .ends_with("\n\ncan raise OrderError"),
        "{hover}"
    );
    // `E` is `None` here: nothing to raise, so no hover line and no token.
    let (l_always, col_always) = pos("run(Always, 1)");
    assert!(!hover_text(&mut c, uri, l_always, col_always)
        .to_string()
        .contains("can raise"));
    let r = c.request(
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": uri } }),
    );
    let data = r["result"]["data"].as_array().unwrap();
    let mut line = 0u64;
    let mut col = 0u64;
    let mut tokens = Vec::new();
    for t in data.chunks(5) {
        let dl = t[0].as_u64().unwrap();
        line += dl;
        col = if dl > 0 { 0 } else { col } + t[1].as_u64().unwrap();
        tokens.push((line, col));
    }
    assert!(!tokens.contains(&(l_always, col_always)), "{tokens:?}");
    assert!(tokens.contains(&pos("run(Positive, 1)")), "{tokens:?}");
    let (l, col) = pos("check(x)");
    assert!(tokens.contains(&(l, col)), "{tokens:?}");
}

/// The shipped `checks` module: hover, definition into the extracted copy,
/// and no diagnostics (its `ouro_regex` import resolves).
#[test]
fn checks_module_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let dir = std::env::temp_dir().join(format!("ouro-lsp-checks-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = "from checks import Invalid, between, length\n\n\ndef main() -> None:\n    try:\n        length(\"abc\", 1, 5)\n        between(3, 1, 5)\n    except Invalid as e:\n        print(e.message)\n";
    let path = dir.join("main.ouro");
    std::fs::write(&path, text).unwrap();
    let uri = file_uri(&path);
    c.open(&uri, text);
    assert!(c.diagnostics(&uri).is_empty());
    let (file, _, _, _) = def_at(&mut c, &uri, text, "length(\"", 0);
    assert_eq!(file, "checks.ouro");
    let hover = hover_at(&mut c, &uri, text, "between(3", 0);
    assert!(
        hover.contains("def between(x: int, low: int, high: int) -> None raises Invalid"),
        "{hover}"
    );
    let hover = hover_at(&mut c, &uri, text, "message)", 0);
    assert!(hover.contains("message: str"), "{hover}");
    std::fs::remove_dir_all(dir).ok();
}

/// Forms from the `web` library: no spurious diagnostics, hover on the head
/// word, members and settings, and go-to-definition to the group and `web`.
#[test]
fn web_forms_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let dir = std::env::temp_dir().join(format!("ouro-lsp-web-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = "\
from json import Json
from legacy_web import group, detail, listing, action

record Post implements Json:
    title: str

def get_post(id: int) -> Post:
    return Post(title=\"x\")

group posts(path=\"/posts\", load=get_post)

detail posts(post) -> Post:
    return post

listing posts.recent() -> list[Post]:
    return []

action posts.delete(post, available=True) -> None:
    pass

action posts.purge(disabled=None) -> None:
    pass
";
    let path = dir.join("main.ouro");
    std::fs::write(&path, text).unwrap();
    let uri = file_uri(&path);
    c.open(&uri, text);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    let hover = |c: &mut Client, needle: &str, nth: usize| hover_at(c, &uri, text, needle, nth);
    // Head words.
    let h = hover(&mut c, "detail posts", 0);
    assert!(
        h.contains("form detail (from web)") && h.contains("GET <path>/<id>"),
        "{h}"
    );
    let (file, _, _, _) = def_at(&mut c, &uri, text, "detail posts", 0);
    assert_eq!(file, "legacy_web.ouro");
    // Members: kind, endpoint and signature.
    let h = hover(&mut c, "delete", 0);
    assert!(
        h.contains("action posts.delete(post: Post, available=...) -> None")
            && h.contains("POST /posts/<id>/actions/delete"),
        "{h}"
    );
    let h = hover(&mut c, "purge", 0);
    assert!(h.contains("POST /posts/actions/purge"), "{h}");
    let h = hover(&mut c, "recent", 0);
    assert!(h.contains("POST /posts/recent/query"), "{h}");
    let h = hover(&mut c, "posts(post)", 0);
    assert!(h.contains("GET /posts/<id>"), "{h}");
    // Settings.
    let h = hover(&mut c, "available", 0);
    assert!(h.contains("available: bool"), "{h}");
    let h = hover(&mut c, "disabled", 0);
    assert!(h.contains("disabled: str | None"), "{h}");
    let h = hover(&mut c, "path=", 0);
    assert!(h.contains("path: str"), "{h}");
    let h = hover(&mut c, "load=", 0);
    assert!(h.contains("load: fn(int) -> Post"), "{h}");
    // The group part jumps to the group declaration.
    let (file, line, start, end) = def_at(&mut c, &uri, text, "posts.delete", 0);
    assert_eq!((file.as_str(), line, start, end), ("main.ouro", 9, 6, 11));
    let h = hover(&mut c, "posts.delete", 0);
    assert!(h.contains("group posts") && h.contains("\"/posts\""), "{h}");
    std::fs::remove_dir_all(dir).ok();
}

/// A form's `Session` parameter is marked as the request's session, and a
/// group whose `load=` takes a session shows it in the load type.
#[test]
fn web_forms_session_hover() {
    let mut c = Client::start();
    c.initialize();
    let dir = std::env::temp_dir().join(format!("ouro-lsp-web-session-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = "\
import legacy_orm
from legacy_deps import dependency, Scope
from json import Json
from legacy_orm import DatabaseUrl, Session, model
from legacy_web import group, detail, action

dependency db_url(scope=Scope.App) -> DatabaseUrl:
    return DatabaseUrl(\":memory:\")

model Item(table=\"items\"):
    id: ItemId
    name: str

record ItemOut implements Json:
    name: str

def get_item(session: Session, id: ItemId) -> Item:
    return session.query(Item).where(Item.id == id).first().unwrap()

group items(path=\"/items\", load=get_item, dependencies=[db_url, legacy_orm.database, legacy_orm.session])

detail items(item, session: Session) -> ItemOut:
    return ItemOut(name=item.name)

action items.touch(item) -> None:
    pass
";
    let path = dir.join("main.ouro");
    std::fs::write(&path, text).unwrap();
    let uri = file_uri(&path);
    c.open(&uri, text);
    let hover = |c: &mut Client, needle: &str, nth: usize| hover_at(c, &uri, text, needle, nth);
    let h = hover(&mut c, "load=", 0);
    assert!(h.contains("load: fn(Session, ItemId) -> Item"), "{h}");
    let h = hover(&mut c, "items(item, session", 0);
    assert!(
        h.contains("session: Session")
            && h.contains("`session` comes from the dependency `legacy_orm.session`."),
        "{h}"
    );
    let h = hover(&mut c, "touch", 0);
    assert!(!h.contains("comes from the dependency"), "{h}");
    std::fs::remove_dir_all(dir).ok();
}

/// `dependency` declarations: hover on the word, the name and `scope=`, and
/// go-to-definition from names in a `dependencies=` list, qualified or not.
#[test]
fn dependency_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let dir = std::env::temp_dir().join(format!("ouro-lsp-deps-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = "\
import legacy_orm
from legacy_deps import dependency, Scope
from legacy_orm import DatabaseUrl
from legacy_web import Router

dependency db_url(scope=Scope.App) -> DatabaseUrl:
    \"\"\"Where the data lives.\"\"\"
    return DatabaseUrl(\":memory:\")

def main() -> None:
    _app = Router(groups=[], dependencies=[db_url, legacy_orm.database, legacy_orm.session])
";
    let path = dir.join("main.ouro");
    std::fs::write(&path, text).unwrap();
    let uri = file_uri(&path);
    c.open(&uri, text);
    assert_eq!(c.diagnostics(&uri), Vec::<Value>::new());
    let hover = |c: &mut Client, needle: &str, nth: usize| hover_at(c, &uri, text, needle, nth);
    let h = hover(&mut c, "dependency db_url", 0);
    assert!(
        h.contains("form dependency (from deps)") && h.contains("dependencies=[...]"),
        "{h}"
    );
    let (file, _, _, _) = def_at(&mut c, &uri, text, "dependency db_url", 0);
    assert_eq!(file, "legacy_deps.ouro");
    let h = hover(&mut c, "db_url(", 0);
    assert!(
        h.contains("dependency db_url() -> DatabaseUrl")
            && h.contains("app scope")
            && h.contains("Where the data lives."),
        "{h}"
    );
    let h = hover(&mut c, "scope=", 0);
    assert!(h.contains("scope: Scope") && h.contains("Scope.App"), "{h}");
    // A use in the list hovers like the declaration and jumps to it.
    let h = hover(&mut c, "db_url,", 0);
    assert!(h.contains("app scope"), "{h}");
    let d = def_at(&mut c, &uri, text, "db_url,", 0);
    assert_eq!((d.0.as_str(), d.1, d.2, d.3), ("main.ouro", 5, 11, 17));
    // Qualified names go to the other module's declaration.
    let h = hover(&mut c, "session]", 0);
    assert!(
        h.contains("dependency session(") && h.contains("lends"),
        "{h}"
    );
    let (file, _, _, _) = def_at(&mut c, &uri, text, "session]", 0);
    assert_eq!(file, "legacy_orm.ouro");
    let (file, _, _, _) = def_at(&mut c, &uri, text, "database,", 0);
    assert_eq!(file, "legacy_orm.ouro");
    std::fs::remove_dir_all(dir).ok();
}

/// Hover on a lending def shows `lends`; hover on the `with` name shows the
/// lent type, at the binding and at a use.
#[test]
fn hover_on_lending_def_and_with_name() {
    let text = "\
def open_conn(id: int) -> str lends:
    yield \"conn\"

def run() -> int:
    with open_conn(1) as conn:
        print(conn)
    return 1
";
    let uri = "file:///tmp/lending.ouro";
    let mut c = Client::start();
    c.initialize();
    c.open(uri, text);
    assert_eq!(c.diagnostics(uri), Vec::<Value>::new());
    assert_eq!(
        hover_at(&mut c, uri, text, "open_conn", 1),
        "```ouro\ndef open_conn(id: int) -> str lends\n```"
    );
    assert_eq!(
        hover_at(&mut c, uri, text, "conn:", 0),
        "```ouro\nconn: str\n```"
    );
    assert_eq!(
        hover_at(&mut c, uri, text, "conn)", 0),
        "```ouro\nconn: str\n```"
    );
}

const ORM: &str = "from legacy_orm import connect, create_tables, transaction, model


model Author(table=\"authors\"):
    id: AuthorId
    name: str


model Post(table=\"posts\"):
    id: PostId
    author: Author
    editor: Author | None = None
    title: str


def main() -> None:
    db = connect(\":memory:\")
    create_tables(db)
    with transaction(db) as session:
        ann = session.add(Author, name=\"Ann\")
        p = session.add(Post, author_id=ann.id, title=\"First\")
        q = session.update(p, title=\"Second\")
        session.delete(q)
";

/// Hover and go-to-definition on models: the word, the name, the id type,
/// fields and relationships, and the session methods.
#[test]
fn orm_models_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/orm_nav.ouro";
    c.open(uri, ORM);
    assert!(c.diagnostics(uri).is_empty());

    let word = hover_at(&mut c, uri, ORM, "model Author", 0);
    assert!(word.contains("form model (from orm)"), "{word}");
    assert_eq!(def_at(&mut c, uri, ORM, "model Author", 0).0, "legacy_orm.ouro");

    let model = hover_at(&mut c, uri, ORM, "Post, author_id", 0);
    assert!(
        model.contains("model Post(table=\"posts\")")
            && model.contains("id INTEGER PRIMARY KEY    (id: PostId)")
            && model.contains(
                "author_id INTEGER NOT NULL REFERENCES authors(id)    (author_id: AuthorId)"
            )
            && model.contains(
                "editor_id INTEGER REFERENCES authors(id)    (editor_id: AuthorId | None)"
            )
            && model.contains("title TEXT NOT NULL"),
        "{model}"
    );
    // A use of a model goes to its declaration name.
    let (_, line, start, _) = def_at(&mut c, uri, ORM, "Post, author_id", 0);
    assert_eq!((line, start), (8, 6));
    let (_, line, start, _) = def_at(&mut c, uri, ORM, "Author | None", 0);
    assert_eq!((line, start), (3, 6));

    let id = hover_at(&mut c, uri, ORM, "AuthorId", 0);
    assert!(
        id.contains("record AuthorId(int)") && id.contains("id type of model Author"),
        "{id}"
    );
    let (_, line, start, _) = def_at(&mut c, uri, ORM, "AuthorId", 0);
    assert_eq!((line, start), (4, 8));

    let rel = hover_at(&mut c, uri, ORM, "author: Author", 0);
    assert!(
        rel.contains("author_id INTEGER NOT NULL REFERENCES authors(id)")
            && rel.contains("foreign key author_id -> authors(id)"),
        "{rel}"
    );
    let opt = hover_at(&mut c, uri, ORM, "editor: ", 0);
    assert!(opt.contains("optional"), "{opt}");
    let col = hover_at(&mut c, uri, ORM, "title: str", 0);
    assert!(col.contains("column title TEXT NOT NULL"), "{col}");

    let add = hover_at(&mut c, uri, ORM, "add(Post", 0);
    assert!(
        add.contains("def add(self, Post, column=value, ...) -> Post"),
        "{add}"
    );
    let update = hover_at(&mut c, uri, ORM, "update(", 0);
    assert!(update.contains("def update(self, row: Post,"), "{update}");
    let delete = hover_at(&mut c, uri, ORM, "delete(", 0);
    assert!(
        delete.contains("def delete(self, row: Post) -> None"),
        "{delete}"
    );
    assert_eq!(def_at(&mut c, uri, ORM, "add(Post", 0).0, "legacy_orm.ouro");
}

const ORM_QUERY: &str = "from legacy_orm import connect, create_tables, transaction, model


model Author(table=\"authors\"):
    id: AuthorId
    name: str


model Post(table=\"posts\"):
    id: PostId
    author: Author
    editor: Author | None = None
    title: str


def main() -> None:
    db = connect(\":memory:\")
    create_tables(db)
    with transaction(db) as session:
        q = session.query(Post)
        _ = q.where(Post.title == \"x\").order_by(Post.title.desc).limit(5).offset(1).all()
        _ = q.where(Post.author.name == \"Ann\").first()
        _ = q.where(Post.editor.name == \"Ann\").count()
        _ = q.where(Post.id == Post.id).exists()
        _ = q.select(Post.title).all()
        _ = q.update(title=\"y\")
        _ = q.delete()
";

/// Hover and go-to-definition on query methods and on column references.
#[test]
fn orm_queries_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/orm_query_nav.ouro";
    c.open(uri, ORM_QUERY);
    assert!(c.diagnostics(uri).is_empty());
    let mut hover = |needle: &str, nth: usize| hover_at(&mut c, uri, ORM_QUERY, needle, nth);

    let q = hover("query(Post)", 0);
    assert!(q.contains("def query(self, Post) -> Query[Post]"), "{q}");

    for (needle, sig, sql) in [
        (
            "where(Post.title",
            "Query[Post].where(condition: bool) -> Query[Post]",
            "WHERE ... AND ...",
        ),
        (
            "order_by(",
            "Query[Post].order_by(*columns) -> Query[Post]",
            "ORDER BY",
        ),
        (
            "limit(5",
            "Query[Post].limit(n: int) -> Query[Post]",
            "LIMIT ?",
        ),
        (
            "offset(1",
            "Query[Post].offset(n: int) -> Query[Post]",
            "OFFSET ?",
        ),
        (
            "select(",
            "Query[Post].select(column: T) -> Query[T]",
            "SELECT <column>",
        ),
        ("all()", "Query[Post].all() -> list[Post]", "SELECT *"),
        ("first()", "Query[Post].first() -> Post | None", "LIMIT 1"),
        ("count()", "Query[Post].count() -> int", "COUNT(*)"),
        ("exists()", "Query[Post].exists() -> bool", "EXISTS"),
        (
            "update(title",
            "Query[Post].update(column=value, ...) -> int",
            "UPDATE",
        ),
        ("delete()", "Query[Post].delete() -> int", "DELETE"),
    ] {
        let h = hover(needle, 0);
        assert!(h.contains(sig) && h.contains(sql), "{needle}: {h}");
    }

    // A column of the query's own model.
    let col = hover("title == ", 0);
    assert!(col.contains("posts.title: str"), "{col}");
    // Through a required relationship: an inner join.
    let joined = hover("name == \"Ann\").first", 0);
    assert!(
        joined.contains("posts_author.name: str")
            && joined.contains("JOIN authors AS posts_author ON posts_author.id = posts.author_id")
            && !joined.contains("LEFT"),
        "{joined}"
    );
    // Through an optional one: a left join, so the type is optional.
    let left = hover("name == \"Ann\").count", 0);
    assert!(
        left.contains("posts_editor.name: str | None")
            && left
                .contains("LEFT JOIN authors AS posts_editor ON posts_editor.id = posts.editor_id"),
        "{left}"
    );
    let rel = hover("author.name", 0);
    assert!(rel.contains("relationship author: Author"), "{rel}");
    let desc = hover("desc)", 0);
    assert!(desc.contains("DESC"), "{desc}");

    // Definitions: the model field, and the relationship's field.
    assert_eq!(
        def_at(&mut c, uri, ORM_QUERY, "title == ", 0),
        ("orm_query_nav.ouro".into(), 12, 4, 9)
    );
    assert_eq!(
        def_at(&mut c, uri, ORM_QUERY, "name == \"Ann\").first", 0),
        ("orm_query_nav.ouro".into(), 5, 4, 8)
    );
    assert_eq!(
        def_at(&mut c, uri, ORM_QUERY, "author.name", 0),
        ("orm_query_nav.ouro".into(), 10, 4, 10)
    );
    // Query methods go to `Query` in legacy_orm.ouro.
    assert_eq!(def_at(&mut c, uri, ORM_QUERY, "all()", 0).0, "legacy_orm.ouro");
}

/// `Query` in a type annotation hovers and goes to `legacy_orm.ouro`.
#[test]
fn orm_query_type_definition() {
    let src = "from legacy_orm import Query, model


model Post(table=\"posts\"):
    id: PostId
    title: str


def f(q: Query[Post]) -> Query[Post]:
    return q
";
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/orm_query_type.ouro";
    c.open(uri, src);
    assert!(c.diagnostics(uri).is_empty());
    assert_eq!(def_at(&mut c, uri, src, "Query[Post])", 0).0, "legacy_orm.ouro");
    assert_eq!(def_at(&mut c, uri, src, "Query,", 0).0, "legacy_orm.ouro");
    assert!(hover_at(&mut c, uri, src, "Query[Post])", 0).contains("Query"));
}

const ORM_LOAD: &str = "from legacy_orm import connect, create_tables, transaction, model


model Team(table=\"teams\"):
    id: TeamId
    name: str


model Author(table=\"authors\"):
    id: AuthorId
    team: Team | None = None


model Post(table=\"posts\"):
    id: PostId
    author: Author


def main() -> None:
    db = connect(\":memory:\")
    create_tables(db)
    with transaction(db) as session:
        post = session.query(Post).load(Post.author, Post.author.team).first()
        if post is not None:
            _ = post.author
";

/// Hover and go-to-definition on `.load`, its paths and relationship reads.
#[test]
fn orm_load_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/orm_load_nav.ouro";
    c.open(uri, ORM_LOAD);
    assert!(c.diagnostics(uri).is_empty());
    let mut hover = |needle: &str, nth: usize| hover_at(&mut c, uri, ORM_LOAD, needle, nth);

    let h = hover("load(", 0);
    assert!(
        h.contains("Query[Post].load(*relationships) -> Query[Post]") && h.contains("LEFT JOIN"),
        "{h}"
    );
    let first = hover("author, Post", 0);
    assert!(
        first.contains("relationship author: Author") && first.contains("JOIN authors"),
        "{first}"
    );
    let team = hover("team)", 0);
    assert!(
        team.contains("relationship team: Team | None")
            && team.contains("LEFT JOIN teams AS posts_author_team"),
        "{team}"
    );
    let read = hover("author\n", 0);
    assert!(
        read.contains("relationship author: Author") && read.contains("author_id"),
        "{read}"
    );

    assert_eq!(
        def_at(&mut c, uri, ORM_LOAD, "author, Post", 0),
        ("orm_load_nav.ouro".into(), 15, 4, 10)
    );
    assert_eq!(
        def_at(&mut c, uri, ORM_LOAD, "team)", 0),
        ("orm_load_nav.ouro".into(), 10, 4, 8)
    );
    assert_eq!(
        def_at(&mut c, uri, ORM_LOAD, "author\n", 0),
        ("orm_load_nav.ouro".into(), 15, 4, 10)
    );
}

const LISTING_QUERY: &str = "\
from json import Json
import legacy_orm
from legacy_deps import dependency, Scope
from legacy_orm import DatabaseUrl, Session, model
from legacy_web import group, listing

model Author(table=\"authors\"):
    id: AuthorId
    handle: str


model Post(table=\"posts\"):
    id: PostId
    author: Author
    title: str


record Out implements Json:
    title: str


def to_out(p: Post) -> Out:
    return Out(title=p.title)


group posts(path=\"/posts\", dependencies=[db_url, legacy_orm.database, legacy_orm.session])


listing posts(session: Session, sort=[Post.title.desc, Post.author.handle]) -> list[Out]:
    return session.query(Post).map(to_out)


dependency db_url(scope=Scope.App) -> DatabaseUrl:
    return DatabaseUrl(\":memory:\")
";

/// Hover on a listing's `sort=` setting, its columns, and `.map`.
#[test]
fn listing_query_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/listing_query_nav.ouro";
    c.open(uri, LISTING_QUERY);
    assert!(c.diagnostics(uri).is_empty());
    let mut hover = |needle: &str, nth: usize| hover_at(&mut c, uri, LISTING_QUERY, needle, nth);
    let h = hover("sort=", 0);
    assert!(
        h.contains("ORDER BY title DESC, author.handle, then the id")
            && h.contains("`title`")
            && h.contains("`author.handle`")
            && h.contains("`sorts`"),
        "{h}"
    );
    let h = hover("title.desc", 0);
    assert!(h.contains("posts.title: str"), "{h}");
    let h = hover("handle]", 0);
    assert!(h.contains("handle: str"), "{h}");
    let h = hover("map(to_out", 0);
    assert!(
        h.contains(".map(f) -> MappedQuery") && h.contains("listing"),
        "{h}"
    );
    let (file, line, _, _) = def_at(&mut c, uri, LISTING_QUERY, "title.desc", 0);
    assert_eq!((file.as_str(), line), ("listing_query_nav.ouro", 14));
}

const LISTING_SEARCH: &str = "\
from json import Json
import legacy_orm
from legacy_deps import dependency, Scope
from legacy_orm import DatabaseUrl, Session, model
from legacy_web import group, listing

model Author(table=\"authors\"):
    id: AuthorId
    handle: str


model Post(table=\"posts\"):
    id: PostId
    author: Author
    title: str


record Out implements Json:
    title: str


def to_out(p: Post) -> Out:
    return Out(title=p.title)


group posts(path=\"/posts\", dependencies=[db_url, legacy_orm.database, legacy_orm.session])


listing posts(session: Session, search=[Post.title, Post.author.handle]) -> list[Out]:
    return session.query(Post).map(to_out)


dependency db_url(scope=Scope.App) -> DatabaseUrl:
    return DatabaseUrl(\":memory:\")
";

/// Hover on a listing's `search=` setting and its columns, and go-to-definition.
#[test]
fn listing_search_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/listing_search_nav.ouro";
    c.open(uri, LISTING_SEARCH);
    assert!(c.diagnostics(uri).is_empty());
    let mut hover = |needle: &str, nth: usize| hover_at(&mut c, uri, LISTING_SEARCH, needle, nth);
    let h = hover("search=", 0);
    assert!(
        h.contains("`title`, `author.handle`")
            && h.contains("ignoring case")
            && h.contains("NULL")
            && h.contains("more columns come first")
            && h.contains("`search`")
            && h.contains("422"),
        "{h}"
    );
    let h = hover("title,", 0);
    assert!(h.contains("posts.title: str"), "{h}");
    let h = hover("handle]", 0);
    assert!(h.contains("handle: str"), "{h}");
    let (file, line, _, _) = def_at(&mut c, uri, LISTING_SEARCH, "title,", 0);
    assert_eq!((file.as_str(), line), ("listing_search_nav.ouro", 14));
}

const LISTING_FILTERS: &str = "\
from json import Json
import legacy_orm
from legacy_deps import dependency, Scope
from legacy_orm import DatabaseUrl, Session, model
from legacy_web import group, listing

model Author(table=\"authors\"):
    id: AuthorId
    handle: str


model Post(table=\"posts\"):
    id: PostId
    author: Author
    text: str
    posted_at: DateTime | None


record Out implements Json:
    text: str


def to_out(p: Post) -> Out:
    return Out(text=p.text)


group posts(path=\"/posts\", dependencies=[db_url, legacy_orm.database, legacy_orm.session])


listing posts(session: Session, filters=[Post.text, Post.posted_at, Post.author.handle]) -> list[Out]:
    return session.query(Post).map(to_out)


dependency db_url(scope=Scope.App) -> DatabaseUrl:
    return DatabaseUrl(\":memory:\")
";

/// Hover on a listing's `filters=` setting and its columns, and go-to-definition.
#[test]
fn listing_filters_hover_and_definition() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/listing_filters_nav.ouro";
    c.open(uri, LISTING_FILTERS);
    assert!(c.diagnostics(uri).is_empty());
    let mut hover = |needle: &str, nth: usize| hover_at(&mut c, uri, LISTING_FILTERS, needle, nth);
    let h = hover("filters=", 0);
    assert!(
        h.contains("- `text`: `text`, `enum`")
            && h.contains("- `posted_at`: `date`, `null`")
            && h.contains("- `author.handle`: `text`, `enum`")
            && h.contains("ANDed")
            && h.contains("`filters`")
            && h.contains("422"),
        "{h}"
    );
    let h = hover("text,", 0);
    assert!(h.contains("posts.text: str"), "{h}");
    let h = hover("handle]", 0);
    assert!(h.contains("handle: str"), "{h}");
    let (file, line, _, _) = def_at(&mut c, uri, LISTING_FILTERS, "text,", 0);
    assert_eq!((file.as_str(), line), ("listing_filters_nav.ouro", 14));
}

const GUARDS_HOVER: &str = "\
from json import Json
from legacy_web import Request, Router, group, action


record Denied implements Json:
    status: int = 401


record Conflict implements Json:
    status: int = 409


record Out implements Json:
    ok: bool


def signed_in(request: Request) -> None raises Denied:
    raise Denied()


group things(path=\"/things\", guards=[signed_in])


action things.make(available=True) -> None | Conflict:
    return None


APP = Router(groups=[things])
";

/// Hover on a member shows its guard chain and its error list; hover on the
/// `guards=` setting and on a guard explains them.
#[test]
fn guards_and_errors_hover() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/guards_hover.ouro";
    c.open(uri, GUARDS_HOVER);
    assert!(c.diagnostics(uri).is_empty());
    let mut hover = |needle: &str, nth: usize| hover_at(&mut c, uri, GUARDS_HOVER, needle, nth);
    let h = hover("make(available", 0);
    assert!(h.contains("Guards: signed_in"), "{h}");
    assert!(
        h.contains("Errors:\n- 401 Denied\n- 403 ActionUnavailable\n- 409 Conflict"),
        "{h}"
    );
    let h = hover("guards=", 0);
    assert!(
        h.contains("guards: list of functions") && h.contains("run before the endpoint"),
        "{h}"
    );
    let h = hover("signed_in(request", 0);
    assert!(h.contains("`request` is the request itself."), "{h}");
}

/// Two Router sites with different guards: the hover shows the union.
#[test]
fn guards_and_errors_hover_unions_router_sites() {
    let text = GUARDS_HOVER.replace(
        "APP = Router(groups=[things])\n",
        "def admin(request: Request) -> None raises Banned:\n    raise Banned()\n\n\nAPP = Router(groups=[things])\nOTHER = Router(groups=[things], guards=[admin])\n",
    ).replace(
        "record Conflict",
        "record Banned implements Json:\n    status: int = 403\n\n\nrecord Conflict",
    );
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/guards_hover_sites.ouro";
    c.open(uri, &text);
    assert!(c.diagnostics(uri).is_empty());
    let h = hover_at(&mut c, uri, &text, "make(available", 0);
    assert!(h.contains("Guards: signed_in, admin"), "{h}");
    assert!(
        h.contains("- 401 Denied\n- 403 ActionUnavailable\n- 403 Banned\n- 409 Conflict"),
        "{h}"
    );
}

/// Hover on `serve` shows its signature and what it does.
#[test]
fn serve_hover() {
    let mut c = Client::start();
    c.initialize();
    let uri = "file:///tmp/serve_hover.ouro";
    let text = "from legacy_web import Router, serve\n\nAPP = Router(groups=[])\n\ndef main() -> None:\n    serve(APP, port=0)\n";
    c.open(uri, text);
    c.diagnostics(uri);
    let h = hover_at(&mut c, uri, text, "serve(APP", 0);
    assert!(
        h.contains("def serve(router: Router, port: int) -> None"),
        "{h}"
    );
}
