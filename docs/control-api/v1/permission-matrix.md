# Who may do what

Permissions come from the authenticated channel, never from a payload.

## Programs in a terminal

The host decides from the pane and its process; see
[contract.md](contract.md#operations) for the operations of each group.

| Caller | Workspace | Coordinator | Worker |
|---|---|---|---|
| Terminal in a local Space | yes | no | no |
| Coordinator terminal, orchestration and MCP ON | yes | yes | no |
| Running worker, orchestration and MCP ON | yes | no | yes |
| Private terminal, or a remote Space | no | no | no |

While "Sub-worker levels" of the Space allows it, a worker also has some
coordinator operations, for parts of its own task only.

A worker that was marked complete, or that a person took over, has no worker
operations. A coordinator only sees workers launched while it was bound.

## People

These actions exist only in the panels, never as a tool or a command. The
desktop window that shows the Space has all of them. A paired browser with full
access (app, tabs and input) has `view`, `manage`, `assign`, `approve`,
`takeover` and `stop` in every Space assigned to it, without a separate grant.
`cliDecisions`, `usageRead` and `usageQuota` always need a grant for that device
and Space. A browser with less access needs a grant for each action; access to
the app alone gives none.

A choice saved on the desktop for a device and Space replaces the automatic
permissions, also when it switches everything off. The automatic permissions end
at once when the device loses the Space, app, tabs or input. A saved choice
becomes all off when the device loses the Space or app, and stays off when the
device gets them back, until the desktop changes it.

| Grant | Allows |
|---|---|
| `view` | See the workers. Every worker action below needs it too. |
| `manage` | Turn orchestration ON or OFF, change the coordinator settings, bind the coordinator. |
| `assign` | Prepare workers and send them messages. |
| `approve` | Approve a launch. Loading coordinator proposals needs `assign` and `approve`. |
| `takeover` | Take control of a worker. |
| `stop` | Stop a worker and answer a stop request. |
| `cliDecisions` | Answer permission questions of agent CLIs. |
| `usageRead`, `usageQuota` | See usage; also see quotas and the names of added agent accounts. Changing those accounts also needs the right to type in terminals. |

Turning orchestration OFF or ON cancels waiting proposals and approvals.
Running workers keep running.
