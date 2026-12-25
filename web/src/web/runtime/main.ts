import {
  createTauriInternals,
  decodeRelayPayload,
  fetchWhenStarted,
  type RemoteSessionState,
} from "./internals";
import { newDocumentNonce } from "../api";
import { installSocketTransport } from "../transport/install";
import { createSessionRecovery, watchSchemeFetch } from "./sessionRecovery";
import {
  answerClaims,
  checkStoredTab,
  TAB_CHANNEL,
  TAB_STORAGE_KEY,
  type TabChannel,
} from "./tabIdentity";

const BANNER_ID = "tyller-remote-reconnect-banner";
const NOTICE_ID = "tyller-remote-notice";

let currentSession: RemoteSessionState = { id: "", label: "remote-0" };
// One fresh 32-hex nonce for this document, minted before the session
// request and kept across reconnects within this document and epoch.
let documentNonce = newDocumentNonce();
let resolveSession!: (s: RemoteSessionState) => void;
const sessionPromise = new Promise<RemoteSessionState>((resolve) => {
  resolveSession = resolve;
});

// The session is gone (a restart of tyller-remote, or it expired while the
// laptop slept): wait for the server, then reload into a new one.
// First: the runtime's invoke and the app's streams capture fetch below.
installSocketTransport();
const recovery = createSessionRecovery({});
function recoverSession(): void {
  setReconnectBanner(true);
  void recovery.recover();
}
// The terminal's output poll and other scheme requests use fetch directly.
globalThis.fetch = watchSchemeFetch(
  globalThis.fetch.bind(globalThis),
  recoverSession,
);

const { tauriInternals, eventPluginInternals } = createTauriInternals({
  getSession: () => currentSession,
  waitForSession: () => sessionPromise,
  documentNonce: () => documentNonce,
  onSessionLost: recoverSession,
  // Grant/access loss uses the same single disposal path (reload into a
  // fresh session and nonce) so no stale relay state survives.
  onAccessLost: recoverSession,
});

(globalThis as { __TYLLER_REMOTE__?: boolean }).__TYLLER_REMOTE__ = true;
// The page reads as the web app from its first paint, before the app
// boots and keeps it via useWindowTitle.
if (typeof document !== "undefined") document.title = "Tyller Web";
(
  globalThis as { __TAURI_INTERNALS__?: typeof tauriInternals }
).__TAURI_INTERNALS__ = tauriInternals;
(
  globalThis as {
    __TAURI_EVENT_PLUGIN_INTERNALS__?: typeof eventPluginInternals;
  }
).__TAURI_EVENT_PLUGIN_INTERNALS__ = eventPluginInternals;

function setReconnectBanner(visible: boolean): void {
  if (typeof document === "undefined") return;
  const existing = document.getElementById(BANNER_ID);
  if (!visible) {
    existing?.remove();
    return;
  }
  if (existing || !document.body) return;
  const banner = document.createElement("div");
  banner.id = BANNER_ID;
  const label = document.createElement("span");
  label.textContent = "Reconnecting to Tyller...";
  const reload = document.createElement("button");
  reload.type = "button";
  reload.textContent = "Reload now";
  Object.assign(reload.style, {
    marginLeft: "10px",
    padding: "2px 8px",
    borderRadius: "4px",
    border: "0",
    background: "#fff",
    color: "#111",
    fontSize: "11px",
    fontWeight: "600",
    cursor: "pointer",
  });
  reload.addEventListener("click", () => window.location.reload());
  banner.append(label, reload);
  Object.assign(banner.style, {
    position: "fixed",
    top: "8px",
    left: "50%",
    transform: "translateX(-50%)",
    zIndex: "99999",
    padding: "6px 12px",
    borderRadius: "6px",
    background: "#b45309",
    color: "#fff",
    fontSize: "12px",
    fontWeight: "600",
    fontFamily: "system-ui, sans-serif",
    boxShadow: "0 4px 12px rgba(0, 0, 0, 0.3)",
  });
  document.body.appendChild(banner);
}

