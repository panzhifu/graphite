---
name: pstack-boundary-discipline
description: "Apply Boundary Discipline to Graphite APIs: validate at boundaries and trust internal invariants."
---

# Boundary Discipline

Use when adding public APIs, plugin APIs, Agent tools, or data loading code.

1. Validate user input, files, plugin manifests, Agent arguments, and config at the boundary.
2. Convert boundary data into internal types immediately.
3. Trust internal types after validation.
4. Do not scatter defensive checks through pure logic.
5. Return `AppResult<T>` or an explicit `Option<T>`.

Bad internal state should be fixed at its producer, not hidden with downstream guards.
