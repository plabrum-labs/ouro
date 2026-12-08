# List the recipes
default:
    @just --list

# Check, compile and run a program: just run examples/life/main.ouro
run file:
    cargo run -q -p ouro -- run {{file}}

# Report errors in a program without running it
check file:
    cargo run -q -p ouro -- check {{file}}

# Build the compiler
build:
    cargo build

# Fast check while editing: compile the compiler and its tests, run nothing
compile:
    cargo build -p ouro --all-targets

# Unit tests: in-process and fast. The loop while editing
test filter="":
    cargo test -p ouro -p ouro_builtins --lib {{filter}}
    cargo test -p ouro_rt --features orm --lib {{filter}}

# The smoke test: every example through check, fmt, run, the LSP and tree-sitter
smoke:
    cargo test -p ouro --test smoke

# Check formatting, then clippy with warnings as errors
lint:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy -p ouro_rt --features orm --all-targets -- -D warnings

# Format the code, then apply clippy fixes
fix:
    cargo fmt --all
    cargo clippy --fix --allow-dirty --workspace --all-targets

# Lint, unit tests, smoke test: run before calling any change done
ci: lint test smoke

# Rewrite fmt cases and examples' expected.stdout (review the diff afterwards)
snapshots:
    UPDATE_SNAPSHOTS=1 cargo test -p ouro

# Build the Neovim parser (editors/tree-sitter-ouro/build/ouro.so)
parser:
    make -C editors/tree-sitter-ouro

# Regenerate the Rust for the built-in macros after editing them
builtins:
    cargo run -q -p ouro -- write-builtins builtins/src/generated.rs

# Regenerate parser.c from grammar.js, rebuild the parser, run its tests
grammar:
    make -C editors/tree-sitter-ouro generate
    make -C editors/tree-sitter-ouro
    make -C editors/tree-sitter-ouro test
