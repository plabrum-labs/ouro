//! Running macros: the built-in ones in this process, a user's macro
//! library as a program of its own (built once per change, then cached by
//! the hash of its Rust), one process per library per compile.

use ouro_syntax::Kind;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ouro_syntax::macros::Node;

use crate::driver::build;

pub const MACRO_LIMIT: Duration = Duration::from_secs(10);

static BACKGROUND: AtomicBool = AtomicBool::new(false);
static BUILDING: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
/// Background builds that failed, by the program they were to make.
static FAILED: Mutex<Option<HashMap<PathBuf, String>>> = Mutex::new(None);

/// Build macro libraries on a thread of their own and don't wait for them,
/// as the language server must: their uses go unexpanded until it's done.
pub fn build_in_background() {
    BACKGROUND.store(true, Ordering::Relaxed);
}

/// What a macro made, and what it added to compile-time lists.
pub(crate) struct Ran {
    pub node: Node,
    pub collected: Vec<(Node, Node)>,
}

/// A built library: its program, and the process running it once a use
/// needs it.
struct Lib {
    exe: PathBuf,
    proc: Option<Proc>,
    /// A shared lock on the build's directory, so cleanup leaves it alone.
    _lock: std::fs::File,
}

struct Proc {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    stderr: std::thread::JoinHandle<String>,
}

pub(crate) struct Runner {
    /// Where built macro libraries go: `<root>/.ouro/macros/`.
    pub root: Option<PathBuf>,
    libs: HashMap<String, Result<Lib, String>>,
    /// The number the next name a quote renames gets.
    pub counter: i64,
}

