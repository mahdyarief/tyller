# Security

Tyller runs shells, reads and writes files, and lets coding agents act in your workspace, so security bugs matter. If you find one, please tell us before posting it publicly.

## Reporting

Report it privately on the [Security tab](https://github.com/mahdyarief/tyller/security) of the repository ("Report a vulnerability"). Include:

- What the issue is and what it lets an attacker do
- Steps to reproduce (a small PoC is great)
- Version, OS, arch

Once it's fixed, we'll credit you in the release notes - unless you'd rather stay anonymous.

Please **don't** open a public GitHub issue for security reports.

## Supported versions

Only the latest version gets security fixes. See the current version in `package.json`.

## What's in scope

- The Rust backend in `src-tauri/` (PTY, FS, IPC, plugins, the agent control API, the web remote)
- The frontend in `web/src/` - anywhere untrusted input lands (terminal output, file content, agent reports)
- Release artifacts on GitHub, once there are any

## What's not

- Bugs in upstream deps (Tauri, CodeMirror, libghostty…) - report those upstream. We'll ship the fix once it's released.
- Bugs that are also in Terax: report them to [Terax](https://github.com/crynta/terax-ai) too.
- Anything that needs an already-compromised machine or a local attacker with shell access

## What we do to keep things safe

- **No telemetry.** Tyller only talks to the network when you ask it to.
- **Agent approval.** What a coordinator agent asks Tyller to do for it (start a worker, send a brief) needs your OK, as set in Settings.
- **No Node in the renderer.** The frontend only reaches the host through the allow-listed Tauri commands.
- **Pairing for browsers.** `/app` and `/monitor` serve only devices you paired.

## What we can't promise

- Tyller runs whatever you (or an agent) tell it to run, with your permissions. That's kind of the point of a terminal.
- A coding agent sends what it reads to its own provider. Read that provider's retention policy.