/** A blocking notice: this page cannot use Tyller until it reloads. */
function showNotice(text: string, action: string, onAction?: () => void): void {
  if (typeof document === "undefined" || !document.body) return;
  setReconnectBanner(false);
  if (document.getElementById(NOTICE_ID)) return;
  const overlay = document.createElement("div");
  overlay.id = NOTICE_ID;
  Object.assign(overlay.style, {
    position: "fixed",
    inset: "0",
    zIndex: "100000",
    display: "flex",
    flexDirection: "column",
    alignItems: "center",
    justifyContent: "center",
    gap: "12px",
    // Over the loading screen it covers the logo, which would shine through.
    background: document.getElementById("boot-loading")
      ? "#111"
      : "rgba(0, 0, 0, 0.75)",
    color: "#fff",
    fontFamily: "system-ui, sans-serif",
    fontSize: "14px",
  });
  const message = document.createElement("p");
  message.textContent = text;
  Object.assign(message.style, { maxWidth: "32em", textAlign: "center" });
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = action;
  Object.assign(button.style, {
    padding: "6px 14px",
    borderRadius: "6px",
    border: "0",
    background: "#fff",
    color: "#111",
    fontWeight: "600",
    cursor: "pointer",
  });
  button.addEventListener("click", onAction ?? (() => window.location.reload()));
  overlay.append(message, button);
  // This page's terminal streams are gone too; their "could not process
  // output" toasts would sit above the overlay and say nothing new.
  const hideToasts = document.createElement("style");
  hideToasts.textContent = "[data-sonner-toaster]{display:none!important}";
  document.head.append(hideToasts);
  document.body.appendChild(overlay);
}

function openTabChannel(): TabChannel | null {
  return typeof BroadcastChannel === "undefined"
    ? null
    : new BroadcastChannel(TAB_CHANNEL);
}

function readStoredTab(): string | null {
  try {
    return sessionStorage.getItem(TAB_STORAGE_KEY);
  } catch {
    return null;
  }
}

/** Clean unassigned state: one message, one Retry that mints a fresh
 * document nonce and re-runs bootstrap (401 falls back to pairing). */
function showUnassignedNotice(): void {
  documentNonce = newDocumentNonce();
  showNotice(
    "No Spaces assigned. Ask a full-access device or the Tyller window for access.",
    "Retry",
    () => {
      document.getElementById(NOTICE_ID)?.remove();
      void bootstrap()
        .then(() => {
          // Assigned now: clear the flag and release the app mount that
          // has been waiting on __TYLLER_REMOTE_READY__ (no reload loop).
          (globalThis as { __TYLLER_UNASSIGNED__?: boolean }).__TYLLER_UNASSIGNED__ = false;
          resolveReady?.(readyState());
        })
        .catch((err) => {
          if (!(err instanceof UnassignedError)) console.error(err);
        });
    },
  );
}

class UnassignedError extends Error {}

