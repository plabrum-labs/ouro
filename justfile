# List the recipes
default:
    @just --list

# Check, compile and run a program: just run main.ouro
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
    cargo test --workspace --all-features --lib {{filter}}

# Check formatting of uncommitted Rust changes, then clippy with warnings as errors
lint:
    #!/usr/bin/env bash
    set -euo pipefail
    files=$( (git diff --name-only --diff-filter=d HEAD -- '*.rs'; git ls-files --others --exclude-standard -- '*.rs') | grep -v '^crates/builtins/src/generated.rs$' | sort -u || true)
    if [ -n "$files" ]; then rustfmt --check --edition 2021 $files; fi
    cargo clippy --workspace --all-targets --all-features -- -D warnings
    # Without the dev features: the compiler itself must build as `cargo run` builds it
    cargo check -q -p ouro

# Format the code, then apply clippy fixes
fix:
    cargo fmt --all
    cargo clippy --fix --allow-dirty --workspace --all-targets

# Lint and unit tests: run before calling any change done
ci: lint
    cargo test --workspace --all-features --lib

# Rewrite the formatter cases' .out.ouro files (review the diff afterwards)
snapshots:
    UPDATE_SNAPSHOTS=1 cargo test -p ouro --lib fmt::tests::cases

# Rewrite the section of macros.ouro made from the syntax schema (then run
# `just builtins`)
syntax:
    cargo run -q -p ouro -- write-syntax library/macros.ouro

# Build the Neovim parser (editors/tree-sitter-ouro/build/ouro.so)
parser:
    make -C editors/tree-sitter-ouro

# Regenerate the Rust for the built-in macros after editing them. The
# compiler expands the shipped modules with the macros it was built with, so
# this rebuilds and reruns until the file stops changing.
builtins:
    #!/usr/bin/env bash
    set -euo pipefail
    for _ in 1 2 3 4 5; do
        before=$(cksum < crates/builtins/src/generated.rs)
        cargo run -q -p ouro -- write-builtins crates/builtins/src/generated.rs
        [ "$before" = "$(cksum < crates/builtins/src/generated.rs)" ] && exit 0
    done
    echo "crates/builtins/src/generated.rs did not settle after 5 runs" >&2
    exit 1

# Rewrite the TextMate grammar from the tree-sitter highlights
textmate:
    node editors/textmate/generate.mjs

# Regenerate parser.c from grammar.js, rebuild the parser, run its tests
grammar:
    make -C editors/tree-sitter-ouro generate
    make -C editors/tree-sitter-ouro
    make -C editors/tree-sitter-ouro test
    just textmate
