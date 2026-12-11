---
name: pstack-type-system-discipline
description: "Apply Type System Discipline to Graphite: make illegal states unrepresentable and keep GPUI internals out of plugin/Agent APIs."
---

# Type System Discipline

Use when designing data structures or public APIs.

1. Use newtypes for stable IDs and domain values.
2. Use enums for closed sets.
3. Use traits/registries only for real extension points.
4. Do not expose mutable internal references.
5. Do not expose `Entity<T>`, `Context<T>`, `Window`, `Stateful<Div>`, or `AnyElement` to plugins or Agent tools.
6. Add `serde(default)` for new persisted fields.

If invalid state remains representable, redesign the type before adding runtime checks.
