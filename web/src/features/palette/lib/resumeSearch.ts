// Pure core of the resume palette: joins Active sessions (from the agent
// sidebars), detached host shells, and provider history into one searchable
// set. History rows only carry validated provider identities; nothing here
// builds shell text.

import type { AgentEntity_Serialize, Tab_Serialize } from "@/core/commands";
import { displayAgent } from "@/features/agents";
import { workspaceAgents } from "@/features/sidebar/WorkspaceAgents";
import {
  type DetachedShell,
  detachedShellKey,
  isReattachableDetachedShell,
} from "@/features/terminal/lib/host";
import type { RemoteTab } from "@/web/tabs";

export const HISTORY_LIMIT = 10;
const MAX_SESSION_ID = 256;
const SESSION_ID = /^[A-Za-z0-9._:-]+$/;

/** Providers agent_resume.rs can resume by id (agent_resume::resume_argv). */
const RESUME_AGENTS = new Set([
  "claude",
  "codex",
  "gemini",
  "pi",
  "opencode",
  "grok",
  "openclaude",
  "commandcode",
  "kilo",
]);

export type ResumeHistoryEntry = {
  agent: string;
  sessionId: string;
  title?: string | null;
  cwd?: string | null;
  private?: boolean;
};

export type ActiveResumeRow = {
  key: string;
  tabId: number;
  leafId?: number;
  title: string;
  name: string;
  status: string;
  /** Live provider identity when the agent entity carries one. */
  sessionKey?: string;
};

export type ResumeRow =
  | { kind: "active"; key: string; row: ActiveResumeRow }
  | { kind: "detached"; key: string; shell: DetachedShell }
  | { kind: "history"; key: string; entry: ResumeHistoryEntry };

export type ResumeGroups = {
  active: ActiveResumeRow[];
  detached: DetachedShell[];
  history: ResumeHistoryEntry[];
};

export function resumableAgent(agent: string): string | null {
  const key = agent.trim().toLowerCase();
  return RESUME_AGENTS.has(key) ? key : null;
}

export function resumableAgentName(agent: string): string {
  return displayAgent(resumableAgent(agent) ?? agent);
}

/** Mirrors agent_resume::valid_session_id; ids are never typed as shell text. */
export function validResumeSessionId(sessionId: string): boolean {
  return (
    sessionId.length > 0 &&
    sessionId.length <= MAX_SESSION_ID &&
    !sessionId.startsWith("-") &&
    SESSION_ID.test(sessionId)
  );
}

export function isResumableHistory(entry: ResumeHistoryEntry): boolean {
  return (
    !entry.private &&
    resumableAgent(entry.agent) !== null &&
    validResumeSessionId(entry.sessionId)
  );
}

export function historyKey(entry: ResumeHistoryEntry): string {
  return `${entry.agent}:${entry.sessionId}`;
}

export function activeSessionKey(
  agent: string,
  sessionId: string,
): string | null {
  const provider = resumableAgent(agent);
  if (!provider || !validResumeSessionId(sessionId)) return null;
  return `${provider}:${sessionId}`;
}

/**
 * Live sessions shown in the sidebar, with the provider identity of native
 * agent panes attached so history rows never offer a duplicate resume.
 */
