---
name: dropterm-plugin-authoring
description: >-
  Write a DropTerm plugin (a new one, or a new surface for an existing one) or
  fix one that misses the bar (`dropterm plugin validate` exits 0 with 0
  warnings) or misbehaves once installed. Also whenever a DropTerm plugin dir
  is in play: a `plugin.lua`, or a `plugin.json` carrying commands, activation,
  menu, panels, bands, or styles.
---

# DropTerm plugin authoring

The kit owns the knowledge; this skill routes to it and names the finish line.
Each path is repo-relative in a checkout; the URL beside it is the same file on
`main`, for everywhere else.

## The kit

- `plugin-kit/README.md`: the loop, the bar, and what green does not cover.
  https://raw.githubusercontent.com/l1br3-io/dropterm/main/plugin-kit/README.md
- `plugin-kit/examples/README.md`: the index, "I want a chip" to the example.
  https://raw.githubusercontent.com/l1br3-io/dropterm/main/plugin-kit/examples/README.md
- `plugin-kit/examples/corpus.md`: every example in one file.
  https://raw.githubusercontent.com/l1br3-io/dropterm/main/plugin-kit/examples/corpus.md
- `plugin-kit/coverage.md`: every name mapped to its example or its waiver.
  https://raw.githubusercontent.com/l1br3-io/dropterm/main/plugin-kit/coverage.md
- `plugin-kit/dropterm.lua` and `plugin-kit/plugin.schema.json`: the runtime's
  names and the manifest's shape.
  https://raw.githubusercontent.com/l1br3-io/dropterm/main/plugin-kit/dropterm.lua
  https://raw.githubusercontent.com/l1br3-io/dropterm/main/plugin-kit/plugin.schema.json

## The route

1. **Read the kit's README.** Done when you can state the bar and the hand-off.
2. **Run its loop** on the plugin dir. Done at the bar: `dropterm plugin
   validate <dir>` exits 0 with `0 warning(s)`, each warning fixed at its
   cause. Advisory notes are information. An existing plugin enters here:
   start from the referee's output, where each warning names what was dropped
   and each fault names the line.
3. **Hand off.** Give the user one install command and what they will see:
   `dropterm plugin install <abs path>` — the plugin dir's absolute path
   on disk, since install resolves SOURCE against the user's shell CWD,
   and a checkout-relative path resolves only if they happen to run
   from that checkout's root. The install runs the checks you just
   ran, states what it is about to run, and asks once. The install's
   copy is the plugin's first execution, as the user, unsandboxed; it
   is the user's to run.

A plugin at the bar that still misbehaves is in the README's "what green does
not cover"; the `dropterm: plugins:` log lines say what the host did.
