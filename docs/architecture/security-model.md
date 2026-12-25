# Security model

This guide elaborates on `TYLLER.md`. If anything here conflicts with `TYLLER.md`, `TYLLER.md` wins.

Tyller runs shells and coding agents, reads and writes files, and serves its window to paired browsers. It has no AI assistant of its own and sends nothing to a model provider: the agents it runs are separate programs. The security model is defense-in-depth: no single guard is enough, so every boundary validates input before acting on it.

## Boundaries

The main trust boundaries are:

1. **IPC boundary** - commands registered in `src-tauri/src/lib.rs`, gated by `src-tauri/capabilities/default.json`.
2. **File-system boundary** - reads and writes go through the secret-path deny-list (`src-tauri/src/modules/fs/read_policy.rs`); PTY spawn and git go through the workspace authorization registry.
3. **Browser boundary** - `/app` and `/monitor` serve only paired devices, and only the commands and Spaces each device was granted (`src-tauri/src/modules/web_remote/`).
4. **Agent boundary** - a coordinator agent reaches Tyller only through the `tyller` MCP server and CLI with its pane's own token; starting a worker needs a person's approval unless they allowed it (see the [MCP and CLI guide](../control-api/v1/mcp.md)).
5. **Terminal escape-sequence boundary** - OSC sequences are parsed and acted on, but never blindly trusted to mutate state.

## Secret-path deny-list

`src-tauri/src/modules/fs/read_policy.rs` refuses obvious secret paths. Its patterns live in `web/src/core/pathPolicy.json`, which the page reads too (`web/src/core/pathReadPolicy.ts`); the SSH helper `tyller-agent` applies the same list (`src-tauri/crates/tyller-workspace-core/src/confined.rs`). It applies **on both read and write** and must never be bypassed.

Blocked categories include:

- Files: `.env*`, `*.pem`, `*.key`, `*.p12`, `id_rsa*`, `known_hosts`, `credentials`, `.netrc`, `.npmrc` and similar.
- Directories: `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`, `~/.config/gh`, system dirs (`/etc`, `/proc`, `/sys`), Windows credential stores, and Tyller's own cache folder.

The comparison normalizes paths: backslashes to forward slashes, NTFS alternate data streams stripped, lowercase, duplicate slashes collapsed. Protected directories are matched as exact path or descendant, not raw substring. A write checks the resolved target again after its parent is canonicalized, so a symlink at an innocent path that points into `~/.ssh` is caught.

## Workspace authorization registry

`WorkspaceRegistry` (`src-tauri/src/modules/workspace.rs`) tracks directories that PTY spawn and git commands are allowed to operate in.

- `workspace_authorize` adds a directory.
- `authorize_spawn_cwd` rejects a spawn cwd outside an authorized root.
- `authorize_user_spawn_cwd` registers the user's chosen cwd as a new root instead of rejecting it.
- The registry is bootstrapped with the launch directory and the user's home directory (`bootstrap_registry` in `workspace.rs`).
- `authorize_derived(child, parent)` grants a linked git worktree on the strength of its parent repository: it only succeeds while the parent is authorized, stops counting if the parent is revoked, and `revoke_derived` removes it when the worktree is removed or pruned. A worktree git lists is re-granted only if its `.git` file points back into the repository's `worktrees/` directory.

This is the allow side of the file-system boundary. Any new feature that spawns a shell or mutates files outside the current workspace must interact with this registry.

## OSC trust gating

The terminal parses OSC sequences from the PTY byte stream:

- **OSC 7** updates the tab cwd.
- **OSC 133 A/B/C/D** marks prompt/command boundaries.
- **OSC 777** is used by the agent detector to signal coding-agent state transitions.

The agent detector (`src-tauri/src/modules/pty/agent_detect.rs`) is armed by `OSC 133;C;<cmd>` or by a self-armed marker and emits `tyller:agent-signal` events. It is driven **only by OSC sequences**, never by raw output, so a repainting TUI never flaps.

## Invariants

- The deny-list in `pathPolicy.json` applies on both read and write. Never bypass it.
- New file-system-touching commands must respect the workspace authorization registry.
- New plugin APIs must be added to `src-tauri/capabilities/default.json`.

## See also

- [`TYLLER.md`](../../TYLLER.md) - the architecture source of truth
- [`docs/README.md`](../README.md) - index of contributor guides
- [Two-process model](two-process-model.md) - IPC boundary and command catalog
