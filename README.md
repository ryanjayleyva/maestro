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
- `maestro doctor` checks that `tmux` is installed and that you are inside a tmux session.

### Install

Requires `cargo` and `tmux`.

```
cargo install --git <repo url>
```

Builds from source and puts `maestro` in `~/.cargo/bin`. Add `--force` to update.

### Use

```
cd your-project
maestro add claude-tmux
tmux
claude
```

Ask for "an agent team" explicitly. Otherwise Claude may use plain subagents.

> [!NOTE]
> Agent teams are experimental and use more tokens than one session.
> docs: https://code.claude.com/docs/en/agent-teams

## Status

The templates exist and the `add` command is built. `doctor` is not built yet.

## License

See `LICENSE`.
