---
name: pstack-fix-root-causes
description: "Apply the Fix Root Causes principle to Graphite debugging: reproduce, trace, and repair the first wrong decision."
---

# Fix Root Causes

Use when a bug keeps returning or a fix would add a guard.

1. Reproduce first.
2. Ask “why” until the answer is a concrete wrong decision in code.
3. Instrument and read real state if needed.
4. Fix the producer of invalid state, not only the place where it surfaced.
5. Check the whole pattern for the same fault.

A guard is valid only when the triggering state is legitimate.
