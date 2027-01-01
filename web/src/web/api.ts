import { controlledInput, InputDeclined, remoteViewers } from "@/core/terminalControl";
/**
 * The remote API, as a browser sees it: a cookie the server sets.
 * Ported from React src/web/api.ts, extended for the frozen Phase 2 wire:
 * X-Tyller-Version on tab mutations, X-Tyller-Document on PTY mutations,
 * and a monitor document nonce (?document=…) on snapshot/SSE requests.
 * App pages also bind their session (X-Tyller-Session / &session=).
 * Nothing here touches Tauri.
 */

export type Grant = {
  input: boolean;
  tabs: boolean;
  /** May open the full app at `/app/`. Absent from older servers. */
  app?: boolean;
};

export type Device = {
  id: string;
  name: string;
  grant: Grant;
  /** True iff at least one granted live space exists. */
  assigned: boolean;
};

export class RemoteError extends Error {
  constructor(readonly status: number, message: string, readonly code: string | null = null) { super(message); }
}

async function failure(response: Response): Promise<RemoteError> {
  const text = await response.text().catch(() => "");
  let parsed: unknown = null;
  try { parsed = text ? JSON.parse(text) : null; } catch { parsed = null; }
  if (parsed && typeof parsed === "object") {
    const value = parsed as { code?: unknown; message?: unknown };
    return new RemoteError(response.status, typeof value.message === "string" && value.message ? value.message : text.trim() || response.statusText, typeof value.code === "string" ? value.code : null);
  }
  return new RemoteError(response.status, text.trim() || response.statusText);
}

/** Normalise a wire device: missing grant flags are false; assigned defaults true. */
export function normalizeDevice(raw: unknown): Device {
  const value = (raw ?? {}) as Partial<Device> & { grant?: Partial<Grant> };
  const grant: Partial<Grant> = value.grant ?? {};
  return { id: String(value.id ?? ""), name: String(value.name ?? ""), grant: { input: grant.input === true, tabs: grant.tabs === true, app: grant.app === true }, assigned: value.assigned !== false };
}

/** The paired device behind this browser's cookie, or null when there is none. */
export async function fetchDevice(): Promise<Device | null> {
  const response = await fetch("/api/me", { credentials: "same-origin" });
  if (response.status === 401) return null;
  if (!response.ok) throw await failure(response);
  return normalizeDevice(await response.json());
}

/** Redeems a one-time pairing code and stores the device cookie. */
export async function pairDevice(
  code: string,
  deviceName: string,
): Promise<Device> {
  const response = await fetch("/api/pair", {
    method: "POST",
    credentials: "same-origin",
    headers: {
      "Content-Type": "application/json",
      "X-Tyller-Remote": "1",
    },
    body: JSON.stringify({ code, deviceName }),
  });
  if (!response.ok) throw await failure(response);
  return normalizeDevice(await response.json());
}

/** A fresh 128-bit monitor document nonce, hex. Correlation key only. */
export function newDocumentNonce(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export function documentQuery(nonce: string, session?: string): string {
  const params: string[] = [];
  if (nonce) params.push(`document=${encodeURIComponent(nonce)}`);
  if (session) params.push(`session=${encodeURIComponent(session)}`);
  return params.length ? `?${params.join("&")}` : "";
}

const identityHeaders = (documentNonce: string, session?: string): Record<string, string> => ({
  ...(documentNonce ? { "X-Tyller-Document": documentNonce } : {}),
  ...(session ? { "X-Tyller-Session": session } : {}),
});

async function postChecked(
  path: string,
  body: BodyInit,
  extraHeaders: Record<string, string> = {},
): Promise<Response> {
  const response = await fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: { "X-Tyller-Remote": "1", ...extraHeaders },
    body,
  });
  if (!response.ok) throw await failure(response);
  return response;
}

export async function uploadTerminalImage(id: number, png: Blob, nonce: string, session: string): Promise<{path:string; shell:string}> {
  const response = await postChecked(`/api/pty/${id}/image`, png, identityHeaders(nonce, session));
  return response.json();
}

const inputQueues = new Map<number, Promise<void>>();
/** Input per terminal that has not left yet, behind a request in flight. */
const waitingInput = new Map<
  number,
  { identity: string; chunks: Uint8Array[]; sent: Promise<void> }
