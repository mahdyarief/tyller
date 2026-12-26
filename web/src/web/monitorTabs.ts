import type { RemoteTab } from "./tabs";

/** Decorative per-space accents (same palette the desktop uses). */
export const SPACE_COLORS = [
  "oklch(0.62 0.17 254)",
  "oklch(0.60 0.18 296)",
  "oklch(0.65 0.16 162)",
  "oklch(0.74 0.16 78)",
  "oklch(0.64 0.20 18)",
  "oklch(0.68 0.13 212)",
  "oklch(0.68 0.18 44)",
  "oklch(0.66 0.19 350)",
] as const;

export function spaceInitial(name: string): string {
  const ch = name.trim()[0];
  return ch ? ch.toUpperCase() : "?";
}

export type Group = {
  key: string;
  label: string;
  workspace: string;
  host: "desktop" | "browser";
  spaceId?: string;
  color?: number;
  tabs: RemoteTab[];
};

export function groupAccent(group: Pick<Group, "key" | "color">): string {
  if (group.color != null && SPACE_COLORS[group.color]) {
    return SPACE_COLORS[group.color]!;
  }
  let hash = 0;
  for (const ch of group.key) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
  return SPACE_COLORS[hash % SPACE_COLORS.length]!;
}

export function waitingTabs(tabs: readonly RemoteTab[]): RemoteTab[] {
  return tabs.filter((tab) => tab.agent?.state === "attention");
}

export function attentionCount(tabs: readonly RemoteTab[]): number {
  return waitingTabs(tabs).length;
}

export function newlyWaiting(
  previous: readonly RemoteTab[],
  next: readonly RemoteTab[],
): RemoteTab[] {
  const before = new Map(previous.map((tab) => [tabKey(tab), tab.agent?.state]));
  return next.filter(
    (tab) => tab.agent?.state === "attention" && before.get(tabKey(tab)) !== "attention",
  );
}

export function notificationsSupported(): boolean {
  return (
    typeof window !== "undefined" &&
    window.isSecureContext &&
    "Notification" in window
  );
}

export function filterGroups(groups: readonly Group[], query: string): Group[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [...groups];
  return groups
    .map((group) => ({
      ...group,
      tabs: group.tabs.filter((tab) =>
        [tab.title, group.label, tab.cwd ?? ""].some((text) =>
          text.toLowerCase().includes(needle),
        ),
      ),
    }))
    .filter((group) => group.tabs.length > 0);
}

export function groupBySpace(tabs: readonly RemoteTab[]): Group[] {
  const groups = new Map<string, Group>();
  for (const tab of tabs) {
    const workspace = tab.workspace?.label ?? "Local";
    const key = tab.spaceId ?? `${tab.window}:${tab.workspace?.key ?? "local"}`;
    const group = groups.get(key) ?? {
      key,
      label: tab.spaceName || workspace,
      workspace,
      host: tab.window.startsWith("remote-") ? "browser" : "desktop",
      spaceId: tab.spaceId,
      color: tab.spaceColor,
      tabs: [] as RemoteTab[],
    };
    group.tabs.push(tab);
    groups.set(key, group);
  }
  const waitingFirst = (group: Group) =>
    group.tabs.some((tab) => tab.agent?.state === "attention") ? 0 : 1;
  return [...groups.values()].sort(
    (left, right) =>
      waitingFirst(left) - waitingFirst(right) || left.label.localeCompare(right.label),
  );
}

export function shortCwd(cwd: string | undefined): string | null {
  if (!cwd) return null;
  const parts = cwd.split(/[\\/]/).filter(Boolean);
  if (parts.length <= 2) return cwd;
  return `…/${parts.slice(-2).join("/")}`;
}

export function needsCloseConfirm(tab: RemoteTab): boolean {
  return tab.agent?.state === "working" || tab.agent?.state === "attention";
}

export function tabKey(tab: RemoteTab): string {
  return tab.spaceId ? `${tab.spaceId}:${tab.id}` : `${tab.window}:${tab.id}`;
}

export function pickCurrent(
  tabs: readonly RemoteTab[],
  selectedKey: string | null,
): RemoteTab | null {
  if (selectedKey) {
    const exact = tabs.find((tab) => tabKey(tab) === selectedKey);
    if (exact) return exact;
    const separator = selectedKey.indexOf(":");
    const space = separator === -1 ? "" : selectedKey.slice(0, separator);
    const inSpace = tabs.find((tab) => tab.spaceId === space);
    if (inSpace) return inSpace;
  }
  return tabs[0] ?? null;
}

const SELECTION_KEY = "tyller.monitor.selection";
const COLLAPSED_KEY = "tyller.monitor.collapsed";
const FIT_KEY = "tyller.monitor.fit";

export function readStorage(): { selection: string | null; collapsed: Set<string>; fit: boolean } {
  let selection: string | null = null;
  let collapsed = new Set<string>();
  let fit = false;
  try {
    selection = localStorage.getItem(SELECTION_KEY);
    const stored: unknown = JSON.parse(localStorage.getItem(COLLAPSED_KEY) ?? "[]");
    if (Array.isArray(stored)) {
      collapsed = new Set(stored.filter((k): k is string => typeof k === "string"));
    }
    fit = localStorage.getItem(FIT_KEY) === "1";
  } catch {
    // storage unavailable: defaults
  }
  return { selection, collapsed, fit };
}

export function saveSelection(key: string): void {
  try { localStorage.setItem(SELECTION_KEY, key); } catch { /* forgotten on reload */ }
}
export function saveCollapsed(keys: Set<string>): void {
  try { localStorage.setItem(COLLAPSED_KEY, JSON.stringify([...keys])); } catch { /* forgotten */ }
}
export function saveFit(on: boolean): void {
  try { localStorage.setItem(FIT_KEY, on ? "1" : "0"); } catch { /* forgotten */ }
}
