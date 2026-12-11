---
name: pstack-bug-fix
description: "Reproduce, trace to root cause, fix the pattern, and verify a Graphite defect with runtime evidence."
---

# Bug Fix

Use for bugs and incorrect behavior.

1. Reproduce the symptom first.
2. Trace it to the first place the system went wrong.
3. Ask whether the triggering state is legitimate:
   - if legitimate, handle it at the boundary that broke
   - if illegitimate, find and fix the producer
4. Fix the pattern, not only the instance.
5. Add or update a behavior test.
6. Verify the real path, not just compilation.

Avoid guards, retries, clamps, and swallowed errors that hide the true fault.