>();

/**
 * Types raw bytes into a terminal, after any earlier input to it has landed.
 * Keys typed while a request is in flight leave together in the next one, so
 * fast typing does not wait a round trip per key.
 * A paste larger than 64 KiB is split so no single request is refused.
 */
export function sendInput(
  ptyId: number,
  bytes: Uint8Array,
  documentNonce = "",
  session?: string,
): Promise<void> {
  const identity = `${documentNonce}\n${session ?? ""}`;
  const waiting = waitingInput.get(ptyId);
  if (waiting?.identity === identity) {
    waiting.chunks.push(bytes);
    return waiting.sent;
  }
  const chunks = [bytes];
  const send = async () => {
    if (waitingInput.get(ptyId)?.chunks === chunks) waitingInput.delete(ptyId);
    const body = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
    let end = 0;
    for (const chunk of chunks) {
      body.set(chunk, end);
      end += chunk.length;
    }
    const limit = 64 * 1024;
    for (let at = 0; at < body.length; at += limit) {
      const chunk = body.slice(at, at + limit);
      const path = `/api/pty/${ptyId}/input`;
      const headers = identityHeaders(documentNonce, session);
      await controlledInput(ptyId, async (takeover) => {
        if (!takeover && remoteViewers.has(ptyId)) {
          await postChecked(path, new Uint8Array(), headers);
        }
        await postChecked(path, chunk, takeover ? { ...headers, "X-Tyller-Take": takeover } : headers);
        remoteViewers.delete(ptyId);
      });
    }
  };
  const sent = (inputQueues.get(ptyId) ?? Promise.resolve()).then(send, send);
  waitingInput.set(ptyId, { identity, chunks, sent });
  const settled = sent.catch((error) => {
    if (error instanceof InputDeclined) {
      const queued = waitingInput.get(ptyId);
      if (queued?.identity === identity) {
        queued.chunks.length = 0;
        waitingInput.delete(ptyId);
      }
    }
  });
  inputQueues.set(ptyId, settled);
  void settled.then(() => {
    if (inputQueues.get(ptyId) === settled) inputQueues.delete(ptyId);
  });
  return sent;
}

/** Fits a terminal to the monitor's screen. Needs the input grant. */
export async function sendResize(
  ptyId: number,
  size: { cols: number; rows: number },
  documentNonce = "",
  session?: string,
  /** The pane is not shown: the host refuses when anyone uses the terminal. */
  hidden = false,
): Promise<void> {
  await postChecked(
    `/api/pty/${ptyId}/resize`,
    JSON.stringify(hidden ? { ...size, hidden } : size),
    identityHeaders(documentNonce, session),
  );
}

export type TabAction =
  | {
      action: "new";
      spaceId: string;
      mode: "terminal" | "blocks" | "private";
      shell?: string;
    }
  | {
      action: "agents";
      spaceId: string;
      title: string;
      instances: number;
      command: string;
    }
  | {
      action: "close";
      /** The whole main tab that holds `tabId`. */
      group?: boolean;
      window: string;
      spaceId?: string;
      tabId: number;
      confirmed?: boolean;
      /** The host the tab was seen on; another one refuses the close. */
      bootId?: string;
    };

export type TabActionReply = { ok: boolean; tabId: number };

/**
 * Tab mutation bound to the last delivered snapshot version. 409 = stale.
 * Returns the actual created or closed tab id; the server never accepts an
 * optimistic id.
 */
export async function requestTabAction(
  action: TabAction,
  version: number | null,
  documentNonce = "",
  session?: string,
): Promise<number | null> {
  const headers: Record<string, string> = {
    ...identityHeaders(documentNonce, session),
  };
  if (version !== null) headers["X-Tyller-Version"] = String(version);
  const response = await postChecked(
    "/api/tabs",
    JSON.stringify(action),
    headers,
  );
  let parsed: unknown = null;
  try {
    parsed = await response.json();
  } catch {
    parsed = null;
  }
  if (
    parsed &&
    typeof parsed === "object" &&
    "tabId" in parsed &&
    typeof (parsed as { tabId?: unknown }).tabId === "number" &&
    Number.isSafeInteger((parsed as { tabId: number }).tabId)
  ) {
    return (parsed as { tabId: number }).tabId;
  }
  return null;
}
