---
name: pstack-migrate-callers
description: "Apply Migrate Callers Then Delete Legacy APIs to Graphite refactors: move all callers and remove compatibility in the same wave."
---

# Migrate Callers Then Delete Legacy APIs

Use when replacing an internal API.

1. List every caller with grep.
2. Migrate tests first to assert the new contract.
3. Migrate production callers.
4. Delete the old API and compatibility helpers in the same change.
5. Verify no stale symbols remain.
6. Run clippy and targeted tests.

Do not keep compatibility methods unless the user explicitly requires external backward compatibility.
