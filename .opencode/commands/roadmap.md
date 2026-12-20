---
description: Rebuild the module status board fresh from the repo's own task state
---

Read `tasks/todo.md` and `SPEC.md` in full, and `tasks/plan.md`'s "Open questions" for outstanding rulings. These are the only sources — classify fresh every run and never serve a cached or session-stale board.

Classify each task into exactly one status:

- **done** — its box is checked in `tasks/todo.md`; carry the commit sha from its note
- **ready now** — unchecked, and nothing gates starting it (no walk, no owner ruling, no external prerequisite)
- **owner** — waiting on an owner walk (real phone, live Meta lead, deploy/restore drill) or an owner ruling or decision (review checkpoint, hosting, domain, release cut, …)
- **gated** — waiting on another task or module finishing first
- **parked** — unchecked but carrying a dated owner parking note in its todo row; render dimmed and last in its module, and exclude it from the open counts and the closing actionable line

Render one board in build order (`SPEC.md` capability map: MVP modules, then post-MVP roadmap waves when present), checkpoints styled as milestone rows:

- In ZCode Desktop (visualize skill and a session visualization directory available): load the visualize skill, build the interactive fragment — four stat cards (modules built, tasks ready now, owner walks/rulings open, gated tasks), filter pills per status with live counts, one section per module — and emit its content reference.
- In any other host: the same content as one markdown table per module, with a Status column.

Close with one line: what is actionable now, and what the rest wait on.
