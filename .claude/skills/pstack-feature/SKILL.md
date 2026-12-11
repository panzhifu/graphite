---
name: pstack-feature
description: "Implement a new Graphite behavior from a named data shape through commands, UI/Agent callers, docs, and verification."
---

# Feature

Use when adding or changing behavior.

1. Name the data shape and where it lives.
2. Define the command/API that changes it.
3. Migrate every caller to the new API.
4. Delete the old path in the same wave when no external compatibility is required.
5. Update docs and tests.
6. Verify with `cargo fmt --all -- --check`, targeted clippy, targeted tests, and the real feature path.

Do not add a compatibility layer unless the user explicitly asks for backward compatibility.
