---
name: pstack-architect
description: "Design APIs, module boundaries, and data shapes before writing code that crosses a function or crate boundary in Graphite."
---

# Architect

Use before implementing changes that cross module or crate boundaries.

1. Find every current caller and data producer.
2. Write the proposed data shape first.
3. Sketch two possible module/API shapes.
4. Choose the shape where:
   - each state has one owner
   - each operation has one path
   - callers know the least
   - GPUI types do not leak to plugins or Agent
5. Update the relevant docs before writing code if the public API changes.

If the design remains contested, present the alternatives to the user before implementation.
