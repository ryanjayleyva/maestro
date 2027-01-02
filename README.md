# maestro

My personal CLI for setting up Claude Code agent teams with tmux in a project.

## How it works

`maestro add claude-tmux` copies these files into your project root:

```
your-project/
├── CLAUDE.md                      when and how to use an agent team
├── .claude/settings.local.json    enables agent teams, tmux display mode
└── docs/agent-teams/README.md     agent teams reference
```

- No `claude-tmux/` folder is created.
- Existing files are never overwritten. By default they are skipped and maestro
  tells you what to add by hand. `maestro print` outputs that text for you.
  Pass `--merge` to let maestro add the missing pieces for you (see
  [Merge into existing files](#merge-into-existing-files)).
- maestro reads an existing `CLAUDE.md` and `.claude/settings.local.json` (read
  only) to tell you whether they look already configured. It never prints their
  contents.
- `settings.local.json` is per developer and usually gitignored. Agent teams are
  on only where you ran maestro.
- `maestro doctor` checks that `tmux` is installed and whether you are inside a
  tmux session.

### Install

Requires `cargo` and `tmux`.

```
cargo install --git https://github.com/ryanjayleyva/maestro
```

Builds from source and puts `maestro` in `~/.cargo/bin`. Add `--force` to
update.

## How to use

### 1. Check your setup

```
maestro doctor
```

```
tmux: found (tmux 3.4)
session: not inside tmux
```

`doctor` exits 0 when `tmux` works, even outside a tmux session, and 1 when
`tmux` is missing or broken. It only reads your environment and changes nothing.

### 2. Add the template

```
cd your-project
maestro add claude-tmux
```

```
added: CLAUDE.md
added: .claude/settings.local.json
added: docs/agent-teams/README.md
```

- Running it again is safe. Files that already exist print
  `skipped (exists): <path>` and are left unchanged. For `CLAUDE.md` and
  `settings.local.json`, maestro also says whether they look already configured
  (see [Detection](#detection)) or tells you what to add by hand (see
  [Print the manual steps](#print-the-manual-steps)).
- To install somewhere else, pass `--dir`. The directory must already exist.

  ```
  maestro add claude-tmux --dir path/to/project
  ```

- maestro exits non-zero if any file fails to write. Manual steps remaining, a
  conflict, or a file maestro declines to merge is still exit 0.

#### Detection

Without `--merge`, maestro only reads. For an existing file it reports one of
three results:

| File | Looks configured when |
|---|---|
| `CLAUDE.md` | a line equals the template section heading (`## Multi-agent orchestration ...`), outside code fences and HTML comments |
| `.claude/settings.local.json` | `teammateMode` is the string `"tmux"` and `env.CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS` is the string `"1"` |

- The wording is hedged on purpose: "looks already configured" is a text match,
  not proof that agent teams work. A wrong "configured" would hide a step you
  need, so anything short of an exact match counts as not configured.
- A file maestro cannot judge (unreadable, not UTF-8, larger than 1 MiB, invalid
  JSON, JSON that is not an object, a symlink, or not a regular file) is treated
  as not configured for the output. It is never modified, with or without
  `--merge`.
- maestro reads at most 1 MiB, refuses symlinks, and never prints, logs, or
  stores file contents.
- A file that looks configured prints `<path> exists and looks already
  configured; left unchanged.` and is dropped from Next steps. Other files keep
  the manual steps; rich output adds a one-line tip about `--merge`.

#### Merge into existing files

`--merge` is opt-in and only valid with `add`. It works on `CLAUDE.md` and
`.claude/settings.local.json`; `docs/agent-teams/README.md` is never merged.

```
maestro add claude-tmux --merge
```

| File | What `--merge` does |
|---|---|
| `CLAUDE.md` | Appends the section if it is not there. Append-only: existing bytes are never rewritten. A missing trailing newline is added first, then a blank line. CRLF is matched only if the whole file is CRLF. |
| `.claude/settings.local.json` | Inserts only the missing keys (`teammateMode`, `env.CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS`). Never overwrites a different value. Key order is kept and new keys go last in their object. |

Output lines (stable, see [Scripting](#scripting)): `appended: <path>`,
`merged: <path>`, `unchanged: <path>` (already configured, nothing written),
`conflict: <path>: ...`, `manual: <path>: <reason>; left unchanged`.

- Running `--merge` twice is safe. The second run prints `unchanged:` and writes
  nothing.
- **Conflict.** If `teammateMode` or the agent-teams flag already has a
  different value (or `env` is not an object), the file is left unchanged and
  maestro shows the manual steps. Decide by hand, and do not blindly re-run
  `--merge`.
- **Settings are rewritten, so formatting is normalized.** The merged file has
  2-space indentation, LF line endings, and a trailing newline; `\/` and
  `\uXXXX` escapes become the literal characters (same string values). Key order
  and values are kept. Commit or back up first if you care about formatting.
- **Declined, with manual steps and exit 0**, file untouched: invalid JSON,
  comments, trailing commas, a byte-order mark, a non-object root, duplicate
  keys, numbers a rewrite would reformat (`1E2`, `0.10`, very large integers),
  larger than 1 MiB, not UTF-8, symlinks, non-regular files, hard-linked files,
  read-only files, and files that changed while maestro ran.
- The settings file is written to a temp file in the same directory, then
  renamed over the original. Permission bits are kept; ownership, extended
  attributes, and ACLs are not. The window for a concurrent edit is narrow but
  not zero.
- A write failure (for example a read-only directory) is exit 1 and leaves the
  original file and no temp file behind.

#### Print the manual steps

When `CLAUDE.md` or `settings.local.json` already exists, maestro leaves it
alone. `maestro print` writes the text you need to stdout, with no banner,
glyphs, or color, so it is safe to redirect:

```
maestro print claude-md >> CLAUDE.md
maestro print settings
```

- `print claude-md` starts with a blank line, then the `## Multi-agent ...`
  section, so appending with `>>` keeps your existing last line intact.
- `print settings` prints the template JSON. Merge its keys into your existing
  `.claude/settings.local.json` by hand (don't append it with `>>`; that would
  make invalid JSON).
- `print` takes no `--dir`. An unknown or missing target is a usage error
  (exit 1).

> [!TIP]
> **For AI agents.** When maestro reports manual steps (`skipped (exists)` with
> a snippet, `conflict:`, or `manual:`), do not guess and do not re-run with
> `--merge` after a conflict. Run `maestro print claude-md` and
> `maestro print settings`, then merge by hand: append the section to
> `CLAUDE.md` (keep existing text), and insert only the missing keys into
> `.claude/settings.local.json` (never overwrite existing values). Exit code 0
> does not mean fully configured; read the output.

### 3. Start Claude Code

```
tmux
claude
```

Ask for "an agent team" explicitly. Otherwise Claude may use plain subagents.

> [!NOTE]
> Agent teams are experimental and use more tokens than one session.
> docs: https://code.claude.com/docs/en/agent-teams

## Output and colors

On a terminal, `add` and `doctor` print a richer layout: an ASCII `maestro`
banner, a glyph on each line (`+` done, `-` skipped, `x` failed, `!` warning,
`>` next), a summary, and a "Next steps" list. Only the banner is colored.
Piped or redirected output is plain and has no color. The summary says
`Nothing was overwritten.` unless `--merge` rewrote a settings file; then it says
your existing values were kept and the file was reformatted.

| Flag / variable | Effect |
|---|---|
| `--color auto` | Default. Rich layout only when stdout is a terminal. |
| `--color always` | Rich layout and a colored banner, even when piped. Overrides `NO_COLOR` and `TERM=dumb`. |
| `--color never` | Plain output, always. |
| `NO_COLOR` (non-empty) | With `auto`, no ANSI color. The rich layout stays on a terminal. |
| `TERM=dumb` | With `auto`, no ANSI color, same as `NO_COLOR`. |

`--color` works on `add` and `doctor`, in any position, once. `print` accepts it
and ignores it.

### Scripting

These lines are stable and safe to match on:

- stdout: `added: <path>`, `skipped (exists): <path>`, `appended: <path>`,
  `merged: <path>`, `unchanged: <path>`, `conflict: <path>: ...`,
  `manual: <path>: ...`
- stderr: `failed: <path>: <error>`, `maestro: <message>`
- `doctor`: the `tmux:`, `session:`, and `hint:` prefixes
- exit code: 0 when nothing failed (even if manual steps remain), 1 on any
  failure or usage error

A run that used `--merge` and left files needing a human ends with
`manual steps remain: N file(s) (see above)` in plain output.

Rich output adds lines around these (banner, glyphs, summary, Next steps). Never
parse it: use piped output or `--color never`.

## Status

The templates and the `add` (with detection and `--merge`), `doctor`, and
`print` commands are built.

## Dependencies

maestro has one direct dependency, `serde_json` (with `preserve_order`), used
only to merge `settings.local.json` without reordering your keys. Everything
else is the standard library. Requires Rust 1.88 or newer.

## License

See `LICENSE`.
