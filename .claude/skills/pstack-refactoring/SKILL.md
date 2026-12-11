---
name: pstack-refactoring
description: "Perform Graphite behavior-preserving refactors by recording behavior, migrating callers, deleting legacy APIs, and proving behavior stayed unchanged."
---

# Refactoring

Use when changing structure without changing behavior.

1. Record the externally observable behavior first.
2. Add or identify tests that protect that behavior.
3. Migrate all callers to the new shape.
4. Delete legacy APIs in the same wave.
5. Run targeted checks and behavior tests.
6. State explicitly what behavior was preserved.

Do not bundle behavior changes into a refactor.
