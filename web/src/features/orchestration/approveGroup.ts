import { errorMessage } from "@/core/errorMessage";
import type { Member, WorkerRequest, WorkerResult } from "./WorkerPanel";

type Scope = {
  spaceId: string;
  activationEpoch: number;
  bootId: string;
};

export type ApproveOutcome =
  | {
      outcome: "approved";
      result: WorkerResult;
      requestId: string;
      approvalId: string;
    }
  | {
      outcome: "changed";
      result: WorkerResult;
      members: Member[];
      requestId: string;
      approvalId: string;
    }
  | {
      outcome: "stale";
      requestId: string;
      approvalId?: string;
      claimed?: Member[];
    }
  | {
      outcome: "stale_context";
      requestId: string;
    };

/** As MAX_ACTIVE_WORKERS_PER_SPACE of the host. */
export const MAX_WORKERS = 4;
export function approvalLabel(count: number, chat?: boolean) {
  if (!chat) return `Approve ${count}`;
  return count === 1 ? "Start worker" : `Start ${count} workers`;
}
export const ALLOW_AT_ONCE = MAX_WORKERS;
export const ALLOW_TOTAL = 10;

export const GENERAL_ERROR = "That did not work. Try again.";
const ERROR_TEXT: Record<string, string> = {
  no_context: "This terminal is not connected right now. Try again.",
  unsupported:
    "This version of Tyller cannot do that yet. Update and try again.",
  invalid_params: "That request could not be sent. Try again.",
  invalid_parent: "Choose an open task as the parent for this step.",
  not_your_part:
    "This worker cannot manage that part. Check which worker started it.",
  permission_denied: "You do not have permission to do that here.",
  terminal_input_required:
    "This device needs permission to type in terminals to use Full access.",
  stale_context: "This task changed meanwhile. Choose again.",
  not_found: "That task or worker is no longer there. Check the list again.",
  ambiguous_name: "Two workers share that name. Rename one first.",
  too_large: "The result is too large to show here.",
  unknown_role:
    "This task uses a role from an older version that is gone. Start a new task instead.",
  unknown_agent: "That agent is not set up. Check the agent settings.",
  provider_mismatch: "That agent does not match the role.",
  model_not_allowed: "That model is not allowed for this agent.",
  model_unsupported: "This agent does not accept that model.",
  unsupported_command:
    "Tyller cannot start that command. Change it in Settings > CLI Agents.",
  provider_command:
    "That agent has no usable command. Check Settings > CLI Agents.",
  queue_full: "Too many open tasks or requests. Close some tasks first.",
  rate_limited: "Too many changes in a minute. Wait a moment and try again.",
  request_conflict:
    "That request was already used for something else. Try again.",
  worker_still_running:
    "The previous worker is still running. Stop it or wait for it to exit, then try again.",
  shared_required:
    "This folder has no Git checkout. Use shared placement to edit the same files.",
  task_busy: "Choose a separate task for each worker.",
  detached_head:
    "HEAD is detached. Specify a target branch or switch to a branch before retrying.",
  task_closed: "This task was closed by a person. Reopen it first.",
  worker_running:
    "A worker is still running on this task. Stop the worker first.",
  note_required: "Write a note before choosing Needs you.",
  owner_answer_pending:
    "Open the task and answer the remaining questions first.",
  frontend_not_ready: "Tyller is still loading. Try again in a moment.",
  frontend_unavailable: "Tyller is not reachable right now. Try again.",
  frontend_error: "Tyller could not show that. Try again.",
  frontend_timeout:
    "Tyller did not answer in time. Check the list, then try again.",
  timeout: "Tyller did not answer in time. Check the list, then try again.",
  unknown: "Tyller did not answer in time. Check the list, then try again.",
  server_busy: "Tyller is busy right now. Try again in a moment.",
  busy: "Tyller is busy right now. Try again in a moment.",
  server_unavailable: "Tyller is starting. Try again in a moment.",
  launch_failed:
    "The task did not start. Open the task in Agents and try again.",
  question_pending:
    "Read the answer in the worker inbox before reporting again.",
  approval_in_flight: "A start is already waiting for an answer.",
  partial_approval:
    "Some workers started before it failed. Check the worker list.",
  orchestration_disabled: "Agents are off for this Space. Turn them on first.",
  coordinator_running: "A previous session is still active in this Space.",
  "ineligible terminal": "This terminal does not support that action.",
  prompt_too_large: "The text is too long to send. Shorten it and try again.",
  team_revision: "The team settings changed meanwhile. Reload and try again.",
  revision_overflow: "This task changed too often. Start a new one.",
  invalid_request: "That request was not understood. Try again.",
  spawn_not_recorded:
    "The start was not recorded. Check the worker list and try again.",
  forbidden: "You do not have permission to do that here.",
  stale_revision: "Something else changed first. Try again.",
  confirmation_required: "Confirm this first, then try again.",
  unassigned:
    "This device has no Spaces. Allow one in Settings on the computer running Tyller.",
  unauthenticated: "This device is not paired. Pair it again.",
  grant_changed: "What this device may do has changed. Reload the page.",
  session_superseded: "Another page took over this one. Reload the page.",
  stream_expired: "The connection was lost. Try again in a moment.",
  poll_replaced: "The connection was lost. Try again in a moment.",
  invalid_topic: "That request was not understood. Try again.",
  "permission denied": "You do not have permission to do that here.",
  "missing home": "The host could not find its home folder.",
  "not granted": "This device may not use this Space.",
  "manage permission required":
    "This device may not change the team here. Allow it in Settings on the computer running Tyller.",
  "assign and approve required":
    "This device may not start workers here. Allow it in Settings on the computer running Tyller.",
  approval_denied: "This start was declined. Review the workers again.",
  approval_expired: "This review expired. Review the workers again.",
  expired: "This request expired. Check the list again.",
  "already claimed":
    "Someone else is already answering this. Check the list again.",
  conflict:
    "Something else changed first, or a worker already has that name. Check the worker list, then try again.",
  limit_reached:
    "Four workers are already open in this Space. A finished worker counts until you stop it or close its tab. End one, then try again.",
  cancelled: "This start was canceled. Review the workers again.",
  invalid_input:
    "That title or note is empty, too long or has characters that are not allowed.",
  "invalid brief":
    "The task text is empty, too long, or has characters that are not allowed.",
  "Missing task": "Write a task for each worker first.",
  "missing member": "This review no longer fits. Review the workers again.",
  "Too many workers": "You can start one to four workers at a time.",
  "expected one to four workers":
    "You can start one to four workers at a time.",
  "invalid or duplicate tab name":
    "Each worker needs its own short name. Change the names and try again.",
  "invalid worker name": "That worker name is not allowed. Choose another.",
  "CLI unavailable":
    "This agent's program was not found on the computer running Tyller. Install it, or check Settings > CLI Agents.",
  "missing program":
    "This agent has no program to start. Check Settings > CLI Agents.",
  "MCP disabled":
    "Agent commands are off in this Space. Turn on Agent Orchestration in Settings.",
  "not a terminal": "That tab is not a terminal.",
  "worker exited": "This worker has already ended.",
  unavailable: "Tyller is not reachable right now. Try again.",
  "PTY state is unavailable": "Tyller could not open a terminal. Try again.",
  "worker registry unavailable":
    "The worker list is not available. Restart Tyller.",
  "workspace has not booted": "Tyller is still loading. Try again in a moment.",
  workspace_unavailable: "Tyller is still loading. Try again in a moment.",
  "unknown space": "This Space is no longer there.",
  "unknown workspace": "This Space is no longer there.",
  "wrong workspace window":
    "This Space is open in another window. Use it there.",
  "local workspace root required":
    "Agents need a Space with a folder on the computer running Tyller.",
  "worker requires a local workspace":
    "Agents need a Space with a folder on the computer running Tyller.",
  "worker requires an absolute workspace root":
    "Agents need a Space with a folder on the computer running Tyller.",
  "workspace root is not an absolute directory":
    "The folder of this Space was not found.",
  "Cannot access workspace": "The folder of this Space was not found.",
  "workspace root is no longer authorized":
    "The folder of this Space changed. Review the workers again.",
  "Cannot read skills directory":
    "The skills folder of this Space could not be read.",
  "Cannot open skill": "A skill file of this Space could not be read.",
  "Cannot read skill": "A skill file of this Space could not be read.",
  skill_not_utf8: "A skill file of this Space is not plain text.",
  skill_too_large: "A skill file of this Space is too large.",
  skills_too_large: "The skills of this Space are too large together.",
  "Cannot open team settings": "The team settings could not be read.",
  "Cannot read team settings": "The team settings could not be read.",
  "Invalid team settings": "The team settings file is damaged.",
  "Invalid team": "These team settings could not be saved.",
  "Cannot save team settings":
    "The team settings could not be saved. Check that the disk is not full.",
  "Team settings are too large":
    "The team settings are too large. Shorten the texts.",
  config_too_large: "The team settings are too large. Shorten the texts.",
  "revision overflow": "The team settings changed too often to save them.",
  invalid_config: "These team settings could not be saved.",
  text_too_large: "A text in the team settings is too long. Shorten it.",
  invalid_text:
    "A text in the team settings has characters that are not allowed.",
  too_many_roles: "There are too many roles. Remove one first.",
  too_many_skills: "There are too many skills. Remove one first.",
  too_many_models: "There are too many models. Remove one first.",
  invalid_provider: "That agent name is not allowed.",
  invalid_model: "That model name is not allowed.",
  invalid_role_id: "That role name is not allowed.",
  invalid_skill_id: "That skill name is not allowed.",
  duplicate_id: "Two roles or skills have the same name. Rename one.",
  unknown_skill:
    "This task uses a skill from an older version that is gone. Start a new task instead.",
  "No proposals returned":
    "Those workers no longer wait for an answer. Check the list again.",
  "No approval returned": "The review did not start. Try again.",
  "Failed to fetch": "Tyller is not reachable right now. Try again.",
  "Load failed": "Tyller is not reachable right now. Try again.",
  "NetworkError when attempting to fetch resource.":
    "Tyller is not reachable right now. Try again.",
};
for (const place of [
  "no worker tab",
  "missing worker tab",
  "worker tab is not in the target workspace",
  "worker leaf is missing from the staged tab",
  "worker leaf does not belong to the target workspace tab",
  "worker pane has a partial terminal target",
  "worker pane is already bound to a different terminal",
  "worker leaf is not writable",
])
  ERROR_TEXT[place] = "Tyller could not open a tab for the worker. Try again.";

