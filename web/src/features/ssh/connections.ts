// SSH connections: the state the status bar SSH item, the "Connect to SSH
// Host" picker, the server folder picker and the log dialog share. Ported
// from the React `modules/remote/connections.ts`; the store is plain Solid
// signals and the commands are the generated bindings.
import { commands, type State } from "@/core/commands";
import { listen } from "@tauri-apps/api/event";
import { createRoot, createSignal } from "solid-js";

export type RemoteState = State;
export type RemoteSnapshot = { host: string; state: RemoteState };
export const STATE_EVENT = "remote://state";

const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null;

/** The event's payload, or null if it is not one. */
export function parseSnapshot(payload: unknown): RemoteSnapshot | null {
  if (!isObject(payload) || typeof payload.host !== "string") return null;
  const { host } = payload;
  switch (payload.state) {
    case "idle":
    case "connecting":
    case "handshaking":
    case "ready":
      return { host, state: { state: payload.state } };
    case "installing":
      return typeof payload.bytes === "number"
        ? { host, state: { state: "installing", bytes: payload.bytes } }
        : null;
    case "reconnecting":
      return typeof payload.retry === "number" &&
        typeof payload.reason === "string"
        ? {
            host,
            state: {
              state: "reconnecting",
              retry: payload.retry,
              reason: payload.reason,
            },
          }
        : null;
    case "failed":
      return typeof payload.reason === "string"
        ? { host, state: { state: "failed", reason: payload.reason } }
        : null;
    default:
      return null;
  }
}

export type StateTone = "busy" | "ok" | "warn" | "error";

/** What the status bar shows for a state. */
export function describeState(state: RemoteState): {
  label: string;
  tone: StateTone;
  detail?: string;
} {
  switch (state.state) {
    case "idle":
      return { label: "Disconnected", tone: "warn" };
    case "connecting":
      return { label: "Connecting…", tone: "busy" };
    case "installing":
      return {
        label: "Installing agent…",
        tone: "busy",
        detail: `Uploading ${formatBytes(state.bytes)}`,
      };
    case "handshaking":
      return { label: "Starting agent…", tone: "busy" };
    case "ready":
      return { label: "Connected", tone: "ok" };
    case "reconnecting":
      return { label: "Reconnecting…", tone: "warn", detail: state.reason };
    case "failed":
      return { label: "Failed", tone: "error", detail: state.reason };
  }
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

const TONE_RANK: Record<StateTone, number> = { ok: 0, busy: 1, warn: 2, error: 3 };

/** The hosts the SSH menu lists (every one not idle), sorted, and the tone
 * of the item that stands for all of them. */
export function sshSummary(hosts: Record<string, RemoteState>): {
  shown: [string, RemoteState][];
  tone: StateTone | null;
} {
  const shown = Object.entries(hosts)
    .filter(([, state]) => state.state !== "idle")
    .sort(([a], [b]) => a.localeCompare(b));
  let tone: StateTone | null = null;
  for (const [, state] of shown) {
    const next = describeState(state).tone;
    if (tone === null || TONE_RANK[next] > TONE_RANK[tone]) tone = next;
  }
  return { shown, tone };
}

/** Whether ssh would take `host` as a destination (no leading `-`, no
 * whitespace or control characters, at most 255 bytes). */
export function isValidHost(host: string): boolean {
  if (host.length === 0 || host.startsWith("-")) return false;
  if (new TextEncoder().encode(host).length > 255) return false;
  return !/[\s\u0000-\u001f\u007f]/.test(host);
}

export type PickerEntry = { host: string; source: "recent" | "config" | "typed" };

/** Recent hosts first, then the config's, matching the query; a typed
 * destination that is neither comes last. */
export function pickerEntries(
  recents: readonly string[],
  configHosts: readonly string[],
  query: string,
): PickerEntry[] {
  const q = query.trim().toLowerCase();
  const matches = (host: string) => host.toLowerCase().includes(q);
  const entries: PickerEntry[] = [];
  for (const host of recents)
    if (matches(host)) entries.push({ host, source: "recent" });
  for (const host of configHosts)
    if (!recents.includes(host) && matches(host))
      entries.push({ host, source: "config" });
  const typed = query.trim();
  if (
    isValidHost(typed) &&
    !entries.some((e) => e.host === typed) &&
    !recents.includes(typed)
  )
    entries.push({ host: typed, source: "typed" });
  return entries;
}

const RECENTS_KEY = "tyller-remote-recent-hosts";
export const MAX_RECENT_HOSTS = 8;

export function touchRecentHost(list: readonly string[], host: string) {
  return [host, ...list.filter((h) => h !== host)].slice(0, MAX_RECENT_HOSTS);
}

function loadRecents(): string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(RECENTS_KEY) ?? "[]");
    return Array.isArray(parsed)
      ? parsed.filter((h): h is string => typeof h === "string" && isValidHost(h))
      : [];
  } catch {
    return [];
  }
}

