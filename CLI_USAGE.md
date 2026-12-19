# Check a request path before changing the code

Install the first release from its Git tag.

```sh
cargo install --locked --git https://github.com/nwiizo/instrument-rs --tag v0.2.0 instrument-rs
```

The following walkthrough uses the [Axum example](examples/route-demo).
Copy the example to a scratch directory before applying edits. Its manifest
includes `tracing` with the attribute macros enabled.

## Review the call path and find the gap

From the directory containing the example's Cargo.toml, run these commands.

```sh
instrument-rs src --trace-from-endpoints --format mermaid
instrument-rs src --filter-path 'lib[.]rs$' --format json
instrument-rs check src --threshold 100 --format json
```

The route `GET /ready` enters `ready` and calls `status`. Only `status`
already has a span. The first coverage check fails because the entry point
is missing one. Coverage measures the selected instrumentation points.
It does not measure lines executed by tests.

## Preview and apply

```sh
instrument-rs src --filter-path 'lib[.]rs$' --dry-run
instrument-rs src --filter-path 'lib[.]rs$' --fix --backup --max-fixes 1
cargo test
instrument-rs check src --threshold 100 --format json
instrument-rs src --dry-run
```

The preview makes no changes. The edit adds one fully qualified
`#[tracing::instrument(..., skip_all)]` attribute, preserving the existing
span and avoiding automatic capture of arguments. The backup is
`src/lib.rs.bak`. A second preview should find no remaining gap.

Review the diff and compile your own crate after edits. Syntax checks cannot
prove that a macro expands successfully in every project. In particular, the
crate needs a direct dependency on `tracing` with the attributes feature.
A saved backup is never overwritten.

## Scope and exit status

- `--filter-path` matches the discovered Rust file path. Reuse the same
  expression for analysis, preview, editing and CI.
- `--threshold` on analysis accepts 0 through 1. On `check` it accepts a
  minimum percentage from 0 through 100. Both reject non-finite numbers.
- `--trace-from-endpoints` follows resolved direct calls up to `--max-depth`.
  Unresolved method calls, generated code and dynamic dispatch can be missing.
  Start with all source files if a handler is defined in another module.
- Exit 0 means the command succeeded. A failed coverage check or unreadable
  selection returns 1. Invalid arguments return 2.