/** A sentence the host wrote for a person, not a code or a system error. */
const isSentence = (text: string) =>
  /^[A-Z].*[.!?]$/s.test(text) && !/os error|::|[{}`]/.test(text);
const known = (text: string | undefined) =>
  text !== undefined && Object.hasOwn(ERROR_TEXT, text)
    ? ERROR_TEXT[text]
    : undefined;

/** Plain words for a failed decision, never a code or raw technical text. */
export function errorText(error: unknown): string {
  const message = errorMessage(error);
  // The host may put its code before the sentence.
  const [, prefix, rest] = /^([a-z][a-z0-9_]*): (.+)$/s.exec(message) ?? [];
  const sentence = [message, rest].find((text) => text && isSentence(text));
  const code =
    typeof error === "object" && error !== null
      ? (error as { code?: unknown }).code
      : undefined;
  return (
    known(message) ??
    sentence ??
    known(prefix) ??
    // A browser gets every refusal of the host as "forbidden".
    (typeof code === "string" && code !== "forbidden"
      ? known(code)
      : undefined) ??
    GENERAL_ERROR
  );
}

function isStaleContext(error: unknown) {
  if (errorMessage(error) === "stale_context") return true;
  return (
    typeof error === "object" &&
    error !== null &&
    (error as { code?: unknown }).code === "stale_context"
  );
}

/** getRandomValues also works on HTTP LAN clients without randomUUID. */
export const newRequestId = () =>
  Array.from(crypto.getRandomValues(new Uint8Array(16)), (n) =>
    n.toString(16).padStart(2, "0"),
  ).join("");

/** The keys of the host's Member, and nothing else, are sent back. */
export const SENT_KEYS = [
  "provider",
  "title",
  "model",
  "tabName",
  "brief",
  "role",
  "skills",
  "taskSkills",
  "origin",
  "retryOf",
  "task",
  "placement",
  "target",
  "phase",
] as const;

/** Host to panel only fields (command, conversation, previous, sameTab, tools) are never sent back. */
export const withoutShown = (member: Member): Member => {
  const sent: Record<string, unknown> = {};
  for (const key of SENT_KEYS) {
    const value = member[key];
    if (value !== undefined) sent[key] = value;
  }
  return sent as Member;
};

const REVIEW_FIELDS = [
  ...SENT_KEYS,
  "checkout",
  "command",
  "tools",
  "conversation",
  "sameTab",
  "previous",
] as const;

function fieldValue(member: Member, field: (typeof REVIEW_FIELDS)[number]) {
  const value = member[field];
  if (field === "skills" || field === "taskSkills")
    return Array.isArray(value) ? value : [];
  return value ?? null;
}

/** Whether the reserve reply is still the content that was shown. */
export function sameReview(shown: Member[], reserved: Member[]): boolean {
  if (shown.length !== reserved.length) return false;
  return shown.every((member, i) =>
    REVIEW_FIELDS.every(
      (field) =>
        JSON.stringify(fieldValue(member, field)) ===
        JSON.stringify(fieldValue(reserved[i], field)),
    ),
  );
}

type Args = {
  send: (request: WorkerRequest) => Promise<WorkerResult>;
  scope: Scope;
  ids: string[];
  shown: Member[];
  requestId: string;
  approvalId?: string;
  claimed?: Member[];
  allow: boolean;
  isCurrent: () => boolean;
  onDraft: (members: Member[]) => void;
  onAllow?: (result: WorkerResult) => void;
  onReserved?: (
    result: WorkerResult,
    requestId: string,
    approvalId: string,
  ) => void;
  withdraw: (requestId: string, approvalId: string) => void;
};

/**
 * claimProposals, reserve, compare against what was shown, approve.
 * A changed review is returned instead of approved; the slots stay reserved.
 */
export async function approveGroup(args: Args): Promise<ApproveOutcome> {
  const send = (request: { kind: string } & Record<string, unknown>) =>
    args.send({ ...args.scope, ...request } as WorkerRequest);
  if (args.approvalId) {
    const approved = await send({
      kind: "approve",
      members: args.shown.map(withoutShown),
      requestId: args.requestId,
      approvalId: args.approvalId,
    });
    return {
      outcome: "approved",
      result: approved,
      requestId: args.requestId,
      approvalId: args.approvalId,
    };
  }
  if (args.allow) {
    let result: WorkerResult;
    try {
      result = await send({
        kind: "allowSession",
        ids: args.ids,
        commands: args.shown.map((member) => member.command ?? ""),
        atOnce: ALLOW_AT_ONCE,
        total: ALLOW_TOTAL,
      });
    } catch (e) {
      if (isStaleContext(e))
        return { outcome: "stale_context", requestId: args.requestId };
      throw e;
    }
    args.onAllow?.(result);
  }
  let claimed = args.claimed;
  if (!claimed) {
    const result = await send({ kind: "claimProposals", ids: args.ids });
    const members = result.members?.map(withoutShown);
    if (!members?.length) throw new Error("No proposals returned");
    args.onDraft(members);
    if (!args.isCurrent())
      return {
        outcome: "stale",
        requestId: args.requestId,
        claimed: members,
      };
    claimed = members;
  }
  const reserved = await send({
    kind: "reserve",
    requestId: args.requestId,
    members: claimed,
  });
  const approvalId = reserved.approvalId;
  if (!approvalId) throw new Error("No approval returned");
  if (!args.isCurrent()) {
    args.withdraw(args.requestId, approvalId);
    return {
      outcome: "stale",
      requestId: args.requestId,
      approvalId,
      claimed,
    };
  }
  args.onReserved?.(reserved, args.requestId, approvalId);
  if (reserved.members && !sameReview(args.shown, reserved.members)) {
    return {
      outcome: "changed",
      result: reserved,
      members: reserved.members,
      requestId: args.requestId,
      approvalId,
    };
  }
  const members = reserved.members
    ? reserved.members.map(withoutShown)
    : claimed;
  const approved = await send({
    kind: "approve",
    members,
    requestId: args.requestId,
    approvalId,
  });
  return {
    outcome: "approved",
    result: approved,
    requestId: args.requestId,
    approvalId,
  };
}
