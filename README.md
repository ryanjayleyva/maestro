# maestro

My personal CLI for setting up Claude Code agent teams with tmux in a project.

## How it works

`maestro add claude-tmux` copies these files into your project root:

```
your-project/
├── CLAUDE.md                      when and how Claude should use an agent team
├── .claude/settings.local.json    enables agent teams, tmux display mode
└── docs/agent-teams/README.md     agent teams reference
```

- No `claude-tmux/` folder is created.
- Existing files are never overwritten. They are skipped and maestro prints what to add by hand.
- `settings.local.json` is per developer and usually gitignored. Agent teams are on only where you ran maestro.
- `maestro doctor` checks that `tmux` is installed and whether you are inside a tmux session.

### Install

Requires `cargo` and `tmux`.

```
cargo install --git https://github.com/ryanjayleyva/maestro
```

Builds from source and puts `maestro` in `~/.cargo/bin`. Add `--force` to update.

## How to use

### 1. Check your setup

```
maestro doctor
```

```
tmux: found (tmux 3.4)
session: not inside tmux
```

`doctor` exits 0 when `tmux` works, even outside a tmux session, and 1 when `tmux` is missing or broken. It only reads your environment and changes nothing.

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

- Running it again is safe. Files that already exist print `skipped (exists): <path>` and are left unchanged. For `CLAUDE.md` and `settings.local.json`, maestro also prints what to add by hand.
- To install somewhere else, pass `--dir`. The directory must already exist.

  ```
  maestro add claude-tmux --dir path/to/project
  ```

- maestro exits non-zero if any file fails to write.

### 3. Start Claude Code

```
tmux
claude
```

Ask for "an agent team" explicitly. Otherwise Claude may use plain subagents.

> [!NOTE]
> Agent teams are experimental and use more tokens than one session.
> docs: https://code.claude.com/docs/en/agent-teams

## Status

The templates and the `add` and `doctor` commands are built.

## License

See `LICENSE`.
