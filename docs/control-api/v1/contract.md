# Tyller public control API v1

What a program inside a Tyller terminal can ask the app to do. The same
operations are reachable through MCP (`tyller mcp`), the `tyller` command and the
Rust crate `tyller-sdk`. [mcp.md](mcp.md) describes each tool,
[permission-matrix.md](permission-matrix.md) who may use what, and
[fixtures/calls.json](fixtures/calls.json) holds one checked example per
operation.

The source of truth is `src-tauri/crates/tyller-control-protocol/src/public/`.

## Transport

One request per connection: a line of JSON, answered by a line of JSON. The
address comes from `TYLLER_CONTROL_ADDR`: a loopback TCP address, or the path of
a Unix socket for a terminal kept by the background host.

```json
{"protocol":1,"id":"42","token":"<TYLLER_CONTROL_TOKEN>","method":"public.call","params":{"op":"open_file","args":{"path":"/work/app/src/main.ts","line":12}},"caller":{"pane_id":7}}
{"protocol":1,"id":"42","ok":true,"result":{"tabId":9,"spaceId":"s1","path":"/work/app/src/main.ts","placement":"tab","focusRequested":false}}
{"protocol":1,"id":"42","ok":false,"error":{"code":"path_not_accessible","message":"Public operation rejected"}}
```

- `capabilities` returns `public_ops`, the operations this terminal may use now.
  An absent or empty list means none. `public.call` runs one of them.
- `id` is 1 to 128 safe ASCII characters.
- Arguments are camelCase and strict: an unknown field is `invalid_params`.
  Clients must ignore result fields they do not know.

## Identity

The host derives the caller from the token and the pane, then finds the
terminal's Space itself. A payload cannot name a Space, pane or window: such
fields are unknown and refused. There is no fallback to the active window. For
`public.call` the host checks window, Space, tab, root and activation epoch
again before it acts in the interface, and answers `stale_context` when one
changed.

Interface operations run on the one screen that holds the terminal's Space: a
desktop window or an `/app` page. If that page is disconnected the answer is
`frontend_unavailable`; if its document, device grant or Space changed during
the request it is `stale_context`, also when the action had already run. The
request never moves to another screen or device. A Space that Tyller gave back
to the desktop belongs to the desktop from the next request on.

Private terminals, remote Spaces and Spaces without a root get no operations.

## Operations

| Group | Operations | Offered to |
|---|---|---|
| Workspace | `get_context`, `get_selection`, `notify`, `list_terminals`, `manage_layout`, `show_diff`, `open_file`, `show_preview`, `get_diagnostics` | Any allowed terminal, also with orchestration OFF |
| Coordinator | `agent_list`, `agent_status`, `agent_spawn`, `agent_assign`, `agent_stop`, `task_create`, `task_update`, `task_list`, `task_send`, `task_artifact`, `task_complete` | The terminal a person bound as coordinator |
| Worker | `task_report`, `task_inbox`, `task_list` (its own task) | A running worker Tyller started |
| Worker, for parts of its own task | `agent_list`, `agent_status`, `agent_spawn`, `agent_assign`, `agent_stop`, `task_send`, `task_update` (close only), `task_complete` | The same worker while "Sub-worker levels" of the Space allows one more level, or while it has open parts |

Coordinator and worker calls may pass `title` on `agent_spawn`,
`agent_assign` and `task_create`, `task` on `agent_spawn` and `agent_assign`,
`newWorker` (true or false) on `agent_spawn`,
`note` on the new `task_create` form and `task_update`, and `state` on
`task_report`. The last two groups need orchestration and agent
commands ON for the Space. While a person has taken a worker over, it gets no worker
operations; messages sent to it before that are no longer delivered. No operation runs a shell command, types into a terminal, writes
a file or approves anything.

## Tasks

