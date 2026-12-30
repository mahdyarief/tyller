<div align="center">
  <img src="public/logo.png" width="112" height="112" alt="Tyller logo: a light prompt sign on a dark rounded square" />
  <h1>Tyller</h1>
  <p><strong>A lightweight, terminal-first workspace for steering AI coding agents.</strong></p>
  <p>
    <a href="#install">Install</a> ·
    <a href="#first-run">First run</a> ·
    <a href="docs/README.md">Docs</a> ·
    <a href="https://github.com/mahdyarief/tyller/issues">Issues</a>
  </p>
</div>

<p align="center">
  <img src="docs/images/main-dark.webp" width="900" alt="Tyller in the dark theme: a project's files on the left, a terminal with git output in the middle, main tabs along the top and a status bar at the bottom" />
</p>

Tyller is a desktop app that puts your coding agents and your terminals in one window. The agents are the command-line programs you already use, such as Claude Code, Codex or OpenCode: each runs in its own terminal tab, and Tyller shows what each one is doing, keeps the files, editor and git history beside them, and can let one agent hand work to others. It has no AI of its own, no account and no telemetry.

## Features

### Terminals first

Each project folder is a Space with its own main tabs. Terminals use libghostty-vt with WebGPU rendering (WebGL as fallback), and Spaces bring back their tabs, folders and layouts after a restart. You can also open workspaces over SSH or use WSL on Windows.

<img src="docs/images/main-light.webp" width="900" alt="The same view in the light theme: file list, terminal and main tabs" />

### Cards: side by side, each with its own tabs

Split a main tab into cards. Every card keeps its own row of tabs, so an agent, a shell and a file can sit next to each other.

<img src="docs/images/cards.webp" width="900" alt="Two cards side by side, each with its own row of tabs: a terminal with git output on the left, a TypeScript file in the editor on the right" />

### Agents

Agents run in ordinary terminal tabs, and their state (working, waiting for you, done) shows on the tab and in the Agents panel. With orchestration on, one agent can act as coordinator: it proposes workers, and the panel lists tasks, questions and reports.

On desktop or in `/app`, open the chat number in Coordinator to switch conversations. **New chat** opens a separate transcript and draft. **Make this Home** sets the starting chat for the next visit. **Hand off and archive…** lets you choose where unfinished work, worker replies and waits continue. You can still read the old chat. Completed messages and unsent chat drafts stay there. A Space shares its Board, memory, permissions and engine. Two chats can work at once. Further requests in the same chat wait in order. Use **Conversations** to stop a reply or cancel a queued message. After a handoff between busy chats, both current replies can finish before the combined queue starts. Choose a result in the bell to open its current chat. If a desktop window is still starting, choose the result again there. After an interruption, check Tasks and history for actions that may have run. Choose **Continue** for each reply you want to resume.

If the old agent is unavailable, open each affected chat. In **Conversations**, cancel queued messages first. Their text stays in history. Open **End reply #…** and choose **End without retrying** for each interruption. Tasks stay open and any uncertain actions still need checking. Select an available agent, choose **Review context**, check what you want to share, then **Confirm switch** and send a new message. Resolve interruptions in the current chat before using `/clear`.

When Coordinator asks related questions, open the task or use the card in its chat. Pick the allowed number of choices or write an answer if offered, then choose **Send answer** for that question. Recommended choices start unselected. A second device can answer another part. The last answer sends the group to the task’s current chat. Plan approval stays separate. Expand the work count to find tasks, unanswered decisions and waits after `/clear` or an engine change.

In **Activity**, choose **Open message** on an image entry to inspect its original message, including in an archived chat. Close the dialog to return to the task. Older entries may lack a verifiable link.

In **Memory**, delete a note and save to forget it. Future Coordinator excerpts in this Space filter the same sequence of words, ignoring case and separators. Reworded facts and images can still convey the information. Saved conversations, tasks, external files and content already sent to a model remain intact. Switching agents without notes omits them from the next message in the chat where you confirmed the switch. Other chats can send first. If the process fails before receiving the prompt, the same owner can retry manually with the approved context while it remains valid.

