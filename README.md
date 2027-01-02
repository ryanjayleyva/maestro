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
- Existing files are never overwritten. They are skipped and maestro tells you
  what to add by hand. `maestro print` outputs that text for you.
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
  `settings.local.json`, maestro also tells you what to add by hand (see
  [Print the manual steps](#print-the-manual-steps)).
- To install somewhere else, pass `--dir`. The directory must already exist.

  ```
  maestro add claude-tmux --dir path/to/project
  ```

- maestro exits non-zero if any file fails to write.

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
Piped or redirected output is plain and has no color, exactly as before.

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

- stdout: `added: <path>`, `skipped (exists): <path>`
- stderr: `failed: <path>: <error>`, `maestro: <message>`
- `doctor`: the `tmux:`, `session:`, and `hint:` prefixes
- exit code: 0 when nothing failed (even if manual steps remain), 1 on any
  failure or usage error

Rich output adds lines around these (banner, glyphs, summary, Next steps). Never
parse it: use piped output or `--color never`.

## Status

The templates and the `add`, `doctor`, and `print` commands are built.

## License

See `LICENSE`.
