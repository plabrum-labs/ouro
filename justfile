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

# Everything: unit tests, fixtures, fmt, LSP, editors, examples (what CI runs)
test:
    cargo test --workspace

# One construct: its unit tests, tests/fixtures/<name>/ and tests/fmt/<name>.*
test-construct name:
    cargo test -p ouro --lib {{name}}
    OURO_FIXTURES={{name}} cargo test -p ouro --test fixtures
    OURO_FIXTURES={{name}} cargo test -p ouro --test fmt

# Unit tests only, optionally filtered
test-unit filter="":
    cargo test -p ouro --lib {{filter}}

# Runtime crate unit tests, optionally filtered
test-runtime filter="":
    cargo test -p ouro_rt --features orm {{filter}}

# Fixture tests, optionally one construct's folder
fixtures construct="":
    OURO_FIXTURES={{construct}} cargo test -p ouro --test fixtures

# Formatter fixtures
test-fmt:
    cargo test -p ouro --test fmt

# LSP tests
test-lsp:
    cargo test -p ouro --test lsp

# tree-sitter and Neovim tests
test-editors:
    cargo test -p ouro --test editors

# The guide: every code block checks, every output block matches
test-guide:
    cargo test -p ouro --test guide

# The serve end-to-end test: build a program, run it, talk HTTP, Ctrl-C it
test-serve:
    cargo test -p ouro --test serve

# Examples against their expected.stdout
test-examples:
    cargo test -p ouro --test examples

# Check formatting, then clippy with warnings as errors
lint:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy -p ouro_rt --features orm --all-targets -- -D warnings

# Format the code, then apply clippy fixes
fix:
    cargo fmt --all
    cargo clippy --fix --allow-dirty --workspace --all-targets

# Lint then test: run before calling any change done
ci: lint test

# Rewrite fixture snapshots (review the diff afterwards)
snapshots:
    UPDATE_SNAPSHOTS=1 cargo test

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
