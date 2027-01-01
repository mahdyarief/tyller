/**
 * The browser's remote-workspace context: the `/app/` session, its grant
 * matrix, and the fresh 32-hex document nonce minted by the runtime before
 * the session request. Stored here so core modules (state stream, explorer,
 * workspace) can select the remote path without importing Tauri.
 */

export type RemoteGrant = {
  input: boolean;
  tabs: boolean;
  app: boolean;
};

export type RemoteSessionInfo = {
  id: string;
  label: string;
  /** Public grant revision as a decimal string to preserve all 64 bits. */
  grantEpoch?: string;
  /** This `/app` tab's id, kept across reloads; part of `label`. */
  tab?: string;
  /** The host runs `--remote-serve`: nobody uses its own window. */
  headless?: boolean;
  /** The paired device's name, for the space a browser session creates. */
  deviceName?: string;
};

export type RemoteContext = {
  session: RemoteSessionInfo;
  grant: RemoteGrant;
  documentNonce: string;
};

let current: RemoteContext | null = null;
const listeners = new Set<(context: RemoteContext | null) => void>();

/** The host labels each tab with its device ID and tab ID. Display names
 * may repeat. A reload rotates the session and nonce but preserves the tab. */
export function remoteDraftOwner(context: RemoteContext | null = current) {
  if (!context) return "";
  const { session, grant } = context;
  return JSON.stringify([
    session.label,
    session.tab,
    session.grantEpoch,
    // Missing permissions serialize as null, distinct from an explicit denial.
    grant?.app,
    grant?.tabs,
    grant?.input,
  ]);
}

/** In-memory guards also expire with the session or document. */
export function remoteContextKey(
  context: RemoteContext | null = current,
): string {
  return context
    ? `${context.session.id}|${context.documentNonce}|${remoteDraftOwner(context)}`
    : "";
}

export function setRemoteContext(context: RemoteContext | null): void {
  const changed = remoteContextKey(current) !== remoteContextKey(context);
  current = context;
  if (changed) for (const listener of [...listeners]) listener(context);
}

/** Notified when the session, document nonce or grant changes. */
export function subscribeRemoteContext(
  listener: (context: RemoteContext | null) => void,
): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** The ready remote context, or null in the native desktop webview. */
export function getRemoteContext(): RemoteContext | null {
  return current;
}

declare global {
  // biome-ignore lint/suspicious/noVar: runtime-defined globals live on globalThis
  var __TYLLER_REMOTE__: boolean | undefined;
  // biome-ignore lint/suspicious/noVar: runtime-defined globals live on globalThis
  var __TYLLER_REMOTE_READY__: Promise<unknown> | undefined;
}

/** A browser this device may act fully on: input, tabs and app all granted. */
export function hasFullAccess(): boolean {
  const grant = current?.grant;
  return grant?.input === true && grant.tabs === true && grant.app === true;
}

/** The remote `/app/` bundle is active when a context is published. */
export function isRemoteWorkspace(): boolean {
  return current !== null;
}
