---
description: Cut a release end to end using release-orchestration (every outward push and tag stays yours)
---

Load the `release-orchestration` skill with the `skill` tool (until a
leadbuzz release ritual exists).

`/release [x.y.z]` walks a leadbuzz release end to end: version proposal,
changelog and release notes curation, gate verification (`just check`,
`just build`, `just e2e`), local tag creation, and gated pushes. The
argument, if given, is the version (`v` prefix optional); without one,
derive the proposed version from `git log <last-tag>..HEAD` using
Conventional Commits (`feat:` → minor, `fix:` → patch, `!`/`BREAKING CHANGE`
→ major) and present the release plan before changing files.

Gate discipline:

1. **Version** — confirm or override the proposed version before any work.
2. **Notes** — show the drafted changelog and release notes in full for
   approval before writing or committing them.
3. **Verification** — run `just check`, `just build`, and `just e2e` (when
   present) before tagging.
4. **The outward acts are yours, every time**: pushing `main` and pushing
   the release tag require explicit confirmation. On any gate failure, stop
   and surface the failure verbatim; the agent never deletes or moves a
   published tag.

If a release is partially done (tag already local, or already pushed),
detect it, state which gates already passed, and resume at the right step.
