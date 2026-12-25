//! `ouro_rt`: the runtime linked into every Ouro program.
//!
//! Generated code calls these helpers for everything that can fail at run
//! time (integer arithmetic, `int(...)` on a `float`) and for Python-style
//! printing and formatting.
//!
//! **Traps.** A trap prints `runtime error: <what> at <file>:<line>:<col>`
//! to stderr, naming the Ouro source location, and exits with status
//! [`TRAP_EXIT_CODE`] (101).

use std::io::Write as _;
use std::rc::Rc;

mod arith;
pub mod core;
pub mod dates;
mod dicts;
mod iter;
pub mod json;
pub mod lists;
pub mod math;
#[cfg(feature = "orm")]
pub mod orm;
#[cfg(feature = "orm")]
mod orm_glue;
#[cfg(feature = "postgres")]
pub mod postgres;
pub mod regex;
pub mod rust;
pub mod scope;
#[cfg(feature = "orm")]
pub mod sql;
#[cfg(feature = "sqlite")]
pub mod sqlite;
pub use scope as web;
pub mod server;
mod show;
mod strings;
mod unions;

pub use dates::{Date, DateTime};
pub use dicts::*;
pub use lists::*;
pub use show::*;
pub use strings::parse_int;
pub use unions::*;

/// Ouro's `str`.
pub type Str = Rc<str>;

/// The exit status of a program that hits a runtime error.
pub const TRAP_EXIT_CODE: i32 = 101;

/// A location in Ouro source, baked into generated code at each operation
/// that can trap.
#[derive(Debug)]
pub struct Loc {
    pub file: &'static str,
    pub line: u32,
    pub col: u32,
}

/// Stop the program with a runtime error at `loc`.
#[cold]
#[inline(never)]
pub fn trap(what: &str, loc: &Loc) -> ! {
    let _ = std::io::stdout().flush();
    eprintln!(
        "runtime error: {what} at {}:{}:{}",
        loc.file, loc.line, loc.col
    );
    std::process::exit(TRAP_EXIT_CODE)
}

#[cold]
#[inline(never)]
pub(crate) fn overflow(loc: &Loc) -> ! {
    trap("integer overflow", loc)
}

