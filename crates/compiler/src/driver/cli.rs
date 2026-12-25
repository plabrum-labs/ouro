//! The commands: `check`, `run`, `build`, `emit`, `fmt`, `lsp`, and their usage text.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::driver::build as project;

/// The exit code for an internal compiler error.
const ICE_EXIT: u8 = 3;
use crate::driver::diag::render_all;
use crate::driver::span::SourceMap;
use crate::{check_project, compile_project, Compiled, ProjectSpec};

const USAGE: &str = "\
usage: ouro <command> <file|dir>
       ouro <command> --help
       ouro lsp
       ouro fmt [--check] <file|dir>
       ouro build <file> [-o <output>]

commands:
  check   report syntax and type errors
  fmt     format source files in place (--check: only list files that would change)
  lsp     run the language server
  run     compile and run a program
  build   compile a program
  emit    print generated code (for compiler debugging)
";

/// `ouro <command> --help`: that command's arguments, flags and what it does.
fn command_usage(command: &str) -> &'static str {
    match command {
        "check" => {
            "\
usage: ouro check <file|dir>

Report syntax and type errors without running anything. Given a directory,
checks every .ouro file in it. Exits 0 if there are no errors, 1 otherwise.
"
        }
        "fmt" => {
            "\
usage: ouro fmt [--check] <file|dir>

Format source files in place. Given a directory, formats every .ouro file in it.

flags:
  --check   don't write; list the files that would change (exit 1 if any)
"
        }
        "lsp" => {
            "\
usage: ouro lsp

Run the language server on stdin/stdout, for editors. Takes no arguments.
"
        }
        "run" => {
            "\
usage: ouro run <file>

Compile a program and run it. Exits with the program's own status.
"
        }
        "build" => {
            "\
usage: ouro build <file> [-o <output>]

Compile a program to an executable without running it.

flags:
  -o <output>   where to write the executable
"
        }
        "emit" => {
            "\
usage: ouro emit <file>

Print the generated code for a program (for compiler debugging).
"
        }
        _ => USAGE,
    }
}

/// Run the command named by `args` (the arguments after the program name).
pub fn dispatch(args: &[String]) -> ExitCode {
    if let Some(command) = args.first().filter(|c| COMMANDS.contains(&c.as_str())) {
        if let Err(code) = check_options(command, &args[1..]) {
            return code;
        }
    }
    match args.first().map(String::as_str) {
        Some("check") => match &args[1..] {
            [path] => check(Path::new(path)),
            _ => usage_error("`ouro check` takes exactly one file or directory"),
        },
        Some("run") => match &args[1..] {
            [path] => run(Path::new(path)),
            _ => usage_error("`ouro run` takes exactly one file"),
        },
        Some("emit") => match &args[1..] {
            [path] => emit(Path::new(path)),
            _ => usage_error("`ouro emit` takes exactly one file"),
        },
        Some("build") => match &args[1..] {
            [path] => build(Path::new(path), None),
            [path, o, out] | [o, out, path] if o == "-o" => {
                build(Path::new(path), Some(Path::new(out)))
            }
            _ => usage_error("usage: `ouro build <file> [-o <output>]`"),
        },
        Some("fmt") => match &args[1..] {
            [flag, path] if flag == "--check" => fmt(Path::new(path), true),
            [path] if path != "--check" => fmt(Path::new(path), false),
            _ => usage_error("usage: `ouro fmt [--check] <file|dir>`"),
        },
        Some("lsp") => match &args[1..] {
            [] => ExitCode::from(crate::lsp::run_stdio() as u8),
            _ => usage_error("`ouro lsp` takes no arguments"),
        },
        // Not in the usage: what `just builtins` runs.
        Some("write-builtins") => match &args[1..] {
            [path] => write_builtins(Path::new(path)),
            _ => usage_error("`ouro write-builtins` takes the file to write"),
        },
        // Not in the usage: what `just syntax` runs.
        Some("write-syntax") => match &args[1..] {
            [path] => write_syntax(Path::new(path)),
            _ => usage_error("`ouro write-syntax` takes the `macros.ouro` to rewrite"),
        },
        Some("-h" | "--help" | "help") => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => usage_error(&format!("unknown command `{other}`")),
        None => usage_error("missing command"),
    }
}