If you reload or change devices before the first delivery, choose **Review context** beside the active agent. The preview starts with **Start without prior context** and **Include memory** off. Choose what to share and check **Show context**. **Cancel** keeps your draft and the original approval. Choose **Confirm context**, then send your message once. Another manual message already in the queue can run after the first fails. Check **Conversations** before sending again. [Compatibility and recovery](design.md#conversation-history-and-recovery) covers older clients and downgrades.

In Coordinator, open **Checks** under the Space name on desktop or in `/app`. **Wait for change** reports the next task edit or the local deadline, whichever comes first. **Refresh** reads a linked pull request now through the host’s GitHub CLI. If the repository is unverified, use Refresh to identify it first. **Check once** reads a verified PR at the deadline. **Remind me** only reminds you.

Choose a deadline, then check **Active waits** or cancel one entry. A pending check follows its task through a handoff. Expand **Recent results** in this Space to see the outcome. A missed check resumes when Tyller reopens. Failed reads can retry after one minute and then five minutes. The last successful result stays marked out of date. These checks receive no GitHub events and never start an agent or change a PR.

Save PR links on the task before asking an agent to finish it. Tyller checks all linked PRs in the Space repository again at completion. Green CI, a closed PR without a merge, or an unavailable result cannot confirm a merge. Other repositories are references. For a combined result, Tyller rechecks the checkout after reading the PRs. You can still close the task yourself. If a linked PR still shows as open or draft, use **Refresh** to update its status for worktree cleanup. The task stays closed.

<img src="docs/images/agents.webp" width="900" alt="The Agents panel beside a coordinator terminal: one worker task waits for an answer to its question, one is in progress, and one has reported and waits for the coordinator" />

### Editor, Markdown and git

A CodeMirror 6 editor with opt-in language servers and Vim mode; Markdown with diagrams and an outline column, as preview, source or both in Split; image, video, audio and PDF viewing; a file explorer with fuzzy search; and source control with hunk staging, a commit graph and diffs.

<img src="docs/images/markdown.webp" width="900" alt="A Markdown document in Split view: source on the left, rendered preview with a diagram and a table in the middle, the document outline on the right" />

### In a browser and on a phone

The desktop app can serve the whole window at `/app` to devices you pair, and a lighter monitor at `/monitor`. Tabs, terminals and agents are the same ones as on the desktop.

<img src="docs/images/phone.webp" width="300" alt="Tyller's /app page at phone width, showing a terminal and the tab bar" />

## Install

Tyller 1.0.0 is the first release. Packages are on the [Releases](https://github.com/mahdyarief/tyller/releases) page:

| System | Download |
|---|---|
| Windows (x64) | the `.msi` or the `-setup.exe` installer |
| macOS (Apple silicon, Intel) | the `.dmg`. The app is not signed by Apple: allow it once in System Settings → Privacy & Security. |
| Linux (x64, arm64) | the `.AppImage`, `.deb` or `.rpm` |

Or with npm:

```sh
npm install -g tyller
tyller
```

The npm package downloads the program for your platform from the release on its first start and checks its checksum. On Linux it needs WebKitGTK 4.1 and GTK 3 (`libwebkit2gtk-4.1-0 libgtk-3-0` on Debian and Ubuntu, `webkit2gtk4.1 gtk3` on Fedora).

Every install has two programs: `tyller`, the app, and `tyller-cli`, the `tyller` command that agents use inside a Tyller terminal.

## First run

The first start lists the coding agents Tyller knows and whether each is installed on this computer. A missing agent with a supported installer has an Install button. Installation starts when you press it. The list comes back from the command palette (“Check agents”) or Settings → CLI Agents.

<img src="docs/images/readiness.webp" width="900" alt="The dialog “Agents on this computer”: one row per agent, marked Found or Not found, with an Install button on the missing ones" />

Then open a project folder (command palette → “Open Folder…”). It becomes a Space with a terminal in that folder.

## Desktop and `/app`

You can use Tyller on the desktop or in a paired browser. To open the same workspace on another device:

1. In Tyller, open Settings → Remote and turn on remote access. It listens on this computer only unless you choose Tailscale or the local network; the port is 7681.
2. Press “Pair a device”. Tyller shows a pairing code that works once and expires after a few minutes.
3. On the other device, open the address Settings shows, followed by `/app`, and enter the code.

Each paired device sees only the Spaces you give it under Devices, where you can also revoke it. Without a desktop session, `tyller --remote-serve` runs the same server headless (on loopback; add `--bind tailscale` for Tailscale).

## Running agents

Start an agent as you would in any terminal: type `claude`, `codex` or another agent's command in a tab. Tyller recognises it and shows its state on the tab and in the Agents panel. Agents and their commands are managed in Settings → CLI Agents, where you can also add your own.

**Orchestration** lets one agent give work to others. It is off in every Space until you turn it on in Settings → Agent Orchestration. In a local Space, your coordinator can propose workers through the `tyller` MCP server or CLI. You can approve starts individually, allow selected workers for a session or choose Always allow. Workers report back to the coordinator. See the [MCP and CLI guide](docs/control-api/v1/mcp.md).

## Updates

Tyller checks for a new version at start and from Settings → About.

| Install | What happens |
|---|---|
| Windows installer, macOS app, Linux AppImage | Tyller offers the update, then downloads, verifies and installs it |
| `.deb`, `.rpm` | Tyller tells you and shows the `apt` or `dnf` command |
| npm | Tyller tells you and shows `npm install -g tyller@<version>` |

## Build from source

Needs Rust (stable), Node 22+ with [pnpm](https://pnpm.io), the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your platform, and Python 3.12+ with `minisign` on PATH.

```bash
python3 scripts/provision_native_vt.py   # python on Windows
pnpm install
pnpm tauri dev                           # run in development
pnpm tauri build --no-bundle             # release programs, without installers
```

A full `pnpm tauri build` also makes the installers and their update signatures, which needs a signing key; `--no-bundle` skips both. The build also makes `tyller-agent`, the helper Tyller installs on an SSH host. Checks: `pnpm lint`, `pnpm check-types`, `pnpm test`, and in `src-tauri`, `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked`. Releases are described in [docs/releasing.md](docs/releasing.md).

On Linux under Wayland, if the window draws wrongly, try `WEBKIT_DISABLE_DMABUF_RENDERER=1`.

## Contributing

Issues and pull requests are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md), [TYLLER.md](TYLLER.md) and the [contributor docs](docs/README.md). Security reports: [SECURITY.md](SECURITY.md).

## Credit and licence

Tyller is based on [Terax](https://github.com/crynta/terax-ai) by crynta (Apache 2.0) and keeps taking changes from it. Terax's built-in AI assistant is not part of Tyller. Tyller is licensed under the same [Apache License 2.0](LICENSE); see [NOTICE](NOTICE).
