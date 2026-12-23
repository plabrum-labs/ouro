# Shared recipes for an example: its own justfile imports this.

set shell := ["bash", "-euo", "pipefail", "-c"]

ouro := "cargo run -q --manifest-path " + justfile_directory() + "/../../Cargo.toml -p ouro --"

# Check, compile and run the example
run:
    {{ouro}} run main.ouro

# Run the example and compare its output with expected.stdout
test:
    {{ouro}} run main.ouro | diff expected.stdout -

# Rewrite expected.stdout from a run (check the diff by hand)
update:
    {{ouro}} run main.ouro > expected.stdout