async function bootstrap(): Promise<void> {
  // Every page load opens a new session, never the previous page's. Its
  // relay still holds that page's event listeners, and callback ids restart
  // at 1 here, so they would land on this page's handlers: every event ran
  // once per earlier page (tabs doubled on each trip to the monitor and
  // back). The new session replaces the old relay, which closes with them.
  // Reconnects within this page keep the session (EventSource retries).
  // The tab id carries over a reload, so the new session keeps this tab's
  // relay label and the spaces it shows; a duplicated tab gets its own.
  const tabs = openTabChannel();
  const tab = await checkStoredTab(readStoredTab(), tabs);
  // Hold the id from now on, so a duplicate made while this page boots
  // asks and gets its own.
  if (tab) answerClaims(tabs, tab);
  const res = await fetchWhenStarted(
    globalThis.fetch.bind(globalThis),
    "/api/app/session",
    {
      method: "POST",
      headers: {
        "X-Tyller-Remote": "1",
        "X-Tyller-Document": documentNonce,
        "Content-Type": "application/json",
      },
      body: JSON.stringify(tab ? { tab } : {}),
    },
    () => setReconnectBanner(true),
  );
  setReconnectBanner(false);
  if (!res.ok) {
    const reason = (await res.text().catch(() => "")).trim();
    let code = "";
    try {
      code = (JSON.parse(reason) as { code?: string }).code ?? "";
    } catch {
      // Plain-text refusals carry no code; the message above is shown as-is.
    }
    if (res.status === 403 && (code === "unassigned" || /unassigned/i.test(reason))) {
      (globalThis as { __TYLLER_UNASSIGNED__?: boolean }).__TYLLER_UNASSIGNED__ = true;
      showUnassignedNotice();
      throw new UnassignedError("unassigned");
    }
    showNotice(reason || `Tyller refused this tab (${res.status}).`, "Reload");
    throw new Error(`Failed to open remote session: ${res.status}`);
  }
  const session = (await res.json()) as RemoteSessionState;
  session.grant = {
    input: session.grant?.input === true,
    tabs: session.grant?.tabs === true,
    app: session.grant?.app === true,
  };
  if (session.tab) {
    try {
      sessionStorage.setItem(TAB_STORAGE_KEY, session.tab);
    } catch {
      // Without storage a reload opens a new tab id; nothing else changes.
    }
    if (session.tab !== tab) answerClaims(tabs, session.tab);
  }
  currentSession = session;
  tauriInternals.metadata.currentWindow.label = session.label;
  tauriInternals.metadata.currentWebview.label = session.label;
  (globalThis as { __TYLLER_REMOTE_SESSION__?: RemoteSessionState })
    .__TYLLER_REMOTE_SESSION__ = session;
  resolveSession(session);

  await new Promise<void>((resolve) => {
    const source = new EventSource(
      `/api/app/callbacks?session=${encodeURIComponent(session.id)}`,
    );
    let opened = false;
    source.onopen = () => {
      setReconnectBanner(false);
      if (!opened) {
        opened = true;
        resolve();
      }
    };
    source.addEventListener("callback", (ev) => {
      try {
        const msg = JSON.parse((ev as MessageEvent<string>).data) as {
          id: number;
          payload: unknown;
        };
        tauriInternals.runCallback(msg.id, decodeRelayPayload(msg.payload));
      } catch (err) {
        console.error("remote-runtime: invalid callback payload", err);
      }
    });
    source.addEventListener("reset", () => {
      window.location.reload();
    });
    source.addEventListener("superseded", () => {
      // Stop here: reconnecting would open a session and take it back.
      source.close();
      recovery.stop();
      // Another page with this tab's id took the session; it answers that
      // id now, so a reload here opens a tab id of its own.
      showNotice(
        "Another tab took over this tab's Tyller session. Reload to open Tyller here again.",
        "Reload",
      );
      if (!opened) {
        opened = true;
        resolve();
      }
    });
    source.onerror = () => {
      // CONNECTING: the browser retries by itself (the server is unreachable).
      // CLOSED: the server refused the stream, which for a page that was
      // connected means its session is gone. The browser never retries that.
      if (source.readyState === EventSource.CLOSED) {
        if (!opened) {
          opened = true;
          resolve();
        }
        recoverSession();
      } else if (opened) {
        setReconnectBanner(true);
      } else {
        opened = true;
        resolve();
      }
    };
  });
}

// Published synchronously: a reader right after import already sees the
// promise (never undefined). It resolves with the session identity, the
// grant matrix, and this document's nonce.
interface RemoteReadyState {
  id: string;
  label: string;
  tab: string;
  grant: { app: boolean; input: boolean; tabs: boolean };
  documentNonce: string;
}
const readyGrant = () => ({
  app: currentSession.grant?.app === true,
  input: currentSession.grant?.input === true,
  tabs: currentSession.grant?.tabs === true,
});
const readyState = (): RemoteReadyState => ({
  id: currentSession.id,
  label: currentSession.label,
  tab: currentSession.tab ?? "",
  grant: readyGrant(),
  documentNonce,
});
// Deferred: stays pending while unassigned (app/main.tsx is awaiting it),
// resolves only once a session with assigned spaces exists — initial
// bootstrap success or a successful Retry. Other bootstrap failures
// resolve with the empty state, as before, so the app shows its error.
let resolveReady: ((state: RemoteReadyState) => void) | null = null;
const readyPromise: Promise<RemoteReadyState> = new Promise((resolve) => {
  resolveReady = resolve;
});
void bootstrap()
  .then(() => resolveReady?.(readyState()))
  .catch((err) => {
    if (!(err instanceof UnassignedError)) {
      console.error("remote-runtime bootstrap failed", err);
      resolveReady?.(readyState());
    }
    // UnassignedError: leave pending; Retry resolves it after the grant.
  });
(
  globalThis as {
    __TYLLER_REMOTE_READY__?: Promise<RemoteReadyState>;
  }
).__TYLLER_REMOTE_READY__ = readyPromise;
export { readyPromise };