export function activeResumeRows(
  spaceId: string,
  tabs: readonly Tab_Serialize[],
  entities: Record<string, AgentEntity_Serialize> | undefined,
  remoteTabs: readonly RemoteTab[] | undefined,
): ActiveResumeRow[] {
  const sessions = new Map<string, string>();
  for (const entity of Object.values(entities ?? {})) {
    const agent = entity.session?.agent;
    const sessionId = entity.session?.sessionId;
    if (entity.tabId == null || !agent || !sessionId) continue;
    const key = activeSessionKey(agent, sessionId);
    if (key) sessions.set(`${entity.tabId}:${entity.leafId ?? -1}`, key);
  }
  const seen = new Set<string>();
  const rows: ActiveResumeRow[] = [];
  for (const row of workspaceAgents(spaceId, tabs, entities, remoteTabs)) {
    const key = `active:${row.tabId}:${row.leafId ?? -1}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const sessionKey = sessions.get(`${row.tabId}:${row.leafId ?? -1}`);
    rows.push({ ...row, key, ...(sessionKey ? { sessionKey } : {}) });
  }
  return rows;
}

export function liveSessionKeys(rows: readonly ActiveResumeRow[]): Set<string> {
  return new Set(
    rows.flatMap((row) => (row.sessionKey ? [row.sessionKey] : [])),
  );
}

function matches(
  query: string,
  fields: readonly (string | number | null | undefined)[],
): boolean {
  if (!query) return true;
  return fields.some((field) =>
    String(field ?? "")
      .toLowerCase()
      .includes(query),
  );
}

export function resumeGroups(
  rawQuery: string,
  input: {
    spaceId: string;
    tabs: readonly Tab_Serialize[];
    entities?: Record<string, AgentEntity_Serialize>;
    remoteTabs?: readonly RemoteTab[];
    detached: readonly DetachedShell[];
    history: readonly ResumeHistoryEntry[];
    reattached?: ReadonlySet<string>;
  },
): ResumeGroups {
  const query = rawQuery.trim().toLowerCase();
  const allActive = activeResumeRows(
    input.spaceId,
    input.tabs,
    input.entities,
    input.remoteTabs,
  );
  const active = allActive.filter((row) =>
    matches(query, [
      row.name,
      row.title,
      row.status,
      row.tabId,
      row.sessionKey,
    ]),
  );
  const reattached = input.reattached ?? new Set<string>();
  const detached = input.detached.filter(
    (shell) =>
      isReattachableDetachedShell(shell) &&
      !reattached.has(detachedShellKey(shell)) &&
      matches(query, [shell.title, shell.cwd, shell.agent, shell.id]),
  );
  const live = liveSessionKeys(allActive);
  const seen = new Set<string>();
  const history: ResumeHistoryEntry[] = [];
  for (const entry of input.history) {
    if (!isResumableHistory(entry)) continue;
    const provider = resumableAgent(entry.agent);
    const key = `${provider}:${entry.sessionId}`;
    if (seen.has(key) || (provider && live.has(key))) continue;
    if (
      !matches(query, [
        resumableAgentName(entry.agent),
        entry.title,
        entry.cwd,
        entry.agent,
        entry.sessionId,
      ])
    )
      continue;
    seen.add(key);
    history.push({
      ...entry,
      agent: provider ?? entry.agent,
    });
    if (history.length === HISTORY_LIMIT) break;
  }
  return { active, detached, history };
}

export function flattenGroups(groups: ResumeGroups): ResumeRow[] {
  return [
    ...groups.active.map(
      (row): ResumeRow => ({ kind: "active", key: row.key, row }),
    ),
    ...groups.detached.map(
      (shell): ResumeRow => ({
        kind: "detached",
        key: `detached:${detachedShellKey(shell)}`,
        shell,
      }),
    ),
    ...groups.history.map(
      (entry): ResumeRow => ({
        kind: "history",
        key: `history:${historyKey(entry)}`,
        entry,
      }),
    ),
  ];
}

/** Restored terminal leaves are the history source. Never spawn a duplicate tab. */
export function savedSessions(tabs: readonly Tab_Serialize[]) {
  const history: (ResumeHistoryEntry & { tabId: number; leafId: number })[] =
    [];
  const live = new Set<string>();
  for (const tab of tabs) {
    if (tab.kind !== "terminal" || tab.private) continue;
    const nodes = [tab.tree];
    while (nodes.length) {
      const node = nodes.pop();
      if (!node) continue;
      if (node.kind === "split") {
        nodes.push(...node.children);
        continue;
      }
      if (!node.session || !isResumableHistory(node.session)) continue;
      const key = historyKey(node.session);
      if (!tab.cold || node.ptyId != null) {
        live.add(key);
        continue;
      }
      history.push({
        ...node.session,
        title: tab.title,
        tabId: tab.id,
        leafId: node.id,
      });
    }
  }
  return history.filter((entry) => !live.has(historyKey(entry)));
}