/// Set once stdout carries something other than the program's output: from
/// then on `print` writes to stderr.
static STDOUT_RESERVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn reserve_stdout() {
    STDOUT_RESERVED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn stdout_reserved() -> bool {
    STDOUT_RESERVED.load(std::sync::atomic::Ordering::Relaxed)
}

// ----- entry point -----------------------------------------------------------

/// The stack size for the thread that runs the Ouro `main`: deep non-tail
/// recursion is ordinary in Ouro.
// Unoptimized frames are up to three times larger.
pub const MAIN_STACK_SIZE: usize = (256 << 20) * if cfg!(debug_assertions) { 4 } else { 1 };

/// What a program prints when its recursion uses up the stack. There is no
/// Ouro location: the fault happens in whatever function is deepest.
pub const STACK_OVERFLOW_MESSAGE: &str = "runtime error: stack overflow (recursion too deep)\n";

/// What a program prints when memory runs out.
pub const OUT_OF_MEMORY_MESSAGE: &str = "runtime error: out of memory\n";

/// Run the Ouro `main` on a thread with a large stack and wait for it.
///
/// Stack exhaustion on that thread prints [`STACK_OVERFLOW_MESSAGE`] and
/// exits with [`TRAP_EXIT_CODE`], like any other runtime error (see
/// [`stack_guard`]).
pub fn run_main(main: fn()) {
    // Safety net: if anything inside the program panics, report it as an
    // Ouro runtime error rather than with the implementation's own message.
    std::panic::set_hook(Box::new(|_| {
        let _ = std::io::stdout().flush();
        eprintln!("runtime error: the program stopped unexpectedly");
        std::process::exit(TRAP_EXIT_CODE);
    }));
    stack_guard::install();
    let child = std::thread::Builder::new()
        .name("main".into())
        .stack_size(MAIN_STACK_SIZE)
        .spawn(move || {
            stack_guard::enter_thread();
            main()
        });
    let ok = match child {
        Ok(handle) => handle.join().is_ok(),
        Err(_) => false,
    };
    let _ = std::io::stdout().flush();
    if !ok {
        eprintln!("runtime error: the program could not start or stopped unexpectedly");
        std::process::exit(TRAP_EXIT_CODE);
    }
}

// ----- out of memory -----------------------------------------------------------

/// The system allocator, except that a failed allocation is an Ouro runtime
/// error ([`OUT_OF_MEMORY_MESSAGE`], exit status [`TRAP_EXIT_CODE`]) instead
/// of the default abort with its own message.
pub struct Allocator;

#[cold]
#[inline(never)]
pub(crate) fn out_of_memory() -> ! {
    // Nothing here may allocate. `print` writes whole lines, so standard
    // output has nothing buffered to flush.
    let _ = std::io::stderr().write_all(OUT_OF_MEMORY_MESSAGE.as_bytes());
    std::process::exit(TRAP_EXIT_CODE)
}

// SAFETY: every method forwards to `System` unchanged; a null result never
// returns to the caller.
unsafe impl std::alloc::GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let p = std::alloc::System.alloc(layout);
        if p.is_null() {
            out_of_memory();
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        let p = std::alloc::System.alloc_zeroed(layout);
        if p.is_null() {
            out_of_memory();
        }
        p
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new: usize) -> *mut u8 {
        let p = std::alloc::System.realloc(ptr, layout, new);
        if p.is_null() {
            out_of_memory();
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        std::alloc::System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

// ----- stack overflow ------------------------------------------------------------

/// Turning stack exhaustion into an Ouro runtime error.
///
/// The Ouro `main` thread gets an alternate signal stack, and a `SIGSEGV`
/// / `SIGBUS` handler runs on it. If the faulting address is next to the
/// low end of that thread's stack (its guard page), the program prints
/// [`STACK_OVERFLOW_MESSAGE`] and exits with [`TRAP_EXIT_CODE`]. Any other
/// fault restores the default action and returns, so it happens again and
/// stops the program as it would have without the handler. Generated code is
/// compiled with stack probes, so an overflowing frame always touches the
/// guard page first.
///
/// Implemented for Linux on x86-64 and AArch64, with the few C declarations
/// it needs written out here so the runtime has no dependencies. Elsewhere
/// these are no-ops.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub mod stack_guard {
    use std::sync::atomic::{AtomicUsize, Ordering};

    const SIGBUS: i32 = 7;
    const SIGSEGV: i32 = 11;
    const SA_SIGINFO: i32 = 4;
    const SA_ONSTACK: i32 = 0x0800_0000;
    const SIG_DFL: usize = 0;

    /// How close to the stack's low end a fault must be to count as an
    /// overflow. Far more than a guard page, far less than the stack.
    const WINDOW: usize = 1 << 20;
    /// The alternate signal stack the handler runs on.
    const ALT_STACK_SIZE: usize = 64 << 10;

    /// The C `struct sigaction` (glibc and musl, 64-bit Linux).
    #[repr(C)]
    struct SigAction {
        sa_sigaction: usize,
        sa_mask: [u64; 16],
        sa_flags: i32,
        sa_restorer: usize,
    }

    /// The start of the C `siginfo_t`, through `si_addr`.
    #[repr(C)]
    struct SigInfo {
        si_signo: i32,
        si_errno: i32,
        si_code: i32,
        _pad: i32,
        si_addr: usize,
    }

    /// The C `stack_t`.
    #[repr(C)]
    struct StackT {
        ss_sp: *mut u8,
        ss_flags: i32,
        ss_size: usize,
    }

    /// Room for a `pthread_attr_t` on any 64-bit Linux.
    #[repr(C, align(16))]
    struct PthreadAttr([u8; 128]);

    extern "C" {
        fn sigaction(signum: i32, act: *const SigAction, old: *mut SigAction) -> i32;
        fn sigaltstack(ss: *const StackT, old: *mut StackT) -> i32;
        fn write(fd: i32, buf: *const u8, count: usize) -> isize;
        fn _exit(status: i32) -> !;
        fn pthread_self() -> usize;
        fn pthread_getattr_np(thread: usize, attr: *mut PthreadAttr) -> i32;
        fn pthread_attr_getstack(
            attr: *const PthreadAttr,
            addr: *mut usize,
            size: *mut usize,
        ) -> i32;
        fn pthread_attr_destroy(attr: *mut PthreadAttr) -> i32;
    }

    /// The low end of the Ouro `main` thread's stack, or 0 before it starts.
    static STACK_LOW: AtomicUsize = AtomicUsize::new(0);

    fn action(handler: usize, flags: i32) -> SigAction {
        SigAction {
            sa_sigaction: handler,
            sa_mask: [0; 16],
            sa_flags: flags,
            sa_restorer: 0,
        }
    }

    extern "C" fn on_fault(sig: i32, info: *mut SigInfo, _context: *mut u8) {
        // Only async-signal-safe calls from here on.
        // SAFETY: the kernel passes a valid `siginfo_t` to an `SA_SIGINFO`
        // handler.
        let addr = unsafe { (*info).si_addr };
        let low = STACK_LOW.load(Ordering::Relaxed);
        if low != 0 && addr.abs_diff(low) < WINDOW {
            let msg = super::STACK_OVERFLOW_MESSAGE.as_bytes();
            // SAFETY: `write` and `_exit` are async-signal-safe.
            unsafe {
                write(2, msg.as_ptr(), msg.len());
                _exit(super::TRAP_EXIT_CODE);
            }
        }
        // Some other fault: let it happen again with the default action.
        let default = action(SIG_DFL, 0);
        // SAFETY: a valid `sigaction` struct.
        unsafe {
            sigaction(sig, &default, std::ptr::null_mut());
        }
    }

    /// Install the fault handler (process-wide).
    pub fn install() {
        let handler = action(on_fault as usize, SA_SIGINFO | SA_ONSTACK);
        for sig in [SIGSEGV, SIGBUS] {
            // SAFETY: a valid `sigaction` struct; the handler only makes
            // async-signal-safe calls.
            unsafe {
                sigaction(sig, &handler, std::ptr::null_mut());
            }
        }
    }

    /// Call first thing on the thread that runs the Ouro `main`: give it an
    /// alternate signal stack and record where its stack ends.
    pub fn enter_thread() {
        let alt: &'static mut [u8] = Box::leak(vec![0u8; ALT_STACK_SIZE].into_boxed_slice());
        let ss = StackT {
            ss_sp: alt.as_mut_ptr(),
            ss_flags: 0,
            ss_size: alt.len(),
        };
        // SAFETY: `alt` lives for the rest of the program.
        unsafe {
            sigaltstack(&ss, std::ptr::null_mut());
        }
        STACK_LOW.store(stack_low(), Ordering::Relaxed);
    }

    /// The lowest address of the current thread's stack.
    fn stack_low() -> usize {
        let mut attr = PthreadAttr([0; 128]);
        let (mut addr, mut size) = (0usize, 0usize);
        // SAFETY: `attr` has room for a `pthread_attr_t`, and is destroyed
        // only after a successful `pthread_getattr_np`.
        unsafe {
            if pthread_getattr_np(pthread_self(), &mut attr) == 0 {
                let ok = pthread_attr_getstack(&attr, &mut addr, &mut size) == 0;
                pthread_attr_destroy(&mut attr);
                if ok && addr != 0 {
                    return addr;
                }
            }
        }
        // Estimate from where the stack is now: near its top.
        let here = 0u8;
        (&here as *const u8 as usize).saturating_sub(super::MAIN_STACK_SIZE)
    }
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
pub mod stack_guard {
    //! Not implemented on this platform: a stack overflow stops the
    //! program with the platform's own message.
    pub fn install() {}
    pub fn enter_thread() {}
}

#[cfg(test)]
mod json_tests;
#[cfg(all(test, feature = "postgres"))]
mod postgres_tests;
#[cfg(test)]
mod regex_tests;
#[cfg(all(test, feature = "sqlite"))]
mod sqlite_tests;
#[cfg(test)]
mod tests;

/// Keeps optionals flat inside generic code. `T | None` is `Option<T>`, so at
/// an optional `T` it would nest; `canon` turns the nested `Some(None)` into
/// `None` (and `Some(())` into `None` when `T` is `None`), so equal values
/// have equal representations. Every Ouro type implements it; only
/// `Option<T>` and `()` change anything.
pub trait Nullable: Sized {
    fn canon(o: Option<Self>) -> Option<Self> {
        o
    }

    /// Feeds a `dict` index. Equal values must hash equally; a type that
    /// writes nothing (a record or enum) puts every key in one bucket, and
    /// lookup falls back to `==`.
    fn dict_hash(&self, _: &mut std::collections::hash_map::DefaultHasher) {}
}

macro_rules! hashed {
    ($($t:ty),+) => { $(impl Nullable for $t {
        fn dict_hash(&self, h: &mut std::collections::hash_map::DefaultHasher) {
            std::hash::Hash::hash(self, h);
        }
    })+ };
}
hashed!(i64, bool, Str, Date, DateTime);
impl Nullable for f64 {}
impl<T: Nullable> Nullable for List<T> {
    fn dict_hash(&self, h: &mut std::collections::hash_map::DefaultHasher) {
        for x in self.as_slice() {
            x.dict_hash(h);
        }
    }
}
impl<K, V> Nullable for Dict<K, V> {}
impl Nullable for () {
    fn canon(_: Option<()>) -> Option<()> {
        None
    }
}
impl<T: Nullable> Nullable for Option<T> {
    fn dict_hash(&self, h: &mut std::collections::hash_map::DefaultHasher) {
        if let Some(x) = self {
            x.dict_hash(h);
        }
    }
    fn canon(o: Option<Option<T>>) -> Option<Option<T>> {
        match o {
            Some(None) => None,
            o => o,
        }
    }
}

macro_rules! nullable_tuples {
    ($(($($t:ident $i:tt),+))+) => { $(impl<$($t: Nullable),+> Nullable for ($($t,)+) {
        fn dict_hash(&self, h: &mut std::collections::hash_map::DefaultHasher) {
            $(self.$i.dict_hash(h);)+
        }
    })+ };
}
nullable_tuples! { (A 0) (A 0, B 1) (A 0, B 1, C 2) (A 0, B 1, C 2, D 3) (A 0, B 1, C 2, D 3, E 4) (A 0, B 1, C 2, D 3, E 4, F 5) (A 0, B 1, C 2, D 3, E 4, F 5, G 6) (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7) (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8) (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9) (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10) (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11) }

// ----- functions -------------------------------------------------------------

/// A function value: `Func<dyn Fn(A, B) -> Result<R, crate::__Raised>>`.
/// Every function value returns a `Result`, whatever it raises. Cloning is an
/// `Rc` increment.
pub struct Func<F: ?Sized>(pub Rc<F>);

impl<F: ?Sized> Clone for Func<F> {
    fn clone(&self) -> Self {
        Func(self.0.clone())
    }
}

impl<F: ?Sized> Nullable for Func<F> {}

/// Sort-key order: total, so a sort never fails.
pub trait Key {
    fn key_cmp(&self, other: &Self) -> std::cmp::Ordering;
}

impl Key for i64 {
    fn key_cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.cmp(o)
    }
}

/// IEEE total order (`-0.0` before `0.0`), except that every `nan` sorts
/// after every number whatever its sign bit. `total_cmp` alone puts a
/// negative `nan` (from `-x`, or `inf - inf` on x86) before `-inf`.
impl Key for f64 {
    fn key_cmp(&self, o: &Self) -> std::cmp::Ordering {
        match (self.is_nan(), o.is_nan()) {
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (false, false) => self.total_cmp(o),
        }
    }
}

impl Key for Str {
    fn key_cmp(&self, o: &Self) -> std::cmp::Ordering {
        (**self).cmp(&**o)
    }
}

impl Key for Date {
    fn key_cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.cmp(o)
    }
}

impl Key for DateTime {
    fn key_cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.cmp(o)
    }
}

