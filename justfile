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

# Run unit tests and every fixture
test:
    cargo test

# Rewrite fixture snapshots (review the diff afterwards)
snapshots:
    UPDATE_SNAPSHOTS=1 cargo test

# Build the Neovim parser (editors/tree-sitter-ouro/build/ouro.so)
parser:
    make -C editors/tree-sitter-ouro

# Regenerate parser.c from grammar.js, rebuild the parser, run its tests
grammar:
    make -C editors/tree-sitter-ouro generate
    make -C editors/tree-sitter-ouro
    make -C editors/tree-sitter-ouro test
