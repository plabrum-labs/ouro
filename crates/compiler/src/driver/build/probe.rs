//! Running the probe program: the generated program that runs the `check`
//! of every checked record built from constants (see
//! `pipeline::codegen::generate_probe`), so a failing check is found while
//! compiling.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{build, build_dir, package_name, BuildError, Profile};

/// How long the probe may run before it is killed.
pub const PROBE_LIMIT: Duration = Duration::from_secs(10);

/// What the probe said about one site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SiteResult {
    /// `check` passed.
    Ok,
    /// `check` raised `Invalid` with this message.
    Err(String),
    /// The probe never reported this site.
    Missing,
}

/// How the probe program ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    /// Exit status 0.
    Finished,
    /// Exited non-zero (a trap); what it printed to stderr.
    Trapped(String),
    /// Still running after [`PROBE_LIMIT`], and killed.
    TimedOut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeRun {
    /// One result for each of the `sites` asked for, in order.
    pub results: Vec<SiteResult>,
    pub ended: Ended,
}

/// Undo the probe's escaping of `\` and newlines.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Read the probe's stdout (`i ok` and `i err <message>` lines) into one
/// result for each of `sites` sites. A line that doesn't parse, or names a
/// site out of range, is ignored.
pub fn parse_output(stdout: &str, sites: usize) -> Vec<SiteResult> {
    let mut results = vec![SiteResult::Missing; sites];
    for line in stdout.lines() {
        let (index, rest) = line.split_once(' ').unwrap_or((line, ""));
        let Ok(i) = index.parse::<usize>() else {
            continue;
        };
        if i >= sites {
            continue;
        }
        if rest == "ok" {
            results[i] = SiteResult::Ok;
        } else if let Some(message) = rest.strip_prefix("err ") {
            results[i] = SiteResult::Err(unescape(message));
        }
    }
    results
}

/// Build `rust` (a probe program) next to the program at `entry` and run it.
pub fn run_probe(rust: &str, entry: &Path, sites: usize) -> Result<ProbeRun, BuildError> {
    let mut dir = build_dir(entry).into_os_string();
    dir.push("-probe");
    let package = format!("{}_probe", package_name(entry));
    let exe = build(rust, &PathBuf::from(dir), &package, Profile::Dev)?;
    let mut child = Command::new(&exe)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| BuildError::Setup(format!("can't start the compile-time check: {e}")))?;
    // Drain both pipes on threads so a chatty probe can't block on a full pipe.
    let drain = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            s.push_str(&String::from_utf8_lossy(&bytes));
            s
        })
    };
    let out = drain(Box::new(child.stdout.take().expect("piped")));
    let err = drain(Box::new(child.stderr.take().expect("piped")));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() >= PROBE_LIMIT => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => {
                return Err(BuildError::Setup(format!(
                    "can't run the compile-time check: {e}"
                )))
            }
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    let ended = match status {
        None => Ended::TimedOut,
        Some(s) if s.success() => Ended::Finished,
        Some(_) => Ended::Trapped(stderr.trim().to_string()),
    };
    Ok(ProbeRun {
        results: parse_output(&stdout, sites),
        ended,
    })
}