const COMMANDS: [&str; 6] = ["check", "fmt", "lsp", "run", "build", "emit"];

/// Before a command runs: `-h`/`--help` anywhere prints the usage, and an
/// option the command doesn't know is a usage error (not a file name).
fn check_options(command: &str, args: &[String]) -> Result<(), ExitCode> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{}", command_usage(command));
        return Err(ExitCode::SUCCESS);
    }
    let known: &[&str] = match command {
        "fmt" => &["--check"],
        "build" => &["-o"],
        _ => &[],
    };
    let mut args = args.iter();
    while let Some(a) = args.next() {
        if a == "-o" && command == "build" {
            // Its value is a path, whatever it looks like.
            args.next();
            continue;
        }
        if a.starts_with('-') && a.len() > 1 && !known.contains(&a.as_str()) {
            return Err(usage_error(&format!("unknown option `{a}`")));
        }
    }
    Ok(())
}

fn usage_error(message: &str) -> ExitCode {
    eprintln!("error: {message}\n\n{USAGE}");
    ExitCode::from(2)
}

/// Collect `.ouro` files under `dir`, recursively, in sorted order.
fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for path in entries {
        let hidden = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        if hidden {
            // `.ouro/` holds generated build projects.
            continue;
        }
        if path.is_dir() {
            collect(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "ouro") {
            out.push(path);
        }
    }
    Ok(())
}

