//! The `ouro` command-line tool.
//!
//! Exit codes: 0 success; 1 the program has errors; 2 bad usage or an
//! unreadable file; 3 internal compiler error (the compiler panicked, or
//! generated code failed to build). `ouro run` otherwise exits with the program's own status, which
//! is 101 after a runtime error.

use std::process::ExitCode;

/// The exit code for an internal compiler error.
const ICE_EXIT: u8 = 3;

const ICE_MESSAGE: &str = "internal compiler error: the compiler stopped unexpectedly. This is a bug in Ouro, not in your program.";

/// Set `OURO_ICE_DETAILS=1` to also see where the compiler panicked.
const ICE_DETAILS_VAR: &str = "OURO_ICE_DETAILS";

/// Set to make the compiler panic on purpose, so tests can see what a
/// compiler bug looks like to the user.
const TEST_PANIC_VAR: &str = "OURO_TEST_INTERNAL_PANIC";

fn main() -> ExitCode {
    // A compiler panic is our bug: say so in Ouro's words, not with the
    // implementation's panic message.
    std::panic::set_hook(Box::new(|info| {
        eprintln!("{ICE_MESSAGE}");
        if std::env::var_os(ICE_DETAILS_VAR).is_some_and(|v| !v.is_empty() && v != "0") {
            eprintln!("  = details: {info}");
        }
    }));
    // The compiler's stages recurse over the syntax tree; run them all on
    // one large stack (see `ouro::driver::stack`).
    match std::panic::catch_unwind(|| ouro::driver::stack::with_large_stack(real_main)) {
        Ok(code) => code,
        Err(_) => ExitCode::from(ICE_EXIT),
    }
}

fn real_main() -> ExitCode {
    if std::env::var_os(TEST_PANIC_VAR).is_some() {
        panic!("{TEST_PANIC_VAR} is set");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    ouro::driver::cli::dispatch(&args)
}
