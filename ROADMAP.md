# Roadmap

What Tyller does today, what comes next and what stays out of scope.

For day-to-day work, see [GitHub Issues](https://github.com/mahdyarief/tyller/issues).

## What Tyller is

Tyller is a lightweight, terminal-first workspace for coding agents. Agents run in real terminals beside the editor, file explorer, Git history and previews. Tyller is based on [Terax](https://github.com/crynta/terax-ai) by crynta. Tyller has no built-in assistant or model.

Desktop and the browser app at `/app` are equal priorities. Paired devices use the same Spaces with the permissions you grant them.

## What Tyller is not

- Not an IDE clone. Language servers are optional. The editor, Markdown and source control load on demand.
- Not a general browser. The preview pane opens local dev servers and documents. Paired devices use `/app` to work in Tyller.
- Not a general workspace. Tools belong here when they support work in the terminal.
- Not a replacement for your shell or agent CLI. Choose the programs you run in each terminal.

## Themes

Use these goals to judge each feature.

1. **Agents in real terminals.** Use the agent CLIs you already have. Tyller runs them in terminals and lets them coordinate through its MCP server and CLI.
2. **Lightweight.** CI checks size limits for gzipped startup JavaScript (200 KB for the main window and 95 KB for settings) and total client JavaScript (3,000,000 bytes).
3. **Terminal-first.** Keep PTY input, output and rendering faithful to the programs running in the terminal.
4. **Cross-platform support.** Keep the core workflows available on macOS, Linux and Windows, including WSL workspaces on Windows.
5. **Security by default.** Check paths, terminal escape sequences and device permissions. Restrict the preview proxy to reported local ports.
6. **Simple defaults.** Automate routine work with the tools a project already uses. Keep settings together and let people override defaults when needed.

## Shipped

### Terminal

- [x] Multi-tab terminals using Ghostty's VT core and Tyller's renderer. Automatic mode uses WebGPU where available and falls back to WebGL.
- [x] Native PTYs for zsh, Bash, fish, PowerShell (`pwsh` and Windows PowerShell) and Command Prompt (`cmd`)
- [x] Split panes
- [x] Shell integration for working directories and prompt markers. Command Prompt reports the directory only.
- [x] Inline search, link detection, true-color
- [x] File drops insert quoted paths in supported shells
- [x] WSL workspaces on Windows and SSH workspaces with remote PTYs, OpenSSH authentication and host-key checks
- [x] Each Space has main tabs. A main tab can hold a workspace split into cards, each with its own tabs. Joining cards keeps every tab. Spaces restore tabs, working directories and layouts.
- [x] The block prompt suggests commands from shell history
- [x] With Background terminals enabled, local shells can survive app restarts. Reopen a saved pane or attach a detached terminal.
- [x] Rounded cards and a side menu with icons for files, Git, problems and agents

### Browser access

- [x] Paired devices can use `/app` on a desktop or phone, or `/monitor` for a smaller view. Each device gets access to specific Spaces.
- [x] `tyller --remote-serve` runs without a visible desktop window. The browser shows a reconnect dialog after a sustained connection loss.
- [x] Animated loading screen on desktop and in the browser, with reduced motion support

### Editor

- [x] Multi-language support (TypeScript / JavaScript, Rust, Python, HTML / CSS, JSON, Markdown, Go, C / C++ / Java / C#, PHP)
- [x] Opt-in LSP support with diagnostics, navigation, completion, formatting, and custom servers
- [x] Vim mode

### Themes and Customization

- [x] Built-in and custom app and terminal themes with theme file import
- [x] Background images with adjustable opacity and blur
- [x] App-theme-aware and independently selectable editor themes

### File Explorer

- [x] File and folder icons based on names and extensions
- [x] Fuzzy search, keyboard navigation, inline rename, context actions
- [x] Live filesystem updates in the explorer and open editor tabs

### Git / Source Control

- [x] Source control panel (stage, commit, branch)
- [x] Git history with commit graph
- [x] Per-file diffs

### Coding agents

- [x] Built-in commands for Claude Code, Codex, Antigravity (`agy`), Pi, OpenCode, Grok, Freebuff, OpenClaude, CommandCode and Kilo Code. You can change each command or add your own. An Install button appears for missing agents with a supported installer.
- [x] Agent status on tabs and notifications for agent activity
- [x] Orchestration is off by default. Enable it per Space to use Coordinator and Tasks together in the Agents panel.
- [x] In a local Space, a coordinator uses the `tyller` MCP server or CLI to assign tasks, reuse idle workers and receive reports.
- [x] Worker approval per Space. Choose Ask, allow selected workers for a session, or choose Always allow. Paired devices with full access can manage workers in assigned Spaces unless you restrict them.
- [x] Project MCP presets with setup hints and a choice of agents. Import skills from `.agents/skills`.
- [x] Usage reads local logs and checks available quotas for Claude, Codex and Antigravity using existing CLI sign-ins. Browsers need a separate grant.

### Previews

- [x] Preview local dev servers from URLs detected in terminal output
- [x] Image, video, audio, and PDF viewers
- [x] Markdown source, rendered preview or both side by side
- [x] Sandboxed iframe for web previews with an option to open the page externally

### Platform Integration

- [x] macOS (Apple silicon and Intel, DMG), Linux (x64 and arm64, `.deb`, `.rpm` and AppImage) and Windows (x64, MSI and NSIS)
- [x] The NSIS installer adds **Open in Tyller** to Windows Explorer
- [x] Since 1.0.0, `npm install -g tyller` installs a launcher that downloads and verifies the programs on first use
- [x] Update checks offer installation for macOS apps, Windows installers and Linux AppImages. For `.deb`, `.rpm` and npm, Tyller shows the update command.

### Security

- [x] Trust checks for terminal escape sequences before they change state
- [x] Secret-path checks on reads and writes, workspace authorization and per-device access grants

### Engineering

- [x] Regression tests for PTYs, access controls, the editor, explorer, themes and native commands
- [x] CI checks source file size and naming. Contributors run `cargo fmt` locally.
- [x] The release workflow takes the changelog and release text from the annotated tag message. Merging into `main` requires passing CI.

### Download sizes

The [v1.0.0 release](https://github.com/mahdyarief/tyller/releases/tag/v1.0.0) had these installer sizes. The local Linux `tyller` release binary for 1.0.0 measured 35,370,864 bytes before packaging.

| Platform | Download | Bytes |
|---|---|---:|
| Linux arm64 | `Tyller_1.0.0_aarch64.AppImage` | 102,623,752 |
| Linux arm64 | `Tyller_1.0.0_arm64.deb` | 17,862,810 |
| Linux arm64 | `Tyller-1.0.0-1.aarch64.rpm` | 17,863,552 |
| Linux x64 | `Tyller_1.0.0_amd64.AppImage` | 106,809,848 |
| Linux x64 | `Tyller_1.0.0_amd64.deb` | 18,402,276 |
| Linux x64 | `Tyller-1.0.0-1.x86_64.rpm` | 18,406,569 |
| macOS Apple silicon | `Tyller_1.0.0_aarch64.dmg` | 16,287,951 |
| macOS Intel | `Tyller_1.0.0_x64.dmg` | 17,282,028 |
| Windows x64 | `Tyller_1.0.0_x64_en-US.msi` | 18,640,896 |
| Windows x64 | `Tyller_1.0.0_x64-setup.exe` | 14,564,478 |

## Planned

### Coming next

- [ ] SFTP and port forwarding for SSH workspaces
- [ ] Extensible slash commands and reusable skills beyond project skill imports
- [ ] Per-tool trust settings

### Longer horizon

- [ ] Move selected TypeScript code to Rust where profiling shows a measurable benefit

## Wanted contributions

Propose an approach in [GitHub Issues](https://github.com/mahdyarief/tyller/issues) before starting a substantial change.

- **Regression tests.** Cover bug fixes and the boundaries between the PTY, the app and the browser.
- **Performance.** Profile startup, bundle size, memory use and input latency before proposing a change.
- **Platform-specific bugs.** Check rendering on different systems, shell integration and WSL paths.
- **Documentation and translations.** Improve examples, screenshots and guides.
- **Themes.** Terminal and editor themes and app colors.

## Out of scope

- **Heavyweight IDE infrastructure.** Integrated debuggers, profilers, unbounded indexing and always-on extension hosts stay out of scope.
- **Notebook and document workspaces.** Documents open alongside the terminal.
- **Package manager and toolchain UIs.** Run `npm`, `pip` or `cargo` in the terminal.
- **Full web browser features.** The preview pane is for local dev servers and documents. Open a page externally if the sandbox prevents sign-in.
- **Telemetry, analytics and accounts.** Tyller uses local settings and device pairing.
- **Built-in token-saving features.** Agents manage their own context.
- **IDE-scale extension marketplaces.** Projects can configure MCP servers for their agents.

## Decision authority

The maintainer ([@mahdyarief](https://github.com/mahdyarief)) decides direction and scope.

If you disagree with a decision on a pull request, open an issue to discuss it.