Tasks belong to the caller's Space only. `task_create` has two forms: the new
form `{title, note?, requestId}` (without `name` or `brief`) creates a task, and
the old form `{name, brief, requestId, title?}` stays a follow-up proposal. A
mix is `invalid_params`. `task_update` takes `{task, revision, status?, note?,
title?}` with at least one of `status`, `note` or `title`, and refuses an update
that changes nothing. The reply of both is `{task, revision, status}`, and the
same `requestId` returns the same task for `task_create`. A stale revision
answers `stale_context` with the current task as `{task, revision, status}` in
the error text, so the agent needs no extra list call. `task_list` takes an
optional `after` and answers `{tasks: [{id, title, status, stored, note, setBy,
revision, personRevision, runs, reason, createdAt, updatedAt}]}`: open tasks and
the 10 newest closed ones, with `reason` (`approval`, `question`, `stop` or
`brief`) only while a shown `needs_you` is derived, and `proposed: true` while a
proposal for the task waits for the person. A run in `agent_list` has
`reportState` (`question`, `done` or `failed`) after such a report,
`lastOutputAt` (Unix milliseconds) once its terminal printed, and `quiet: true`
while a Freebuff worker prints nothing for long; both leave `status` alone and
never wake `agent_wait`. A worker that split its task, ended its turn without a
result and could not be woken has `status: "idle"`, which does end `agent_wait`.
`free: true` marks a finished worker that waits for its next task. `list_terminals` rows carry `agent: {name, state}` and
`lastOutputAt`, never contents. `agent_wait` polls
`agent_list` and `task_list` once per round. With `changed` false it returns
`{changed, cursor}` only, except that without `since` it always returns all
current agents and tasks and answers at once with `changed` true when a worker
already reported, is complete or ended. With `changed` true and `since` it
returns only the agents and tasks changed since `since`, the tasks whose `runs`
contain a returned run with their current revision, and a run that left the
list as `{runId, name, status: "gone"}` taken from the cursor. Its cursor holds
the runs and `[id, personRevision]` for tasks with `personRevision` above 0, so
a person's change wakes it and the coordinator's own does not; a cursor from
before tasks is still accepted. A host without `task_list` answers
`unsupported`, which counts as no tasks.

A `task_list` answer that does not fit one message is refused with
`list_too_large`, so a client never takes a part for the whole. Ask again with
`after: 0`: that gives the same tasks in the order of their number, as many as
fit, and `nextAfter` while there are more. Pass it as the next `after`. The CLI
and `agent_wait` do this and see the whole list; the MCP tool answers with the
first page.

## Limits

| What | Limit |
|---|---|
| Message in either direction | 65536 bytes with the newline |
| `path` | 4096 bytes, an existing file inside the Space root (links are resolved first) |
| `name`, `provider`, `model` | 64 bytes |
| `id`, `requestId` | 128 bytes |
| `brief` | 8192 bytes |
| `message` | 2048 bytes; 256 for `notify` |
| `verified`, `unchecked`, `files` | 1024 bytes each |
| `artifact` | 1024 bytes, a file in the Space root: relative to it or absolute, no `.` or `..` parts. An absolute path is kept as the relative one; the file of a `task_report` is at most 10 MiB |
| Integers | unsigned 32-bit; `line`, `column` and `tabId` start at 1; `percent` is 20 to 80 |
| `get_selection` | 8192 bytes of text; the person has about 4 seconds to answer |
| `get_diagnostics` page | 24 KiB; continue with `nextOffset` and `revision` |
| `task_inbox` | the newest 32 messages, at most about 24000 bytes per answer |
| `title`, `note` | 80 and 240 characters, one line, no control or direction characters |
| `task` | unsigned 32-bit task number, at least 1 |
| Tasks | 200 open per Space; closed tasks stay until a person clears them; 30 creates and updates a minute per pane |
| Proposals and stop requests | 16 of each waiting; 24 hours (an opened review 10 minutes) and 60 seconds |
| Workers per Space | 4 |
| Connections and waiting interface requests | 32 of each |
| Time | the interface has 5 s; the SDK allows 2 s to connect and 7 s to send or receive |

Only `brief` and the `message`, `verified`, `unchecked` and `files` of `task_report` may
contain newlines and tabs;
other control characters are refused everywhere except in paths, where only NUL
is.

## Error codes

An error has a `code` for programs and a `message` for people. Match on `code`.

