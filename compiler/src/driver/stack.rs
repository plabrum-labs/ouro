//! Stack space for the compiler's recursive passes.
//!
//! Every stage walks the syntax tree recursively. The parser caps nesting
//! at [`crate::pipeline::parser::MAX_NESTING`] levels, but a debug build at
//! that depth still needs far more than the 2 MiB a test thread or a
//! language-server worker gets by default. So each public entry point
//! (`parse`, `analyze`, `generate`, `check_file`, `compile_file`,
//! `format_source`) runs its work through [`with_large_stack`]: callers
//! never need to think about stack size.

use std::cell::Cell;

/// The stack each compiler worker gets. Only touched pages are committed,
/// so this costs address space, not memory.
pub const STACK_SIZE: usize = 256 << 20;

thread_local! {
    static ON_LARGE_STACK: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` on a thread with a [`STACK_SIZE`] stack, or directly if this
/// thread already has one. A panic in `f` resumes in the caller.
pub fn with_large_stack<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    if ON_LARGE_STACK.with(Cell::get) {
        return f();
    }
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("ouro".into())
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, || {
                ON_LARGE_STACK.with(|on| on.set(true));
                f()
            })
            .expect("couldn't start a compiler thread");
        match worker.join() {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}
