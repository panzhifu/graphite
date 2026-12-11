---
name: pstack-verification
description: "Run Graphite validation in the correct order: formatting, clippy, targeted tests, direct dependents, and a real feature check."
---

# Verification

Use after every implementation step and before declaring done.

1. `cargo fmt --all` while editing.
2. `cargo fmt --all -- --check` before finishing.
3. `cargo clippy -p <crate> --all-targets -- -D warnings` for the changed crate.
4. `cargo clippy --workspace --all-targets -- -D warnings` before final handoff.
5. `cargo test -p <changed-crate>` and direct dependents when public APIs change.
6. Run the real feature path and read the actual output.

Do not default to `cargo test --workspace` unless the user asks or this is a release/cross-crate refactor.
