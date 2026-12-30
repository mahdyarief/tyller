import {
  getRemoteContext,
  type RemoteContext,
  type RemoteGrant,
  type RemoteSessionInfo,
  remoteContextKey,
  setRemoteContext,
  subscribeRemoteContext,
} from "./remoteWorkspace";
import {
  nativeStateTransport,
  registerRemoteStateHooks,
  type StateTransport,
} from "./stream";

export const DOCUMENT_NONCE_PATTERN = /^[0-9a-f]{32}$/;

export function normalizeRemoteGrant(raw: unknown): RemoteGrant {
  const g = (raw && typeof raw === "object" ? raw : {}) as Partial<RemoteGrant>;
  return { input: g.input === true, tabs: g.tabs === true, app: g.app === true };
}

/** Resolve a runtime ready payload into a context, or null when malformed. */
export function resolveRemoteContext(raw: unknown): RemoteContext | null {
  if (!raw || typeof raw !== "object") return null;
  const value = raw as Record<string, unknown>;
  const s =
    value.session && typeof value.session === "object"
      ? (value.session as Record<string, unknown>)
      : value;
  const id = typeof s.id === "string" ? s.id : "";
  const nonce = typeof value.documentNonce === "string" ? value.documentNonce : "";
  if (!id || !DOCUMENT_NONCE_PATTERN.test(nonce)) return null;
  const session: RemoteSessionInfo = {
    id,
    label: typeof s.label === "string" ? s.label : "remote-0",
  };
  if (typeof s.grantEpoch === "string" && /^\d{1,20}$/.test(s.grantEpoch))
    session.grantEpoch = s.grantEpoch;
  if (typeof s.tab === "string") session.tab = s.tab;
  if (typeof s.headless === "boolean") session.headless = s.headless;
  if (typeof s.deviceName === "string") session.deviceName = s.deviceName;
  return { session, grant: normalizeRemoteGrant(value.grant), documentNonce: nonce };
}

/**
 * Await the runtime's ready promise when this page is the remote `/app/`
 * bundle, then publish the resolved context. Native returns null at once.
 */
export async function resolveRemoteWorkspace(): Promise<RemoteContext | null> {
  if (typeof globalThis === "undefined") return null;
  if (!globalThis.__TYLLER_REMOTE__) return null;
  const ready = globalThis.__TYLLER_REMOTE_READY__;
  const raw = ready ? await ready : undefined;
  const context = resolveRemoteContext(raw);
  if (!context) {
    throw new Error("Remote runtime did not publish a valid session context");
  }
  setRemoteContext(context);
  return context;
}


let remoteProxy: StateTransport | undefined;
let loadedRemote: StateTransport | undefined;

function selectRemoteTransport(): StateTransport {
  if (!getRemoteContext()) return nativeStateTransport;
  if (loadedRemote) return loadedRemote;
  if (!remoteProxy) {
    const loaded = import("./remoteStream").then((m) => {
      loadedRemote = m.remoteStateTransport;
    });
    remoteProxy = new Proxy({} as StateTransport, {
      get: (_t, name) =>
        async (...args: never[]) => {
          await loaded;
          return (loadedRemote as unknown as Record<string | symbol, (...a: never[]) => unknown>)[name](...args);
        },
    });
  }
  return remoteProxy;
}

registerRemoteStateHooks({
  key: () => remoteContextKey(),
  subscribe: (listener) => subscribeRemoteContext(listener),
  select: selectRemoteTransport,
});