macro_rules! key_tuples {
    ($(($($t:ident $i:tt),+))+) => {
        $(impl<$($t: Key),+> Key for ($($t,)+) {
            fn key_cmp(&self, o: &Self) -> std::cmp::Ordering {
                std::cmp::Ordering::Equal$(.then_with(|| self.$i.key_cmp(&o.$i)))+
            }
        })+
    };
}
key_tuples! {
    (A 0)
    (A 0, B 1)
    (A 0, B 1, C 2)
    (A 0, B 1, C 2, D 3)
    (A 0, B 1, C 2, D 3, E 4)
    (A 0, B 1, C 2, D 3, E 4, F 5)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11)
}

/// The `Rc` inside a generated recursive enum or record. It never drops
/// its contents by itself: the owning wrapper's `Drop` calls [`Link::release`],
/// which frees a chain of same-type values in a loop instead of recursing, so
/// freeing a long linked structure uses constant stack.
pub struct Link<D>(std::mem::ManuallyDrop<Rc<D>>);

impl<D> Link<D> {
    pub fn new(d: D) -> Link<D> {
        Link(std::mem::ManuallyDrop::new(Rc::new(d)))
    }

    /// A new reference to the same value.
    pub fn rc(&self) -> Rc<D> {
        Rc::clone(&self.0)
    }

