# dy follows upstream's move from React to Solid (0.10)

> **Status update (2026-12-14) — supersedes the draft wait and the `dy-next` naming in this plan.**
> The November 2026 strategy below ("do not port while upstream is draft", build a separate
> `dy-next` branch) is **superseded**. As of 2026-12-14:
>
> - The React release is archived on `main` at `a47cc56c`, with the React `dydev` tip
>   `abdf861b` kept as `archive/react-dydev-abdf861b`. React stays the daily production
>   build; do not port new features to it.
> - `dydev` in an isolated worktree is based on pinned
>   upstream `2c122bac` (Solid 2 + native VT 1.1.0 + 6 post-merge fixes, including #1550).
>   There is no `dy-next` branch; Solid work happens on `dydev` in that worktree.
> - Execution follows the 5-phase Solid 2 work plan (Phases 0-4): Phase 0 baseline and
>   isolation, Phase 1 persistence and PTY survival (`P1-A` to `P1-D`), Phase 2 SSH and
>   browser contracts (`P2-A` to `P2-C`), Phase 3 Solid 2 feature parity (`P3-A` to
>   `P3-E`), Phase 4 combined verification and release decision. The feature ledger at
>   `docs/contributing/dy-features.md` is the port checklist; every active row there is
>   `pending Phase 1/2/3` until its owner lands it with its required verification test.
> - PTY handoff, rescue, parking, lease transfer, and renderer tab publishing are
>   **Retired** (deleted by `2b37f5ea` on the React line; replaced by process ownership
>   of terminals and independent views). Do not port them. The phase and estimate text
>   below is kept as history; where it conflicts with this banner or the 5-phase work
>   plan, the banner and the work plan win.


## Decision
On 2026-11-30 the user decided dy will follow upstream's frontend migration, to keep taking upstream changes. This plan says how, in what order, and what must be true before each phase starts. It is a roadmap: phases 2 to 5 get their own detailed plan after the spike in phase 1.

## Facts (measured 2026-11-30)
**Upstream** (crynta/terax-ai):
- The migration lives on branch `migration/v0.10` (head `2e1a7f79`, 109 commits ahead of `main`), with nine **draft** PRs on top (#1542 to #1550). #1550 removes React. Nothing is in `main` yet.
- It is more than a UI rewrite. Against `upstream/main` the branch adds about 50,000 lines of Rust:
  - `crates/tyller-state`: tabs, spaces, settings, shortcuts, themes, agents, explorer, SCM and history as **state in Rust**, published to windows as topics with subscriptions (`modules/state_stream`, `modules/workspace_state`). Zustand and the React stores are removed.
  - `crates/tyller-vt`, `tyller-vt-sys`: native libghostty-vt is the default terminal core (#1541), so the terminal model also moves from the webview into Rust.
  - `crates/tyller-ai`: the assistant runtime in Rust; the AI SDK is removed.
- The new frontend is `web/src/{app,core,ui,features,settings}`. Menus, dialogs, popovers and tooltips are temporary until Kobalte 2.0. Upstream says packaged-app parity and Windows/Linux runtime checks are still pending.

**dy** (dydev at `5b7ece8`) is 345 commits ahead of `upstream/main`:

| Area | dy's difference from upstream/main |
|---|---|
| `src-tauri/src` | 112 files, +28,758 / −4,879 |
| `src-tauri/crates` | 49 files, +14,256 (three dy-only crates) |
| `src` (React) | 422 files, +33,865 / −2,551 |

- **dy-only Rust:** crates `tyller-agent`, `tyller-remote-protocol`, `tyller-workspace-core`; modules `web_remote`, `remote`, `remote_agent`, `live_server`, `sysmon`, `agent_command`.
- **dy-only frontend modules:** `web-remote`, `remote`, `live-server`, plus the browser pages in `src/web`.
- **PTY handoff is dy-only.** `pty_prepare_handoff` and everything built on it (attachment leases, moving a space to another window, rescue, parking) exist in neither `upstream/main` nor the migration branch.

## What this means
- **Merging is not an option for the frontend.** #1550 deletes the React tree; merging it into dydev gives a modify/delete conflict on about 420 files. The frontend is ported feature by feature onto upstream's tree.
- **dy-only Rust mostly carries over** (new crates and modules do not conflict). The 112 dy-modified upstream Rust files do not: upstream moved state and the terminal core under them.
- **Some dy machinery may no longer be needed.** dy invented handoff, rescue and parking because tabs and the terminal model lived in a webview, and a webview that goes away takes them with it. With state and the terminal model in Rust, a reloaded `/app` page may simply subscribe again. Phase 1 has to answer this before any of it is ported.
- **The web remote is the big item.** It has no upstream counterpart, and its design (relay windows that host spaces for a browser) rests on the React app. On 0.10 the natural design is the browser subscribing to the same state topics over HTTP. That is a redesign, not a port.

## Strategy
1. **Do not port while upstream is draft.** Their tree changes daily; porting now means porting twice.
2. **Build `dy-next` on top of upstream 0.10**, feature by feature, in the order under "Phases". dydev (React) stays the production build until `dy-next` passes the cutover checks.
3. **Run both side by side.** `dy-next` uses its own identifier and port (like Tyller Dev today), so `tyller-remote` keeps running the React build until the user switches.
4. **Port by ledger.** Every dy feature is a row with its files, tests and a decision: port, redesign, drop, or "upstream has it now".

## Phases
### Phase 0: prepare, while upstream is still draft (starts now)
No port work. The goal is a small, well-described gap on the day 0.10 lands.

| # | Step | Size |
|---|---|---|
| 0.1 | **Feature ledger** `docs/contributing/dy-features.md`: one row per dy feature (from `git log upstream/main..dydev`, CHANGELOG and `docs/`), with: what the user gets, Rust files, pure-TS files, React files, tests, and how much the user relies on it (daily / sometimes / never). The user marks the "never" rows; they are not ported. | 3 h |
| 0.2 | **Keep the gap small:** take upstream `main` commits and small PRs as they come (`../2026-11-30-upstream-prs-round-2/plan.md`). | ongoing |
| 0.3 | **Write for the port.** New dy work puts behaviour in Rust or in framework-free TypeScript with tests, and keeps React thin. No new React-only features unless the user needs them now. | rule |
| 0.4 | **Watch upstream weekly:** `git fetch` `migration/v0.10`; note in the ledger what upstream now does itself (each one is a dy feature that need not be ported), and whether #1542 to #1550 left draft. | 15 min/week |
| 0.5 | **Build the migration branch once** on the dev box (`pnpm install`, `cargo check`, then `tauri build --no-bundle` into a **separate target dir**), to learn its build needs (libghostty-vt needs Zig or a prebuilt library) before it matters. Never install it over `~/.local/bin/tyller`. | 1 h |

**Phase 0 ends when** upstream merges #1550 into `main` or tags 0.10.0.

**Progress (2026-12-03):**
- **0.1 done:** `docs/contributing/dy-features.md`, 66 rows against dydev `b447a27d`. The Use column is `?` everywhere until the user marks it. Refresh it after the independent-terminals plan lands.
- **0.4:** #1542 to #1550 are still drafts (last updated 2026-11-29); `migration/v0.10` is unchanged at `2e1a7f79`; upstream `main` gained only two Dependabot bumps (`7b41a52d`).
- **0.5 done (Linux x86_64, this dev box):** `migration/v0.10` builds. A separate worktree (detached at `2e1a7f79`, its own `src-tauri/target`); nothing installed.
  - Native VT inputs come from `python3 scripts/provision-native-vt.py`: Zig 0.17.1 and libghostty-vt 1.0.2 sources plus deps into `.tools/` (502 MB). It needs Python 3.12+ and `minisign` on `PATH` (not packaged here; the official 0.12 binary in `.tools/bin` worked). Both archives are checked by sha256 and minisign signature.
  - `tyller-vt-sys/build.rs` unpacks the deps with the system `tar`, then builds libghostty-vt with Zig and links it statically (no extra runtime library).
  - Times on this box: `pnpm install` 50 s, `cargo check --locked` 151 s, `pnpm tauri build --no-bundle` 415 s. Target dir 5.8 GB, `node_modules` 750 MB. Output: `tyller` 26 MB, `tyller-cli` 0.5 MB.
  - The branch's identifier is still `io.github.mahdyarief.tyller`, the same as dy's production app. The phase 1 spike must give `dy-next` its own identifier before running it, or it shares settings and `tyller-spaces.json` with production.
  - Agent environments only: GNU tar 1.35 fails with "Function not implemented" under the agent's inherited seccomp filter, so the spike used a Python stand-in for `tar` in `.tools/bin`. A normal shell does not need it.
  - Not done: running the built app (that is phase 1).

### Phase 1: spike on upstream 0.10 (2 days, the day it lands)
Branch `dy-next` from the upstream tag. No dy code yet. Answer, with evidence:
1. Does it build and run on the dev box under `xvfb-run`, as Tyller Dev, on its own port?
2. Is it usable daily on Linux? (Upstream listed Linux runtime checks as pending.)
3. Where do tabs, spaces and the terminal model live, and what survives a webview reload without dy's handoff? Write down which of handoff / rescue / parking is still needed.
4. Can a browser subscribe to `state_stream` topics over HTTP, and drive the terminal from native `tyller-vt` output? This decides the web remote's design: **(a)** topics over HTTP (redesign, simpler, no relay window), or **(b)** the relay-window design ported as it is.
5. Do the three dy-only crates and `modules/remote` compile against it unchanged?

**Go / no-go.** Go when 1 and 2 hold. If 2 fails, stay on React, keep phase 0 running, and repeat the spike at the next upstream release. The spike ends with a written report and a re-estimate of phases 2 to 5.

### Phase 2: dy's Rust foundation (about 1 to 2 weeks)
In ledger order: the three dy-only crates; `remote` (SSH workspaces) and `remote_agent`; `sysmon`; `live_server`; the `tyller-cli` install path and docs; dy's fixes in shared Rust files, re-applied one feature at a time with their tests. A dy fix that upstream has meanwhile made its own way is dropped and noted.

### Phase 3: terminal and PTY (about 1 week, less if the spike drops handoff)
Only what phase 1 found still necessary: PTY lifetime independent of any webview, `--remote-serve`, the systemd unit, pairing and device grants (`web_remote/devices.rs`, `server.rs`, HTTPS through `tailscale serve`).

### Phase 4: web remote on Solid (about 2 to 3 weeks)
The monitor first (small, phone-first, the user's daily tool), then `/app`. Design (a) or (b) from the spike. The monitor's pure helpers (`groupBySpace`, selection, attention, filter) and their tests move over unchanged.

### Phase 5: the remaining dy features (about 2 to 4 weeks)
Ledger rows marked "daily" first, then "sometimes". Each row: port, test, tick.

### Phase 6: cutover
- `dy-next` runs beside production for a week as the user's main tool, with no blocker.
- Every "daily" ledger row is ticked; every unported row is listed in the release notes.
- Then: `dy-next` becomes `dydev`, the React line is kept as branch `dy-react` (fixes only, no features), `tyller-remote` is switched by the user, and `main` follows by PR.

## Estimates
Phases 2 to 5 total roughly **6 to 10 weeks** of agent work with the user testing. This is a rough figure: it depends on what the spike says about handoff and the web remote design, and on how stable 0.10 is. It is re-estimated at the end of phase 1.

## Risks
- **Upstream is not done.** Temporary menus and dialogs, pending Linux checks. Following too early means living with their bugs. The go/no-go in phase 1 is the guard.
- **The web remote redesign may be larger than a port.** If topics over HTTP do not carry everything `/app` needs, fall back to design (b) and accept more code.
- **Two lines for a while.** During phases 2 to 6, fixes may be needed in both React and Solid. Keep React changes to fixes only.
- **Native terminal core on Linux.** `tyller-vt` needs a toolchain dy does not use today. Step 0.5 finds out early.
- **Losing a feature silently.** The ledger is the only protection; nothing is "ported" until its row is ticked with a test or a live check.

## Rules
- Never restart or signal `tyller-remote` for this work, and never install a `dy-next` build over `~/.local/bin/tyller` before the cutover.
- `dy-next` builds use a separate Cargo target dir and a separate app identifier.
- Every dy feature keeps its original commits' authorship in the ledger (who wrote it, which upstream PR it came from).
- Reply to the user in Indonesian; code, commits and docs in English.

## Handover prompt (phase 0 only)
```
Read docs/superpowers/plans/2026-11-30-follow-upstream-solid-migration/plan.md (the main checkout, branch dydev) and do Phase 0 steps 0.1 and 0.5 only. Do not start any port. Other agents are editing this tree: stage only your own files by path, use a separate Cargo target dir for 0.5, and never restart tyller-remote or install over ~/.local/bin/tyller. Reply in Indonesian; code, commits and docs in English.
```
