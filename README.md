# maestro

My personal CLI for setting up Claude Code agent teams with tmux in a project.

## How it works

`maestro add claude-tmux` copies these files into your project root:

```
your-project/
├── CLAUDE.md                      short pointer to the agent teams reference
├── .claude/settings.local.json    enables agent teams, tmux display mode
└── docs/agent-teams/README.md     agent teams reference (rules, setup, prompts)
```

- No `claude-tmux/` folder is created.
- Existing files are never overwritten. By default they are skipped and maestro
  tells you what to add by hand. `maestro print` outputs that text for you.
  Pass `--merge` to let maestro append the `CLAUDE.md` section for you (see
  [Merge into CLAUDE.md](#merge-into-claudemd)).
- maestro reads an existing `CLAUDE.md` (read only) to tell you whether it
  already has the section. It never prints its contents. It never reads or
  modifies an existing `.claude/settings.local.json`, with or without `--merge`.
- `settings.local.json` is per developer and usually gitignored. Agent teams are
  on only where you ran maestro; a teammate's clone may lack the file.
- `CLAUDE.md` holds only a short pointer (about 70 tokens). The full reference
  is read on demand, when you ask Claude for an agent team or teammates: the
  pointer is a plain path in backticks, not an `@` import, so the reference does
  not cost tokens in sessions that never start a team.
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
  `skipped (exists): <path>` and are left unchanged.
  - `CLAUDE.md`: maestro also says whether it already has the section (see
    [Detection](#detection)) or tells you what to append (see
    [Print the manual steps](#print-the-manual-steps)).
  - `.claude/settings.local.json`: never touched. Every run shows the manual step
    (merge the two keys by hand; `maestro print claude-tmux .claude/settings.local.json`), because maestro does
    not parse it and will not guess that it is configured.
  - `docs/agent-teams/README.md`: left alone. If it is someone else's document,
    the `CLAUDE.md` pointer leads to it.
- To install somewhere else, pass `--dir`. The directory must already exist.

  ```
  maestro add claude-tmux --dir path/to/project
  ```

- maestro exits non-zero if any file fails to write. Manual steps remaining, or a
  `CLAUDE.md` maestro declines to change, is still exit 0.

#### Detection

maestro only reads `CLAUDE.md`. It looks configured when a line equals the
template section heading (`## Multi-agent orchestration ...`), outside code
fences and HTML comments.

- The wording is hedged on purpose: "looks already configured" is a text match,
  not proof that agent teams work. Anything short of an exact match counts as
  not configured.
- A file maestro cannot judge (unreadable, not UTF-8, larger than 1 MiB, a
  symlink, not a regular file, or with an unclosed code fence) is treated as not
  configured and is never modified, with or without `--merge`.
- maestro reads at most 1 MiB, refuses symlinks, and never prints, logs, or
  stores file contents.
- Detection does not look at the section body, so the short pointer and the older
  long section both count as configured.

#### Merge into CLAUDE.md

`--merge` is opt-in and only valid with `add`. It only ever appends to
`CLAUDE.md`. It never touches `.claude/settings.local.json` or
`docs/agent-teams/README.md`.

```
maestro add claude-tmux --merge
```

- Append-only: the section is added at the end and existing bytes are never
  rewritten. A missing trailing newline is added first, then a blank line. The
  appended text uses LF, so a CRLF file ends up with mixed line endings.
- If the section heading is already there, nothing is written and maestro prints
  `unchanged: <path>`. Running `--merge` twice is safe.
- Declined, with `manual:` and exit 0, file untouched: symlink, non-regular file,
  larger than 1 MiB, not UTF-8, unreadable, read-only, an unclosed code fence,
  and a file that would be larger than 1 MiB after appending.
- A write failure is exit 1 (`failed:` on stderr).

Output lines (stable, see [Scripting](#scripting)): `appended: <path>`,
`unchanged: <path>`, `manual: <path>: <reason>`.

#### Migrating from earlier versions

- Earlier versions could merge `settings.local.json` (`--merge`, JSON rewrite).
  That is gone, along with the `merged:` and `conflict:` lines and the
  `serde_json` dependency. maestro never writes an existing settings file.
- The template section is now a short pointer. Projects that already ran
  `--merge` keep the old long section and the old docs README. They stay valid
  and are still detected as configured, because the heading is unchanged. maestro
  never rewrites them. To slim an old section, replace the body under the heading
  with the pointer text (`maestro print claude-tmux CLAUDE.md` shows it). It is optional.
- If you want the reference always loaded, add `@docs/agent-teams/README.md` to
  `CLAUDE.md` yourself; it then costs about 1,200 tokens every session.

#### Print the manual steps

When `CLAUDE.md` or `settings.local.json` already exists, maestro leaves it
alone. `maestro print` writes the text you need to stdout, with no banner,
glyphs, or color, so it is safe to redirect:

```
maestro print claude-tmux CLAUDE.md >> CLAUDE.md
maestro print claude-tmux .claude/settings.local.json
```

- `maestro print <template> <file>` prints one file of a template. An unknown
  template or file is a usage error (exit 1), and the error lists the files.
- For the template's `CLAUDE.md` it prints the section, not the whole file: a
  blank line, then the `## Multi-agent ...` section, so appending with `>>`
  keeps your existing last line intact.
- Every other file prints verbatim. For `.claude/settings.local.json` that is
  the template JSON: merge its keys into your existing file by hand (don't
  append it with `>>`; that would make invalid JSON).
- `print` takes no `--dir`.

> [!TIP]
> **For AI agents.** When maestro reports manual steps (`skipped (exists)` with
> a snippet or `manual:`), do not guess. Run
> `maestro print claude-tmux CLAUDE.md` and
> `maestro print claude-tmux .claude/settings.local.json`, then merge by hand: append the section to
> `CLAUDE.md` (keep existing text), and insert only the missing keys into
> `.claude/settings.local.json` (never overwrite existing values; `env` is an
> object). Exit code 0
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
`>` next), a summary, and a "Next steps" list. Color is subtle and semantic:
the banner is bold yellow, failures are red, hints are dimmed and indented
details are dark gray, and the summary and "Next steps" heading are bold.
Everything else, including added/skipped lines and commands, stays default. With
the default `--color auto`, output is plain and has no color when stdout is not
a terminal. The summary says
`Nothing was overwritten.` Rich output also adds a next step to add
`.claude/settings.local.json` to `.gitignore` (if it is not already ignored) when
maestro just created that file.

| Flag / variable | Effect |
|---|---|
| `--color auto` | Default. Rich layout only when stdout is a terminal. |
| `--color always` | Rich layout and the subtle color palette, even when piped. Overrides `NO_COLOR` and `TERM=dumb`. |
| `--color never` | Plain output, always. |
| `NO_COLOR` (non-empty) | With `auto`, no ANSI color. The rich layout stays on a terminal. |
| `TERM=dumb` | With `auto`, no ANSI color, same as `NO_COLOR`. |

`--color` works on `add` and `doctor`, in any position, once. `print` accepts it
and ignores it.

### Scripting

These lines are stable and safe to match on:

- stdout: `added: <path>`, `skipped (exists): <path>`, `appended: <path>`,
  `unchanged: <path>`, `manual: <path>: ...`
- stderr: `failed: <path>: <error>`, `maestro: <message>`
- `doctor`: the `tmux:`, `session:`, and `hint:` prefixes
- exit code: 0 when nothing failed (even if manual steps remain), 1 on any
  failure or usage error

A run that used `--merge` and left files needing a human ends with
`manual steps remain: N file(s) (see above)` in plain output.

Rich output adds lines around these (banner, glyphs, summary, Next steps). Never
parse it: use piped output or `--color never`.

## Status

The templates and the `add` (with detection and append-only `--merge`), `doctor`, and
`print` commands are built.

## Dependencies

maestro has no dependencies beyond the Rust standard library. Requires Rust 1.88 or newer.

## License

See `LICENSE`.