    /// Gives up this reference; call it only from the owner's `Drop`. If it
    /// was the last one, `children` pushes a reference to every same-type
    /// value held directly inside, and those are freed in turn, each only if
    /// that was its last reference too.
    pub fn release(&mut self, children: impl Fn(&D, &mut Vec<Rc<D>>)) {
        // SAFETY: the owner is being dropped, so `self.0` is never used again.
        let first = unsafe { std::mem::ManuallyDrop::take(&mut self.0) };
        let mut stack: Vec<Rc<D>> = Vec::new();
        let mut next = Some(first);
        while let Some(rc) = next.take().or_else(|| stack.pop()) {
            if let Ok(d) = Rc::try_unwrap(rc) {
                children(&d, &mut stack);
            }
        }
    }
}

/// Pending frees for types that hold each other (A holds B holds A): each
/// item frees one value and may push more.
#[derive(Default)]
pub struct Work(Vec<WorkItem>);

/// One pending free in a [`Work`] list.
pub type WorkItem = Box<dyn FnOnce(&mut Work)>;

impl Work {
    pub fn push(&mut self, item: WorkItem) {
        self.0.push(item);
    }
}

impl<D> Link<D> {
    /// Like [`Link::release`], for a group of types that hold each other.
    /// `reap` frees one value if the given reference was the last, pushing
    /// closures for the group's values held inside it onto the worklist.
    pub fn release_group(&mut self, reap: fn(Rc<D>, &mut Work)) {
        // SAFETY: the owner is being dropped, so `self.0` is never used again.
        let first = unsafe { std::mem::ManuallyDrop::take(&mut self.0) };
        let mut work = Work::default();
        reap(first, &mut work);
        while let Some(item) = work.0.pop() {
            item(&mut work);
        }
    }
}

impl<D> Clone for Link<D> {
    fn clone(&self) -> Self {
        Link(std::mem::ManuallyDrop::new(Rc::clone(&self.0)))
    }
}

impl<D> std::ops::Deref for Link<D> {
    type Target = D;
    fn deref(&self) -> &D {
        &self.0
    }
}

impl<D: PartialEq> PartialEq for Link<D> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}