impl Drop for Runner {
    fn drop(&mut self) {
        for lib in self.libs.values_mut().flatten() {
            if let Some(p) = &mut lib.proc {
                let _ = p.child.kill();
                let _ = p.child.wait();
            }
        }
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl Runner {
    pub(crate) fn new(root: Option<PathBuf>) -> Runner {
        Runner {
            root,
            libs: HashMap::new(),
            counter: 1,
        }
    }

    pub(crate) fn run_builtin(
        &mut self,
        name: &str,
        node: Node,
        definition: &mut dyn FnMut(Node) -> Node,
    ) -> Result<Ran, String> {
        ouro_syntax::macros::set_counter(self.counter);
        let out = ouro_syntax::macros::with_host(definition, || ouro_builtins::expand(name, node));
        self.counter = ouro_syntax::macros::counter();
        let collected = ouro_syntax::macros::take_collected();
        match out {
            Some(node) => Ok(Ran { node, collected }),
            None => Err(format!(
                "the built-in macro `{name}` is missing from this compiler (run `just builtins`)"
            )),
        }
    }

    pub(crate) fn has_library(&self, lib: &str) -> bool {
        self.libs.contains_key(lib)
    }

    /// Build (or reuse) the program for macro library `lib` from its Rust.
    pub(crate) fn start(&mut self, lib: &str, rust: Result<String, String>) {
        let ready = rust.and_then(|rust| self.ready(lib, &rust));
        self.libs.insert(lib.to_string(), ready);
    }

    fn ready(&self, lib: &str, rust: &str) -> Result<Lib, String> {
        let Some(root) = &self.root else {
            return Err(
                "macros from a library can't run here: the program has no directory".into(),
            );
        };
        let key = lib_key(lib);
        let id = format!("{key}_{:016x}", fnv1a(rust.as_bytes()));
        let dir = root.join(".ouro/macros").join(&id);
        let exe = dir.join(format!("macro{}", std::env::consts::EXE_SUFFIX));
        let lock = lock_shared(&dir)
            .map_err(|e| format!("couldn't keep the macro library `{lib}`: {e}"))?;
        if !exe.is_file() {
            if BACKGROUND.load(Ordering::Relaxed) {
                return Err(build_elsewhere(lib, rust, dir, key, exe));
            }
            build_library(lib, rust, &dir, &key, &exe)?;
        }
        Ok(Lib {
            exe,
            proc: None,
            _lock: lock,
        })
    }

    /// Run macro `name` of library `lib` on `node`. `definition` answers
    /// the macro's `definition(name)` requests.
    pub(crate) fn run(
        &mut self,
        lib: &str,
        name: &str,
        node: Node,
        definition: &mut dyn FnMut(Node) -> Node,
    ) -> Result<Ran, String> {
        let counter = self.counter;
        let built = match self.libs.get_mut(lib) {
            Some(Ok(b)) => b,
            Some(Err(e)) => return Err(e.clone()),
            None => return Err(format!("the macro library `{lib}` wasn't built")),
        };
        if built.proc.is_none() {
            built.proc = Some(spawn_exe(&built.exe)?);
        }
        let proc = built.proc.as_mut().expect("started");
        match talk(proc, name, node, counter, definition) {
            Ok((ran, next)) => {
                self.counter = next;
                Ok(ran)
            }
            Err(e) => {
                // The next use starts the library again.
                let mut p = built.proc.take().expect("started");
                let _ = p.child.kill();
                let _ = p.child.wait();
                let stderr = p.stderr.join().unwrap_or_default();
                let stderr = stderr.trim();
                if stderr.is_empty() {
                    Err(e)
                } else {
                    Err(format!("{e}: {stderr}"))
                }
            }
        }
    }
}

/// The part of a build's directory name that names library `lib`: readable,
/// and with a hash of the exact name, so `a.b` and `a_b` differ.
pub(super) fn lib_key(lib: &str) -> String {
    let readable = lib.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    format!("{readable}-{:08x}", fnv1a(lib.as_bytes()) as u32)
}

/// A shared lock on `dir`'s lock file, made if missing.
pub(super) fn lock_shared(dir: &Path) -> std::io::Result<std::fs::File> {
    std::fs::create_dir_all(dir)?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("lock"))?;
    f.lock_shared()?;
    Ok(f)
}

/// Start building `exe` on a thread of its own, unless that is under way;
/// the error to report meanwhile, or the one the build failed with.
pub(super) fn build_elsewhere(
    lib: &str,
    rust: &str,
    dir: PathBuf,
    key: String,
    exe: PathBuf,
) -> String {
    let failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = failed.as_ref().and_then(|f| f.get(&exe)) {
        return e.clone();
    }
    drop(failed);
    let mut building = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
    if building
        .get_or_insert_with(HashSet::new)
        .insert(exe.clone())
    {
        let (lib, rust) = (lib.to_string(), rust.to_string());
        std::thread::spawn(move || {
            let lock = lock_shared(&dir);
            let built = lock
                .map_err(|e| format!("couldn't keep the macro library `{lib}`: {e}"))
                .and_then(|_lock| build_library(&lib, &rust, &dir, &key, &exe));
            if let Err(e) = built {
                let mut failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
                failed
                    .get_or_insert_with(HashMap::new)
                    .insert(exe.clone(), e);
            }
            let mut building = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
            building.get_or_insert_with(HashSet::new).remove(&exe);
        });
    }
    format!("the macro library `{lib}` is being built; its macros run once it's ready")
}

/// Build library `lib` into `exe` (`dir` is locked), then remove its other
/// builds that nothing is using.
fn build_library(lib: &str, rust: &str, dir: &Path, key: &str, exe: &Path) -> Result<(), String> {
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    let id = id.unwrap_or_default();
    let package = format!("ouro_macros_{id}");
    let built = build::build(rust, dir, &package, build::Profile::Dev)
        .map_err(|e| format!("couldn't build the macro library `{lib}`: {e}"))?;
    let keep = |e: std::io::Error| format!("couldn't keep the macro library `{lib}`: {e}");
    let part = dir.join(format!("macro.{}.part", std::process::id()));
    std::fs::copy(&built, &part).map_err(keep)?;
    std::fs::rename(&part, exe).map_err(keep)?;
    let _ = std::fs::remove_file(&built);
    if let Some(parent) = dir.parent() {
        remove_older(parent, key, &id);
    }
    Ok(())
}

/// Remove the builds of library `key` in `parent` other than `id`, except
/// those a compile is using.
pub(super) fn remove_older(parent: &Path, key: &str, id: &str) {
    for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        let file_name = entry.file_name();
        let other = file_name.to_string_lossy();
        let older = other
            .strip_prefix(key)
            .and_then(|r| r.strip_prefix('_'))
            .is_some_and(|hash| hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()));
        if !older || other == id {
            continue;
        }
        let Ok(lock) = std::fs::File::open(entry.path().join("lock")) else {
            continue;
        };
        if lock.try_lock().is_ok() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn spawn_exe(exe: &Path) -> Result<Proc, String> {
    let mut child = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't start a macro library: {e}"))?;
    let stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let (tx, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let stderr = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    Ok(Proc {
        child,
        stdin,
        lines,
        stderr,
    })
}

fn talk(
    p: &mut Proc,
    name: &str,
    node: Node,
    counter: i64,
    definition: &mut dyn FnMut(Node) -> Node,
) -> Result<(Ran, i64), String> {
    let send = |p: &mut Proc, n: &Node| -> Result<(), String> {
        writeln!(p.stdin, "{}", n.to_json())
            .and_then(|()| p.stdin.flush())
            .map_err(|_| format!("macro `{name}` stopped"))
    };
    send(p, &Node::new(Kind::Expand, name, vec![node], counter))?;
    let start = Instant::now();
    loop {
        let left = MACRO_LIMIT.saturating_sub(start.elapsed());
        let line = match p.lines.recv_timeout(left) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!("macro `{name}` didn't finish (over 10 seconds)"))
            }
            Err(RecvTimeoutError::Disconnected) => return Err(format!("macro `{name}` stopped")),
        };
        let msg = Node::from_json(&line)
            .map_err(|e| format!("macro `{name}` said something odd: {e}"))?;
        match msg.kind {
            Kind::Definition => {
                let asked = msg
                    .children
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| Node::leaf(Kind::Absent, "", -1));
                let answer = definition(asked);
                send(p, &answer)?;
            }
            Kind::Reply => {
                let next = msg.at;
                let mut kids = msg.children.into_iter();
                let node = kids
                    .next()
                    .unwrap_or_else(|| Node::leaf(Kind::Absent, "", -1));
                let collected = kids
                    .next()
                    .map(|c| {
                        c.children
                            .into_iter()
                            .filter_map(|pair| {
                                let mut it = pair.children.into_iter();
                                Some((it.next()?, it.next()?))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                return Ok((Ran { node, collected }, next));
            }
            _ => return Err(format!("macro `{name}` said something odd")),
        }
    }
}