/** The parent of a server path (`/` stays `/`). */
export function parentPath(path: string): string {
  const trimmed = path.replace(/\/+$/, "");
  const at = trimmed.lastIndexOf("/");
  return at <= 0 ? "/" : trimmed.slice(0, at);
}

export function childPath(path: string, name: string): string {
  return path.endsWith("/") ? `${path}${name}` : `${path}/${name}`;
}

/** A folder's last component, for a space's name. */
export function folderName(path: string): string {
  return path.split("/").filter(Boolean).pop() ?? "/";
}

type FolderHandler = (host: string, path: string) => Promise<void>;

const store = createRoot(() => {
  const [hosts, setHosts] = createSignal<Record<string, RemoteState>>({});
  const [readyEpochs, setReadyEpochs] = createSignal<Record<string, number>>({});
  const [recents, setRecents] = createSignal<string[]>(loadRecents());
  const [pickerOpen, setPickerOpen] = createSignal(false);
  const [logHost, setLogHost] = createSignal<string | null>(null);
  const [folderPickerHost, setFolderPickerHost] = createSignal<string | null>(null);
  return {
    hosts,
    setHosts,
    readyEpochs,
    setReadyEpochs,
    recents,
    setRecents,
    pickerOpen,
    setPickerOpen,
    logHost,
    setLogHost,
    folderPickerHost,
    setFolderPickerHost,
  };
});

export const sshHosts = store.hosts;
/** Times each host became ready: a new connection, so views reload. */
export const sshReadyEpochs = store.readyEpochs;
export const sshRecents = store.recents;
export const sshPickerOpen = store.pickerOpen;
export const sshLogHost = store.logHost;
export const sshFolderPickerHost = store.folderPickerHost;
export const setSshPickerOpen = (open: boolean) => store.setPickerOpen(open);
export const showSshLog = (host: string | null) => store.setLogHost(host);
export const openSshFolderPicker = (host: string | null) =>
  store.setFolderPickerHost(host);
export const openSshPicker = () => store.setPickerOpen(true);

let folderHandler: FolderHandler | null = null;
/** Opens a picked folder as a space; set by the app. */
export function setSshFolderHandler(handler: FolderHandler | null) {
  folderHandler = handler;
}
export const sshFolderHandler = () => folderHandler;

// Signals read their old value until Solid flushes, so waiters get the state.
const waiters = new Set<(snapshot: RemoteSnapshot) => void>();
const lastState = new Map<string, RemoteState["state"]>();
export function applySnapshot(snapshot: RemoteSnapshot) {
  const { host, state } = snapshot;
  if (state.state === "ready" && lastState.get(host) !== "ready")
    store.setReadyEpochs((all) => ({ ...all, [host]: (all[host] ?? 0) + 1 }));
  lastState.set(host, state.state);
  store.setHosts((all) => ({ ...all, [host]: state }));
  for (const wake of [...waiters]) wake(snapshot);
}

let started = false;
/** Listens to the app's state events once and loads the current states. */
export function startSshState(): void {
  if (started) return;
  started = true;
  void listen(STATE_EVENT, (event) => {
    const snapshot = parseSnapshot(event.payload);
    if (snapshot) applySnapshot(snapshot);
  }).catch(() => {
    started = false;
  });
  void Promise.resolve()
    .then(() => commands.remoteState())
    .then((all) => {
      for (const raw of all) {
        const snapshot = parseSnapshot(raw);
        if (snapshot) applySnapshot(snapshot);
      }
    })
    .catch(() => {});
}

export async function sshConnect(host: string): Promise<void> {
  const next = touchRecentHost(store.recents(), host);
  store.setRecents(next);
  try {
    localStorage.setItem(RECENTS_KEY, JSON.stringify(next));
  } catch {
    // A convenience only.
  }
  await commands.remoteConnect(host);
}

export async function sshDisconnect(host: string): Promise<void> {
  await commands.remoteDisconnect(host);
}

const ATTEMPTING = new Set(["connecting", "installing", "handshaking"]);

/** Resolves once `host` is ready, connecting it if needed. Rejects with
 * ssh's reason if that attempt fails. */
export function ensureConnected(host: string): Promise<void> {
  if (lastState.get(host) === "ready") return Promise.resolve();
  return new Promise((resolve, reject) => {
    // A `failed` left from an earlier attempt is not this one's outcome.
    let attempted = false;
    const wake = ({ host: changed, state }: RemoteSnapshot) => {
      if (changed !== host) return;
      if (state.state === "ready") {
        waiters.delete(wake);
        resolve();
        return;
      }
      if (ATTEMPTING.has(state.state)) attempted = true;
      if (state.state === "failed" && attempted) {
        waiters.delete(wake);
        reject(new Error(state.reason));
      }
    };
    waiters.add(wake);
    sshConnect(host).catch((e) => {
      waiters.delete(wake);
      reject(e instanceof Error ? e : new Error(String(e)));
    });
  });
}