| Code | Meaning |
|---|---|
| `no_context` | The terminal is private, remote, closed or not attached, or the `TYLLER_*` variables are missing. |
| `unauthorized` | The token is wrong or no longer valid for this pane. |
| `unsupported` | The operation does not exist, is not offered to this caller, or cannot show this file type. |
| `invalid_params` | A field is missing, unknown, too long or of the wrong type. |
| `permission_denied` | Refused by the person, the Space or the current state. Also every internal failure whose text could describe the host. |
| `stale_context` | The Space, tab, page, device grant, revision or worker changed. Read the state again; for `task_update` the message carries the current `{task, revision, status}`. |
| `path_not_accessible` | The path is not a file inside the Space root. |
| `not_a_repository`, `repo_unavailable`, `status_unavailable`, `no_changes` | `show_diff` has no repository, cannot read it, or the file has no such change. |
| `open_failed` | The tab could not be opened. |
| `not_found`, `ambiguous_name` | No such worker or file; for an attached file the message says that it must be in the workspace folder, the same for a missing file and one outside; two workers share the name. A worker that has exited is found only by `agent_assign` and `task_create`; without one of that name their message holds the `agent spawn` command that starts it. |
| `incomplete_brief`, `incomplete_report` | A worker request or a done report lacks a part. Nothing happened; the message names `missing` and says what to send. |
| `worker_only` | A worker tried to start or assign a worker while sub-workers are off. It asks the coordinator instead. |
| `level_limit` | The worker is on the last allowed level. It does the part itself. |
| `parts_open` | A worker reported done while parts of its task are open. Nothing was recorded; the message names them. |
| `already_reported` | A worker that has reported tried to start a part. |
| `not_your_part` | A worker named a task or a worker that is no part of its own task. |
| `close_only` | A worker may only close a part with `task_update`: `done` or `canceled`, with a note. |
| `no_coordinator` | The coordinator of this worker does not run now, so nothing can start or change. |
| `list_too_large` | The task list does not fit one message; read it with `after`. |
| `too_large` | The result file of a `task_report` is over 10 MiB. |
| `unknown_role`, `unknown_agent`, `provider_mismatch` | The agent is missing from the call, not configured or turned off; the message of `unknown_agent` lists the agents that are turned on. The other two come only from a follow-up of a worker that an older version started with a role, when that role is gone or names another agent. |
| `model_not_allowed`, `model_unsupported`, `unsupported_command` | The Space's model list, the agent or its command does not allow this launch. |
| `queue_full`, `rate_limited`, `request_conflict` | 16 requests or 200 open tasks are waiting (close tasks first); 30 task creates or updates in a minute; the `requestId` was used for other content. |
| `task_closed`, `worker_running` | The task was closed by a person and agents may not reopen it; or a worker is running on it. |
| `frontend_not_ready`, `frontend_unavailable`, `frontend_error` | The interface is still loading, gone (also a closed `/app` page), or failed. |
| `frontend_timeout`, `timeout`, `unknown` | No answer in time. The action may have happened. |
| `server_busy`, `busy`, `server_unavailable` | Too many requests, or the app is starting. |
| `duplicate_id`, `invalid_request`, `invalid_json`, `unsupported_protocol`, `message_too_large` | The request line itself is wrong. |
| `invalid_endpoint`, `io_error`, `invalid_response`, `serialization_error`, `request_failed` | From the client library: the connection or the answer is unusable. |

After `timeout`, `frontend_timeout`, `unknown` or `io_error`, read the state
before repeating an action. `agent_spawn`, `agent_assign`, `task_create`,
`agent_stop`, `task_send` and `task_artifact` take a `requestId`: repeating the
same call with the same id does not do it twice while the host remembers the id.
For `task_send` and `task_artifact`, an id reused with other content is
`permission_denied`.

## Clients

- **MCP:** [mcp.md](mcp.md).
- **CLI:** one JSON line, `{"ok":true,"result":...}`, always for agent and
  task commands and with `--json` for the others. The commands are in [mcp.md](mcp.md#cli-equivalents).
- **Rust:** `tyller_sdk::Client::connect()` reads the environment,
  `operations()` lists what is offered and `call(op, args)` runs it. See
  `src-tauri/crates/tyller-sdk/examples/open_file.rs`.