fn read_file(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// The project a `<file|dir>` argument names: a directory is a project of
/// every `.ouro` file under it; a file is a program of that file and what it
/// imports.
fn spec_of(path: &Path) -> Result<ProjectSpec, ExitCode> {
    if path.is_dir() {
        let files = files_of(path)?;
        Ok(ProjectSpec::of_dir(path, files))
    } else {
        Ok(ProjectSpec::of_file(path))
    }
}

fn check(path: &Path) -> ExitCode {
    let spec = match spec_of(path) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let mut map = SourceMap::new();
    let diags = check_project(&mut map, &spec, &read_file);
    let mut failed = diags.iter().any(|d| d.is_error());
    eprint!("{}", render_all(&diags, &map));
    for file in &spec.files {
        if let Err(e) = read_file(file) {
            eprintln!("error: can't read `{}`: {e}", file.display());
            failed = true;
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The files named by a `<file|dir>` argument.
fn files_of(path: &Path) -> Result<Vec<PathBuf>, ExitCode> {
    let mut files = Vec::new();
    if path.is_dir() {
        if let Err(e) = collect(path, &mut files) {
            eprintln!("error: can't read directory `{}`: {e}", path.display());
            return Err(ExitCode::from(2));
        }
    } else {
        files.push(path.to_path_buf());
    }
    Ok(files)
}

/// `ouro fmt [--check]`. A file with syntax errors is left untouched and
/// its diagnostics printed, as `ouro check` prints them.
fn fmt(path: &Path, check: bool) -> ExitCode {
    let files = match files_of(path) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let mut unreadable = false;
    let mut failed = false;
    for file in files {
        let shown = file.display().to_string();
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("error: can't read `{shown}`: {e}");
                unreadable = true;
                continue;
            }
        };
        match crate::format_source(&text) {
            Ok(formatted) if formatted == text => {}
            Ok(_) if check => {
                println!("would reformat: {shown}");
                failed = true;
            }
            Ok(formatted) => match std::fs::write(&file, formatted) {
                Ok(()) => println!("reformatted: {shown}"),
                Err(e) => {
                    eprintln!("error: can't write `{shown}`: {e}");
                    unreadable = true;
                }
            },
            Err(diags) => {
                let mut map = SourceMap::new();
                map.add(shown, text);
                eprint!("{}", render_all(&diags, &map));
                failed = true;
            }
        }
    }
    if unreadable {
        ExitCode::from(2)
    } else if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Check and generate code for a program: a file, or a directory with a
/// `main.ouro`. On failure, the diagnostics have been printed and the exit
/// code is returned. Also returns the entry file.
fn compile(path: &Path) -> Result<(Compiled, PathBuf), ExitCode> {
    let spec = spec_of(path)?;
    let entry = spec.entry.clone().unwrap_or_else(|| path.join("main.ouro"));
    for file in &spec.files {
        if let Err(e) = read_file(file) {
            eprintln!("error: can't read `{}`: {e}", file.display());
            return Err(ExitCode::from(2));
        }
    }
    let mut map = SourceMap::new();
    match compile_project(&mut map, &spec, &read_file) {
        Ok(c) => {
            eprint!("{}", render_all(&c.warnings, &map));
            Ok((c, entry))
        }
        Err(e) => {
            eprint!("{}", e.render(&map));
            Err(ExitCode::FAILURE)
        }
    }
}

/// Compile and build; returns the binary's path.
fn build_binary(path: &Path, profile: project::Profile) -> Result<PathBuf, ExitCode> {
    let (compiled, entry) = compile(path)?;
    let dir = project::build_dir(&entry);
    let package = project::package_name(&entry);
    project::build(&compiled.rust, &dir, &package, profile).map_err(|e| {
        eprintln!("{e}");
        match e {
            project::BuildError::Ice { .. } => ExitCode::from(ICE_EXIT),
            project::BuildError::Setup(_) => ExitCode::from(2),
        }
    })
}

fn run(path: &Path) -> ExitCode {
    let exe = match build_binary(path, project::Profile::Dev) {
        Ok(exe) => exe,
        Err(code) => return code,
    };
    match std::process::Command::new(&exe).status() {
        Ok(status) => match status.code() {
            Some(c) => ExitCode::from(c as u8),
            None => {
                eprintln!("{}", killed_message(signal_of(&status)));
                ExitCode::from(134)
            }
        },
        Err(e) => {
            eprintln!("error: can't start the program: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(unix)]
fn signal_of(status: &std::process::ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(status)
}

#[cfg(not(unix))]
fn signal_of(_: &std::process::ExitStatus) -> Option<i32> {
    None
}

/// What `ouro run` says when the program was stopped from outside: by the
/// system (most often for using too much memory) or by the user.
fn killed_message(signal: Option<i32>) -> String {
    match signal {
        Some(9) => "runtime error: the program was killed by the system (signal 9); it may have run out of memory".into(),
        Some(n) => format!("runtime error: the program was stopped by signal {n}"),
        None => "runtime error: the program was stopped".into(),
    }
}

fn build(path: &Path, out: Option<&Path>) -> ExitCode {
    let exe = match build_binary(path, project::Profile::Release) {
        Ok(exe) => exe,
        Err(code) => return code,
    };
    let out = match out {
        Some(o) => o.to_path_buf(),
        None => {
            let stem = path.file_stem().unwrap_or(path.as_os_str());
            PathBuf::from(stem).with_extension(std::env::consts::EXE_EXTENSION)
        }
    };
    match std::fs::copy(&exe, &out) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: can't write `{}`: {e}", out.display());
            ExitCode::from(2)
        }
    }
}

fn emit(path: &Path) -> ExitCode {
    match compile(path) {
        Ok((c, _)) => {
            print!("{}", c.rust);
            ExitCode::SUCCESS
        }
        Err(code) => code,
    }
}

fn write_syntax(path: &Path) -> ExitCode {
    let written = std::fs::read_to_string(path).and_then(|src| {
        let new = crate::constructs::macros::kinds::replace(&src)
            .ok_or_else(|| std::io::Error::other("it has no section made from the schema"))?;
        std::fs::write(path, new)
    });
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: can't rewrite `{}`: {e}", path.display());
            ExitCode::from(2)
        }
    }
}

fn write_builtins(path: &Path) -> ExitCode {
    let rust = match crate::constructs::macros::builtins_rust() {
        Ok(rust) => rust,
        Err(e) => {
            eprintln!("error: the built-in macros don't compile:\n{e}");
            return ExitCode::from(1);
        }
    };
    let tmp = path.with_extension("rs.tmp");
    match std::fs::write(&tmp, rust).and_then(|()| std::fs::rename(&tmp, path)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: can't write `{}`: {e}", path.display());
            ExitCode::from(2)
        }
    }
}
