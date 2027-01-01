# Tyller MCP and CLI guide

## Overview

MCP is a transport over the existing control socket. The stdio server
(`tyller mcp`) speaks JSON-RPC 2.0 to the agent CLI and forwards allowed
operations to the Tyller host through `tyller-sdk`. The CLI commands use the
same operation names and validation. The host decides identity, capability
filtering, and approvals; nothing in the MCP payload can claim a pane, space,
or token.

Human-only actions are deliberately not tools: toggling orchestration, binding
a coordinator, launching/approving workers, taking over a worker, deciding
stop requests, changing the coordinator settings, and claiming coordinator proposals exist
in the desktop and paired web panels. A browser with full access has these controls in its assigned Spaces unless the desktop switched them off; any other browser needs explicit per-device, per-Space grants. See the [permission matrix](permission-matrix.md#people). Stop confirmation requires the session that launched the worker.

The desktop app binary answers `agent` and `task` commands (with
a subcommand), `hook`, and `mcp` itself before it starts its runtime or opens a
window. A first word that is an existing folder is still opened as a path when
the second word is not a known subcommand.

## Configure an agent

Start the agent in a Tyller terminal: the server finds the app through the
`TYLLER_CONTROL_ADDR`, `TYLLER_CONTROL_TOKEN` and `TYLLER_PANE_ID` variables of
that terminal. If the agent does not find `tyller`, use the full path that
`command -v tyller` prints there.

**Claude Code** passes its environment on. In `.mcp.json` at the project root:

```json
{ "mcpServers": { "tyller": { "command": "tyller", "args": ["mcp"] } } }
```

**Codex** passes only the variables it is told to. In `~/.codex/config.toml`:

```toml
[mcp_servers.tyller]
command = "tyller"
args = ["mcp"]
env_vars = ["TYLLER_CONTROL_ADDR", "TYLLER_CONTROL_TOKEN", "TYLLER_PANE_ID"]
```

Name the variables only; never write the token into a file. It changes with
every terminal.

## Prerequisites

The nine workspace tools need only point 2 and a Space with a root folder. The
agent and task tools need all of these.

1. **Orchestration enabled for the Space.** The Space preference
   `orchestration.enabled` must be true and the terminal must belong to the
   current activation epoch.
2. **Local, non-private terminal.** `delegation::public_agent` rejects private
   terminals, remote-preserved Spaces, and non-local Space environments. The
   terminal pane must still exist as the authenticated PTY generation for the
   same owner window. Otherwise no tool is listed.
3. **Agent commands on.** Starting a coordinator sets `team.mcp` for the Space.
   When a stored Space has it off, the Agents panel says "Agent commands are off"
   with a "Turn on" button. While it is off there are no orchestration operations. The nine workspace tools remain independent.
4. **Agent CLI wired to the server.** The host injects
   `TYLLER_CONTROL_ADDR` (loopback address), `TYLLER_CONTROL_TOKEN`, and
   `TYLLER_PANE_ID` into each terminal pane's environment. See
   [Configure an agent](#configure-an-agent). The SDK accepts only a loopback
   address or a local socket path. "Extra tools for agents" in
   Settings writes other MCP servers to the project files of Claude, Codex,
   Antigravity, Freebuff and OpenCode. OpenClaude and CommandCode read Claude's file, `.mcp.json`; Kilo Code reads OpenCode's. An agent without MCP can coordinate with the `tyller` command instead,
   see [CLI equivalents](#cli-equivalents).
5. **Coordinator or worker.** A **coordinator** is a terminal pane explicitly bound by a human
   with "Bind current terminal" (`BindCoordinator`). Binding requires `manage`
   permission and `team.mcp`, and the coordinator is invalidated when the pane,
   PTY generation, Space, or epoch changes. Saving the coordinator settings keeps the
   binding. A terminal that is
   already a live worker cannot be bound (`ineligible terminal`). A **worker**
   is a live non-manual, non-hidden run launched by the human from `WorkerPanel`
   in the current epoch, not yet complete. Worker scope takes
   precedence when a pane matches both; a worker may only call worker-scoped
   tools, and a coordinator may only call coordinator-scoped tools.

## Supported tools

Only operations present in the caller's capability list are listed by
`tools/list` and accepted by `tools/call`; `agent_wait` is listed when both
`agent_list` and `agent_spawn` are available. The capability list is re-queried
on every call.

| Tool | Caller | Arguments | Notes |
|---|---|---|---|
| `get_context` | Any allowed pane | none | Returns the caller's own `spaceId`, `tabId`, `paneId` and `host`. |
| `get_selection` | Any allowed pane | none | Asks the person to share the selected editor text once. Returns `text`, or `permission_denied` when they refuse, do not answer in about 4 seconds, or the window is not focused. |
| `notify` | Any allowed pane | `message` | Shows a short status. Within 1.5 seconds of the last one it is dropped and `coalesced` is true. |
| `list_terminals` | Any allowed pane | none | Lists the open terminal tabs of this Space, including agent tabs a person opened (`tabId`, `title`, `paneId`, `status`, `position`), never their contents. `agent` is `{name, state}` while an agent runs in that pane, and `lastOutputAt` the time (Unix milliseconds) the terminal last printed. `state` is `running`, `quiet`, `working`, `waiting`, `finished`, `failed` or `idle`; see [Agents without hooks](#agents-without-hooks). `agent_list` lists only the workers Tyller manages. |
| `manage_layout` | Any allowed pane | `action`; `tabId` for `focus` and `split`; `percent` for `resize`; nothing more for `restore` | Arranges existing terminal tabs. Works only while the caller's tab is the active one, and never closes a tab. |
| `show_diff` | Any allowed pane | `path`, optional `staged`, `focus` | Opens the working-tree diff of a file, or the staged one. The repository is not changed. |
| `open_file` | Any allowed pane | `path`, optional `line`, `column`, `focus` | Opens a file in the editor. |
| `show_preview` | Any allowed pane | `path`, optional `mode` (`preview`\|`split`), `beside`, `focus` | Shows Markdown or Mermaid; HTML and PDF only in `preview` mode. |
| `get_diagnostics` | Any allowed pane | `path`, optional `offset`, `revision` | Reads the diagnostics of an open file; `not_analyzed` when it is not open. `offset` above 0 needs `revision`. |
| `agent_list` | Coordinator | none | Lists live non-manual workers owned by this coordinator, with `model` when known. `conversation` is `continues` when the run continued an earlier worker's conversation, otherwise `new`. `free: true` marks a worker that is done, still open and ready for its next task. `lastOutputAt` is when its terminal last printed, and `quiet: true` says that a Freebuff worker has printed nothing for long. |
| `agent_wait` | Coordinator | optional `since`, `seconds` (1 to 50, default 50) | Waits until `agent_list` or `task_list` differs from `since` or the time ends; `lastOutputAt` and `quiet` do not count as a difference. With `changed` false the answer is `{changed, cursor}` only, except that without `since` it always carries all current agents and tasks and answers at once with `changed` true when a worker already reported, is complete or ended. With `changed` true and `since` it carries only the agents and tasks changed since `since`, the tasks of the returned runs with their current revision, and a run that left the list as `{runId, name, status: "gone"}`. It polls `agent_list` and, when offered, `task_list` once per round every 2 seconds and opens a fresh control connection per poll. While work is left the answer has `next`. A cancelled call or a closed pipe ends it at once without an answer. |
| `agent_status` | Coordinator | `name` | Reads one of those workers' current status, with the same fields. |
| `agent_spawn` | Coordinator | `name`, `provider`, `brief`, `requestId`, optional `title`, `model`, `task`, `newWorker` | Proposes one new worker; requires human approval. While a worker of the same agent is free it starts nothing and answers `worker_free`; `newWorker: true` really wants another one. See [A free worker first](#a-free-worker-first). `task` names the task it works on; without it Tyller makes one from the worker title. |
| `agent_assign` | Coordinator | `name`, `brief`, `requestId`, optional `title`, `task` | Proposes a follow-up run for a worker owned by this coordinator, reusing its provider and model; requires human review. The worker goes on in the same tab under the same name. Without `task` it belongs to the worker's last task until that is done, then to a new one. Also works after its process has exited. See [Continuing a conversation](#continuing-a-conversation). |
| `task_create` | Coordinator | `title`, `requestId`, optional `note`, or the old form `name`, `brief`, `requestId`, optional `title` | The new form creates one task and returns `{task, revision, status}`. With `name` and `brief` it is the same as `agent_assign`; a mix sending `name` or `brief` with `note` is refused. |
| `task_update` | Coordinator | `task`, `revision`, and at least one of `status`, `note`, `title` | Updates one task at its current revision and returns `{task, revision, status}`. A stale revision answers `stale_context` with the current task as `{task, revision, status}`. `status` is `planned` (not started), `in_progress` (the coordinator is doing it), `waiting` (the coordinator must act), `needs_you` (the person must answer; a `note` is required), `done` (the coordinator checked the result) or `canceled`. |
| `task_list` | Coordinator | optional `after` | Lists the open tasks and the 10 newest closed tasks of this Space, with `id`, `title`, `status`, `stored`, `note`, `setBy`, `revision`, `personRevision`, `runs`, `reason`, `createdAt` and `updatedAt`. |
| `agent_stop` | Coordinator | `name`, `requestId` | Requests confirmation to stop a worker. |
| `task_send` | Coordinator | `id`, `requestId`, `message` | Leaves a message for one worker; `id` is its `runId` from `agent_list`. Nothing is typed into its terminal. |
| `task_artifact` | Coordinator | `id`, `requestId`, `message`, `artifact` | Same, with an existing file in the Space root, by its relative or absolute path. The file is not copied. |
| `task_inbox` | Worker | none | Reads the messages for its own run: `requestId`, `message`, `artifact`. The newest 32 are kept. Messages from before a person took the worker over are no longer delivered. |
| `task_report` | Worker | `message`, optional `artifact`, `state` (`progress`, default; `question`, `done` or `failed`), `verified`, `files`, `unchecked` | Records the worker's progress report, with a result file in the Space root, by its relative or absolute path. `question` asks the person something and raises the waiting count; `done` says the work is finished and the coordinator must check it; it needs `verified` (how it was checked) and `files` (the changed files, or `none`), else nothing is recorded and the answer is `incomplete_report` with `missing` and `advice`. These parts and `unchecked` stand under the message in the report; `failed` says the worker cannot go on. A later progress report clears `question` and `failed`. `agent_list` and `agent_status` give its path as `artifact`, never its content. The next report replaces both. |
| `task_complete` | Coordinator | `name`, `revision` | Marks a worker complete only after a report and at the matching revision. |

### Parts of a worker's task

A worker may split its own task. The Space setting "Sub-worker levels" says how
many levels of workers may stand below the coordinator's own ones: Off, 1, 2 or
3 (default 3). Only a person changes it.

- The worker calls `agent_spawn` or `agent_assign` as a coordinator does, with a
  complete brief. Tyller sets the task of the worker as `parentTask` and marks
  the new task `byWorker`. The worker approval mode, the limit of four workers
  and the reuse of a free worker are the same. A `task` must be one of its own
  parts.
- `agent_list` and `task_list` show it its own parts only (`part: true`). What a
  part reports or asks arrives in the inbox of the worker, and the coordinator
  sees it in its lists with `reportsTo`. A question with recipient `person`
  goes to the person.
- `task_report` with state `done` is refused with `parts_open` while a part is
  open. It closes a part with `task_complete`, or with `task_update`, status
  `done` or `canceled` and a note.
- When the worker fails, exits or is taken over, its parts go on and report to
  the coordinator, or to the next worker of the same task. When it is stopped,
  its parts are stopped and canceled; a result that was already reported stays
  to be checked.

A settings file from an older version can still hold roles, skills and shared
texts. No tool lists them and no panel edits them. They stay in the file, its
shared texts are still added to every worker brief, and a follow-up of a worker
that had a role keeps that role.

### Agents without hooks

Freebuff has no hooks, so Tyller knows only three things about it: that its
process runs, whether its terminal prints, and what the program signals to the
terminal (OSC 9, 99 or 777, shown as `waiting`). After the brief Tyller only
looks; it writes nothing more into that terminal. Its report comes through the
`tyller` command that its brief names.

- `running`: it runs, and printed something in the last minute.
- `quiet`: it runs, and printed nothing for a minute. This can mean that it is
  done, thinks, or waits for the person; Tyller does not know which. It becomes
  `running` again after about three seconds of steady output, not after one
  redraw. The task does not change.
- Ended: the terminal has no `agent` any more, and a worker leaves `agent_list`
  (`agent_wait` returns it as `gone`). When it ends without a `done` or `failed`
  report, its open task becomes `needs_you` with the reason in `note`.

Freebuff is recognised as `freebuff`, `freebuff-auth run ...`, with a path or
through a runner such as `npx`. Behind a script with another name it is
recognised on Linux and macOS only.

`open_file`, `show_preview`, `get_diagnostics` and the other interface tools act
on the screen that holds the terminal's Space, a desktop window or an `/app`
page, and `get_diagnostics` reads only that screen's editor. When the page is
gone they fail; see [Identity](contract.md#identity).

Tools carry MCP annotations. `get_context`, `list_terminals`, `get_diagnostics`,
`agent_list`, `agent_status`, `agent_wait` and `task_list` are read-only; `agent_spawn`, `agent_assign`, `task_create`,
`task_update` and the other `task_*` tools are not destructive and stay inside
the workspace;
`agent_stop` is destructive. An MCP client may use these hints to decide
whether to ask the person before a call.

String bounds enforced both by MCP schema/CLI validation and the host:
`name` ≤ 64, `id`/`requestId` ≤ 128, `brief` ≤ 8192, `message` ≤ 2048
(256 for `notify`), `artifact` ≤ 1024 and `path` ≤ 4096 bytes, and all must be
non-empty. `title` is one line of 1 to 80 characters; when omitted in the old
`task_create` form it is the first non-empty line of `brief`, cut to 80
characters. `note` is at most 240 characters and may be empty. Neither `title`
nor `note` may contain control characters or the invisible direction
characters U+200E–U+200F, U+202A–U+202E and U+2066–U+2069. `task` is a
positive `u32`; `status` is one of `planned`, `in_progress`, `waiting`,
`needs_you`, `done` or `canceled`. `state` is one of `progress`, `question`,
`done` or `failed`. A `message` for `task_send` or `task_artifact` is one line.
Unknown fields are rejected.

For `agent_spawn`:

- `provider` is always required. Without it the host answers `unknown_agent`, with
  the names that are turned on in the message.
- `provider` is an agent's short name: 1 to 64 bytes of `a-z 0-9 -`, starting
  with a letter. A built-in uses its id, for example `claude` or `codex`. A
  custom agent uses a name made from its label: "Command Code" is
  `command-code`. A name that is taken gets `-2`, `-3` and so on. The start text
  lists the names, and `agent_list` and `agent_status` answer with
  them. The stored id of a custom agent is accepted too.
- MCP and the CLI check only this shape. The host finds the agent when the
  proposal is made, so renaming it afterwards does not change what is started.
  An agent that is missing or disabled returns `unknown_agent`, with the names
  that are turned on in the message.
- `model` is 1 to 64 bytes of `A-Z a-z 0-9 . _ : / [ ] -` and must not start
  with `-`. Without it the worker uses the CLI default.
- When the stored settings of the Space list allowed models, a model outside the list returns
  `model_not_allowed`. Without such a list, a model that the agent does not report
  itself returns `model_not_allowed` too. The message names the valid models. An
  agent whose models Tyller cannot read takes any valid model, and leaving `model`
  out is always allowed.
- Naming a model for an agent that has no model flag in Settings returns
  `model_unsupported`.
- Callers name only an agent and a model, never a command, flag or
  environment value. The person sees the resolved command before approval, and
  approval is refused if that command changes after the review.
- Workers start without a shell. An agent command that uses pipes, `&&`,
  variables, substitutions or aliases returns `unsupported_command` at launch.
  Quotes and leading `NAME=value` entries work. A leading `PATH=` also decides
  where the program is looked up; its relative entries are ignored.
- For an agent set to manual briefs, approval opens the agent and the panel
  shows a "Copy prompt" button, and the brief when the card is opened. The person pastes it; Tyller
  never types into the terminal. The wait ends when the person presses Enter
  there after a text about as long as the brief, or with the worker's first
  call.

### What a worker is told

`brief` is the whole task: the worker sees nothing of the coordinator's
conversation. `agent_spawn` and `agent_assign` without a `brief`, or without
`doneMeans` on the call or on the task, start nothing and answer
`incomplete_brief` with `missing` and `advice`. Tyller puts in front of the
task that this is a worker under the Coordinator of the Space, its task number,
title and name, the other workers that run at that moment, how to report done,
progress, a question or a failure, and what to do after that. It also names the
folder, the branch and its first commit, which run of the task this is with the
last report, and whether the worker goes on in its earlier conversation.

A worker that lost its context calls `task_list`: it gets only its own task,
with the whole brief. A worker cannot start workers. It asks the coordinator
with a question that names the parts.

### Proposal flow and human review

`agent_spawn`, `agent_assign`, and the old `task_create` form never launch a PTY
directly. They register a proposal keyed by `requestId` (scoped to pane and
activation epoch) and return:

```json
{ "proposalId": "<id>", "status": "pending_review" }
```

The MCP server and the CLI add `next` to an answer, one short text that says
what the agent has to do, with the tool or command names of the way it uses.
It comes with a proposal, `agent_wait`, `task_complete` while other work is
left, a delivered `task_send` or `task_artifact`, and a worker's `question`
report.

The new `task_create` form (`title`, optional `note`, `requestId`, without
`name` or `brief`) keeps the task list and returns the task directly:

```json
{ "task": 7, "revision": 1, "status": "planned" }
```

`task_update` returns the same shape with the new revision and status, so the
next update needs no list. The same `requestId` returns the same task for
`task_create`; an update that changes nothing writes nothing. The task list
holds at most 200 open tasks (`queue_full`: close tasks first) and keeps closed
ones until a person clears them. A pane may make 30 creates and updates a minute
(`rate_limited`).
`task_list` returns `{ "tasks": [ ... ] }` with the open tasks and the 10 newest
closed tasks. A list that does not fit one answer comes in pages in the order of
the task numbers: while an answer has `nextAfter`, call again with it as `after`.

- Proposals live for 24 hours, or 10 minutes once a person has opened the review,
  and end with their coordinator. The queue holds at most 16 entries; a
  reused `requestId` with different arguments (including a different title)
  returns `request_conflict`, while an identical retry is idempotent
  (`pending_review` or `claimed`). A declined proposal answers `declined` for
  that `requestId`. Once a
  proposal is gone the host forgets its `requestId`, claimed ones
  included, so the same call then makes a new proposal, which again needs approval.
- The question with Approve and Decline is at the bottom of the window or `/app`
  page, whichever Space it shows; for another Space it names that Space.
- A human also sees the proposal under "Coordinator proposals" in `WorkerPanel`,
  loads one or more into the draft, then reviews and launches them via the
  normal Reserve → Approve flow. The model is shown before approval and is part
  of what is approved. A coordinator cannot approve its own request.
- Loading uses the human-only action `claimProposals { ids }` with 1 to 4
  distinct ids. It returns `members` in the requested order and is all or
  nothing: if one id is expired or already claimed, none is taken.
- A Space runs at most 4 workers, over all agents together.
- A worker opens as a sub tab of its agent's main tab: two `opencode` workers
  share the main tab "OpenCode", a `codex` worker gets "Codex". A custom command
  has a main tab of its own, under its name. The coordinator is alone in its main
  tab, also when it runs the same agent. Opening a worker brings nothing to the
  front, and `name` names the sub tab. The main tab goes with its last tab; the
  next worker of that agent then gets a new one at the end of the strip.
- The tab of a worker that a coordinator started closes by itself once its task
  is done or canceled, two quiet minutes later, on every device. The report, its
  files and the messages stay with the task. The tab stays while another task of
  that worker, a part of its task or the task it is a part of is open, while
  more work for it waits, when a person opened it, took it over, split it or
  typed there after the last report, when the worker never reported and still
  runs, when the tasks could not be saved, and when it is the last tab of the
  Space. A worker that only reported, failed or was stopped by the coordinator
  keeps its tab while its task is open. When a person stops a worker that has
  reported, its tab closes at once. After a restart of Tyller the same rule
  goes on, with two new quiet minutes; typing in the tab still keeps it.
- `agent_assign`/`task_create` target an existing worker and create a follow-up
  run in that worker's tab, under its name; with "Ask first" they require human
  review before launch. The run takes the old one's place, so it also works with 4 workers
  open. Their result has `delivery`, `name`, `sameTab` and `conversation`, and
  `conversationReason` when a new conversation is started. See
  [Continuing a conversation](#continuing-a-conversation) for when it gets a tab
  of its own.
- `agent_stop` returns `{ "status": "pending_confirmation", "id": "<id>" }`;
  a human allows or denies it in `StopRequests` (`DecideStop`). Confirmed stops
  affect only the exact PTY generation; the request expires after 60 seconds.
- `task_complete` succeeds only when the worker has reported, the supplied
  `revision` matches the current task revision (`u32`), and the run is not
  already complete.

### A free worker first

A worker is free (`free: true`) when it reported `done` or is complete, its
process still runs, and no person took it over or types in its terminal. One
that failed or asks something is not free.

`agent_spawn` looks for a free worker of this coordinator with the same agent,
model, Space, folder and activation. When there is one, nothing is started, no
task is made, and the answer names it (the one used last, if several):

```json
{ "status": "worker_free", "name": "backend", "advice": "No new worker was started: ..." }
```

Give it the work with `agent_assign`. When a second worker is really wanted,
because parts must run at the same time or need a clean start, repeat the call
with `newWorker: true` (`--new-worker`). A worker that already has a next task
waiting does not count. It does not matter who started the worker before.
After a restart of Tyller there is no free worker.

### Replacing the worker of a task

Only the Coordinator of the Space chat can do this, when the owner asks for it
there. It is not part of the public operations: `switch` is refused on a call
from a terminal. The host saves the request beside the runs of the Space, ends
the old worker at a safe point, and starts the new one with `newWorker` on the
same task only once the old process group is gone.

A safe point is a final report, the end of a turn that the hooks of the agent
report, a prompt that nobody has pasted yet, or the end of the process. Silence
is none: after two quiet minutes the Coordinator is told to ask the owner. A
process that ignores the stop blocks every other start on that task. With Ask
first nothing is stopped, because the owner approves each worker.

### Continuing a conversation

A follow-up from `agent_assign` or `task_create` continues the worker's old
agent conversation when that is possible, and starts a new one otherwise. The
caller cannot choose. `conversation` in the result is `continues` or `new` as it
stands now; the review decides, and shows the person which one it is. If it
changes after the review, the approval is refused with `stale_context`.
With `new`, `conversationReason` says why in words: the agent or its command
cannot continue, its session is not known, the old worker is still busy, a
person typed in its tab, it ran in another folder, or the session is open in
another tab. The `next` hint
repeats it, because the brief must then carry everything the worker needs.

It continues only when all of this holds:

- The agent is `claude`, `codex`, `opencode`, `antigravity`, `pi`, `openclaude`,
  `commandcode`, or a custom
  agent whose command starts one of their programs directly, with options Tyller
  knows are safe to combine with resuming. Any other agent starts anew, also `kilo`: it does not
  send a new task when it opens an old session.
- The agent's hooks reported one session in the worker's own terminal, and it
  never changed. Without hooks a follow-up is always a new conversation. Tyller
  turns the hooks of `opencode`, `openclaude`, `commandcode` and `kilo` on when it starts
  them as a worker or coordinator; for the others a person enables them.
- The worker has reported or is complete, or its process has exited.
- No person typed in its terminal after its last report, unless that prompt was
  sent and answered. A click or scrolling does not count.
- Nobody took the worker over, no other pane holds the session, and the Space
  root, the coordinator and the activation are the same.

The follow-up runs in the old worker's tab: same place, same name, and no tab
comes or goes. That also holds when it starts a new conversation. It gets a tab
of its own in the same main tab, named `<name>-next`, and the old one is left
alone, when the old
worker is still busy, a person took it over or typed there after its report, or
another next task already waits for it. A tab a person closed is not reopened.

Approving a follow-up ends the old worker's process first and waits up to 5
seconds. If it does not end, nothing is started for that task and the next
follow-up is a new conversation. A worker can get one task after the other this
way, but one session is continued by one follow-up only. The session id is never
shown to a caller.

Freebuff is started like any other agent: Tyller opens it and types the whole
brief in once, as its first prompt. It has no session to continue, so its next
task ends the old process and starts a new one with a new brief.

A worker whose prompt the person pastes (its agent is set to "By hand", or its
start screen did not take the text) answers `agent_spawn` and `agent_assign`
with `status: "waiting_paste"`, the whole `prompt` and `advice`. Assigning the same
task again before the paste replaces that prompt and starts nothing. The task card
has the prompt with a copy button, and `Mark as reported` in its More menu for a worker that never
reports by itself.

A start that failed answers `status: "failed"` with its `task` and says why in
`advice`. The task stays open: `agent_spawn` with the same `task`, also with the same
`requestId` and a corrected body, or `agent_assign` with the name of that worker
starts it again. A Space that is a folder inside a Git repository needs
`placement: "shared"`. Outside Git an automatic start uses the Space folder by itself.

`agent_spawn` with the name of an open worker starts no second one. A free worker of
the same agent takes the work in its own tab, also with `newWorker`. Any other answers
`name_in_use` with the reason, and no task fails.

After a worker's process has exited, its coordinator can still name it in
`agent_assign` and `task_create`, but in no other operation. The host keeps the
last 8 such workers until orchestration is turned off, the coordinator changes,
Tyller restarts, or a new worker takes the name.

### Example: two Opus workers, one backend and one tests

The parts run at the same time, so the coordinator calls `agent_spawn` once per
worker:

```json
{ "name": "backend", "provider": "claude", "model": "opus", "brief": "Implement the endpoint.", "requestId": "backend-1" }
{ "name": "tests", "provider": "claude", "model": "opus", "brief": "Write tests for the endpoint.", "requestId": "tests-1" }
```

Both wait in `WorkerPanel`, where a person can load them together and approve
them as one group.

## CLI equivalents

Run inside the target terminal pane so the `TYLLER_CONTROL_*` variables are
present. A bound coordinator that has no MCP client can use these commands for
the same operations; the same capabilities and human approvals apply. Agent
and task commands print one JSON line, `{"ok":true,"result":{...}}`;
the others do with `--json`. A refusal is one JSON line on standard error,
`{"ok":false,"error":{"code":"...","message":"..."}}`, with a non-zero exit status.
A usage refusal of an agent or task command names every wrong or missing option at
once and ends with the exact form of the command. `tyller help <command>`, or
`--help` on any command, prints its form.

```sh
tyller context
tyller terminals
tyller selection
tyller notify "<text>"
tyller layout split <tab-id> | focus <tab-id> | resize <percent> | restore
tyller open-file <file> [--line <n>] [--focus]
tyller preview <file> [--mode preview|split] [--beside] [--focus]
tyller diff <file> [--staged] [--focus]
tyller diagnostics <file> [--offset <n> --revision <n>]
tyller agent list
tyller agent status --tab <name>
tyller agent spawn --tab <name> [--title "<title>"] --provider <agent> [--model <model>] [--task <n>] [--new-worker] --brief "<text>" --request-id <id>
tyller agent assign --tab <name> [--title "<title>"] [--task <n>] --brief "<text>" --request-id <id>
tyller task create --title "<title>" [--note "<note>"] --request-id <id>
tyller task create --tab <name> [--title "<title>"] --brief "<text>" --request-id <id>
tyller task update --task <n> --revision <n> [--status planned|in_progress|waiting|needs_you|done|canceled] [--note "<note>"] [--title "<title>"]
tyller task list
tyller agent stop --tab <name> --request-id <id>
tyller task send --id <run-id> --message "<text>" --request-id <id>
tyller task artifact --id <run-id> --message "<text>" --request-id <id> --artifact <file>
tyller task inbox
tyller task report --message "<text>" [--artifact <file>] [--state progress|question|done|failed] [--verified "<how checked>"] [--files "<changed files, or none>"] [--unchecked "<what was not checked>"]
tyller task complete --tab <name> --revision <n>
tyller agent wait [--since <cursor>] [--seconds 1..600]
```

Flags map to the same camelCase API fields (`--tab` → `name`,
`--request-id` → `requestId`, `--title` → `title`, `--state` → `state`, etc.).
`--new-worker` is the only one without a value (`newWorker: true`).
`tyller agent wait` is also the MCP tool `agent_wait` for coordinators. It calls
`agent_list` and, when the host offers it, `task_list` once per round every 2
seconds until the cursor (name, revision, report, complete and the set of runs,
plus `[id, personRevision]` for tasks a person touched) differs from `--since`,
or the time is over. Without `--since` it answers at once with `changed` true
when a worker already reported, is complete or ended (a complete worker does
not count while another one runs or waits for approval), and it always includes
all current agents and tasks, also when `changed` is false. With `--since` it
prints `{ changed, cursor }` when nothing changed, and otherwise the changed
agents and tasks, including the tasks of returned runs with their current
revision and a departed run as `{runId, name, status: "gone"}` taken from the
cursor. A host without `task_list` answers `unsupported` and counts as no
tasks. A cursor from before tasks joined the wait, or holding untouched tasks,
is still accepted. A refused `agent_list` ends it with that error.
The CLI accepts 1 to 600 seconds (default 50); the MCP tool accepts 1 to 50
(seconds defaults to 50) and ends at once when cancelled or when its pipe closes.
When `team.mcp` is on and a coordinator is bound, each worker brief ends with
the fixed line that names `tyller task report` and `tyller task inbox`. `agent spawn` needs
`--provider`, with the same errors as MCP. Unknown or duplicate flags are usage
errors. The CLI offers no approve, launch, takeover, settings, or coordinator
binding commands.

## MCP protocol details

- Transport: newline-delimited JSON-RPC 2.0 on stdio. Maximum line size is
  65536 bytes; oversized lines get JSON-RPC error `-32600` (for input) or
  `-32603` (for responses).
- `initialize` returns `protocolVersion: "2025-06-18"`,
  `capabilities: { tools: { listChanged: false } }`, and
  `serverInfo: { name: "tyller", version: <crate version> }`. It may only be
  called once; other requests require the `notifications/initialized`
  notification first or fail with `-32002`.
- Methods: `initialize`, `notifications/initialized`, `ping`, `tools/list`,
  `tools/call`. Unknown methods return `-32601`; malformed JSON `-32700`;
  invalid request `-32600`; invalid params `-32602`.
- `tools/call` returns MCP content on success:
  `{ "content": [{"type":"text","text":"<result JSON>"}], "isError": false }`.
  Host failures are returned as tool results with `isError: true` and text
  `"<code>: <message>"` (for example `permission_denied: ...` or
  `no_context: ...`), not JSON-RPC errors. Param validation errors and
  unsupported/out-of-scope tools are JSON-RPC `-32602` errors.
- Calls run one at a time and the next request waits for a started call to
  finish. `notifications/cancelled` ends a running `agent_wait` at once, with
  no response for that id; a closed stdin ends it at once as well. Other calls
  finish and answer before a cancellation is read. A host that does not answer
  ends a call with `timeout` after 7 seconds.
- Relative file paths in `open_file`, `show_preview`, `show_diff`, and
  `get_diagnostics` are resolved to absolute paths before forwarding; other tools reject extra
  fields.

## Limitations

- **Local PTY required.** The MCP client runs inside the authorized host terminal. Browser sessions use the scoped relay for human controls. SSH and private terminals get no tools.
- **Human approvals.** With "Always allow", worker launch, follow-up runs and stops
  never wait for a human, whoever started the worker before, and what waits when it is
  chosen starts then, or as soon as one of the 4 places is free. With "Ask first" they wait, except for what the owner allowed for the
  session or for clean worktrees, and the card says why it asks; proposals expire after 24 hours, an opened review after 10 minutes, stop requests after 60
  seconds, and each queue caps at 16 per coordinator. A coordinator cannot approve its own request or change this choice.
- **Capability-filtered surface.** In addition to the workspace tools, a worker sees only
  `task_report`, `task_inbox` and `task_list`, and for parts of its own task the tools
  under [Parts](#parts-of-a-workers-task); a coordinator sees the other agent and task tools.
  Missing tools are `unsupported`, not permission prompts. Duplicate worker
  names return `ambiguous_name`; unknown names `not_found`.
- **No shell/PTY control.** The MCP surface never offers shell execution,
  keystroke injection, PTY writes, or generic file writes; only the
  workspace and orchestration tools above are exposed.
- **Settings revision coupling.** Saving the coordinator settings cancels every
  reservation and approval made under the older revision, and every proposal with a role of
  that revision. Another proposal takes nothing from these settings and keeps waiting. The coordinator stays
  bound and its running workers stay visible. Turning off MCP or orchestration still blocks all
  orchestration operations.
- Keep secrets out of briefs and reports: briefs may appear in process arguments, and reports are visible to authorized panel users.
