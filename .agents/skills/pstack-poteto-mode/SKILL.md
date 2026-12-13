---
name: pstack-poteto-mode
description: "Graphite rigorous engineering entry point for any non-trivial task. Read project rules, choose a playbook, list todos, verify each step, and report applied principles."
---

# Poteto Mode

Use this skill at the start of any non-trivial Graphite task.

1. Read `AGENTS.md`, `AGENT.md`, `docs/02-ARCHITECTURE.md`, `docs/04-API_PRINCIPLES.md`, and the docs relevant to the task.
2. Identify the task type and choose a playbook:
   - bug: use `pstack-bug-fix`
   - new behavior: use `pstack-feature`
   - structure change: use `pstack-refactoring`
   - final check: use `pstack-verification`
   - large platform change: discuss a multi-phase plan first
3. Write a short todo list before editing.
4. Apply one skill at a time and verify after each step.
5. In the final response, name each applied principle and the decision it changed.

Never declare success because code compiles. Use `pstack-prove-it-works`.
