---
layout: layouts/doc.njk
title: Vaults
eyebrow: Concepts · §02
---

A **vault** is a `.parc/` directory that holds everything: fragments, schemas, templates, attachments, history snapshots, and the SQLite index. parc supports two flavours.

## Global vs local

| | Global | Local |
|---|--------|-------|
| Location | `~/.parc/` | `.parc/` in any directory |
| Use for | Personal notes that travel with you | Project-scoped fragments that travel with the repo |
| Shared with collaborators | No | Yes (via git) |
| Init | `parc init --global` | `parc init` |

A local vault always shadows the global one when you're inside it. Step outside and parc falls back to `~/.parc/` (or whatever the closest ancestor vault is).
Use `parc -g` or `parc --global` to target the global vault from inside a local vault.

## Discovery order

When you run `parc` without a vault-selection flag, it finds your vault by checking, in order:

1. The `--vault <path>` flag, or `-g` / `--global` for `~/.parc/`
2. The `PARC_VAULT` environment variable
3. `.parc/` in the current directory, then each parent up to `/`
4. `~/.parc/` (the global vault)

This means a project-local vault automatically shadows your global one whenever you're inside the project — no configuration required.

## Layout

```
.parc/
├── config.yml          # vault settings
├── schemas/            # YAML type definitions
├── templates/          # body templates per type
├── fragments/          # one .md file per fragment (ULID filename)
├── attachments/        # binary files organized by fragment ID
├── history/            # version snapshots
├── trash/              # soft-deleted fragments
├── plugins/            # plugin scripts/binaries
├── hooks/              # lifecycle hook scripts
└── index.db            # SQLite index (auto-generated)
```

## What's tracked in git

Local vaults can live alongside source code in a Git repository. Keep machine-local state out of commits:

- `index.db`, `index.db-wal`, `index.db-shm` — the derived SQLite index and its runtime files
- `trash/` — local soft-delete state
- `server.sock` and `server.sock.lock` — the Unix socket and its ownership lock

`parc init` writes vault-local ignore rules for the index files and default socket lock. Older vaults gain them on their first writable index open. If you want the trash to stay local too, add `/trash/` to the vault’s `.gitignore`.

## Switching vaults

```bash
parc vault           # show the active vault
parc vault list      # list known vaults

# Use a specific vault for one command
parc --vault ~/work/.parc list todo

# Use the global vault for one command, even inside a local vault
parc --global n "Personal note"

# Or set an env var for the session
export PARC_VAULT=~/work/.parc
```

See [Vault management]({{ '/cli/vault/' | url }}) for the full command list.
