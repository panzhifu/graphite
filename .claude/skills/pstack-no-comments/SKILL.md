---
name: pstack-no-comments
description: "Remove redundant Graphite comments and encode constraints into types, lints, tests, or docs instead."
---

# No Comments

Use before final review or when comments merely restate code.

1. Find comments that restate the code.
2. Delete them.
3. If a comment describes a real constraint, encode it as a type, lint, test, or doc entry.
4. Keep only comments explaining non-obvious intent, tradeoffs, or constraints.

Prefer structure over prose.
