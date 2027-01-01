import { isSessionLost } from "./sessionRecovery";
export interface RemoteGrantState {
  input: boolean;
  tabs: boolean;
  app: boolean;
}

export interface RemoteSessionState {
  id: string;
  label: string;
  grantEpoch?: string;
  /** This `/app` tab's id, kept across reloads; part of `label`. */
  tab?: string;
  /** The host runs `--remote-serve`: nobody uses its own window. */
  headless?: boolean;
  /** The paired device's name, for the space a browser session creates. */
  deviceName?: string;
  /** The paired device's grant matrix, as the scoped app session reports it. */
  grant?: RemoteGrantState;
}

export interface TauriInternalsLike {
  invoke: (
    cmd: string,
    args?: unknown,
    options?: { headers?: Record<string, string> },
  ) => Promise<unknown>;
  transformCallback: (
    callback?: (data: unknown) => void,
    once?: boolean,
  ) => number;
  unregisterCallback: (id: number) => void;
  runCallback: (id: number, data: unknown) => void;
  callbacks: Map<number, (data: unknown) => void>;
  convertFileSrc: (filePath: string, protocol?: string) => string;
  metadata: {
    currentWindow: { label: string };
    currentWebview: { label: string };
  };
  plugins: {
    path: {
      sep: string;
      delimiter: string;
    };
  };
}

export interface TauriEventPluginInternalsLike {
  unregisterListener: (event: string, eventId: number) => void;
}

const LOCAL_NOOP_COMMANDS = new Set([
  "plugin:window|show",
  "plugin:window|hide",
  "plugin:window|set_focus",
  "plugin:window|unminimize",
  "plugin:window|minimize",
  "plugin:window|toggle_maximize",
  "plugin:window|maximize",
  "plugin:window|unmaximize",
  "plugin:window|start_dragging",
  "plugin:window|close",
  "plugin:window|destroy",
  "plugin:window|set_resizable",
  "plugin:window|set_always_on_top",
  "plugin:window|set_decorations",
  "plugin:window|set_shadow",
  "plugin:window|set_effects",
  "plugin:webview|webview_show",
  "plugin:webview|webview_hide",
  "plugin:webview|set_webview_focus",
]);

function isRawBody(args: unknown): args is Uint8Array | ArrayBuffer {
  return args instanceof Uint8Array || args instanceof ArrayBuffer;
}

export function decodeRelayPayload(payload: unknown): unknown {
  if (!payload || typeof payload !== "object") return payload;
  const obj = payload as Record<string, unknown>;
  if (obj.__rawPayload === true && Array.isArray(obj.data)) {
    return new Uint8Array(obj.data as number[]).buffer;
  }
  if (obj.__rawMessage === true && Array.isArray(obj.message)) {
    const { __rawMessage: _, ...rest } = obj;
    return {
      ...rest,
      message: new Uint8Array(obj.message as number[]).buffer,
    };
  }
  return payload;
}

/** The body of the server's per-device rate-limit refusal. */
const RATE_LIMITED_TEXT = "Too many commands";
/** About 11 s in all: just over the server's 10 s rate window. */
const RATE_LIMIT_RETRY_DELAYS_MS = [250, 500, 1000, 1500, 2000, 2500, 3000];

/**
 * Fetches, retrying while the server's per-device rate limit refuses the
 * call. The session bootstrap uses it too: a reload right after a burst would
 * otherwise never get its session.
 */
export async function fetchRetryingRateLimit(
  fetchFn: typeof fetch,
  url: string,
  init: RequestInit,
  sleep: (ms: number) => Promise<void> = (ms) =>
    new Promise<void>((resolve) => setTimeout(resolve, ms)),
): Promise<Response> {
  let response = await fetchFn(url, init);
  for (const delay of RATE_LIMIT_RETRY_DELAYS_MS) {
    if (response.status !== 429) return response;
    const text = await response.clone().text();
    if (!text.startsWith(RATE_LIMITED_TEXT)) return response;
    await sleep(delay);
    response = await fetchFn(url, init);
  }
  return response;
}

/**
 * Fetches, waiting while the host has not loaded its Spaces yet: it answers
 * before its own window has booted the workspace.
 */
export async function fetchWhenStarted(
  fetchFn: typeof fetch,
  url: string,
  init: RequestInit,
  onWaiting: () => void,
  sleep: (ms: number) => Promise<void> = (ms) =>
    new Promise<void>((resolve) => setTimeout(resolve, ms)),
): Promise<Response> {
  for (;;) {
    const response = await fetchRetryingRateLimit(fetchFn, url, init, sleep);
    if (response.status !== 503) return response;
    const body: unknown = await response
      .clone()
      .json()
      .catch(() => null);
    if (errorCodeOf(body) !== "workspace_unavailable") return response;
    onWaiting();
    await sleep(500);
  }
}

function errorCodeOf(body: unknown): string | null {
  return body && typeof body === "object" && "code" in body
    ? String((body as { code?: unknown }).code ?? "")
    : null;
}

export function createTauriInternals(options: {
  getSession: () => RemoteSessionState;
  waitForSession: () => Promise<RemoteSessionState>;
  fetchFn?: typeof fetch;
  /** Waits between rate-limit retries; injectable for tests. */
  sleep?: (ms: number) => Promise<void>;
  /** The fixed 32-hex nonce for this document, sent on every request. */
  documentNonce?: () => string;
  /** A command was refused because this page's session no longer exists. */
  onSessionLost?: () => void;
  /** A command was refused because the grant or session changed. */
  onAccessLost?: (code: string) => void;
}): {
  tauriInternals: TauriInternalsLike;
  eventPluginInternals: TauriEventPluginInternalsLike;
} {
  const rawFetch = options.fetchFn ?? globalThis.fetch.bind(globalThis);
  const sleep =
    options.sleep ??
    ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));

  /**
   * The server allows each device RATE_MAX_CALLS invokes per 10 s window
   * (600, far above a booting page's ~110). A command it refuses does not count
   * against the window, so retrying lets it through once older calls age out
   * instead of silently dropping a registry write or an event. Only the rate
   * limit is retried (not "too many sessions"), and for a little over one
   * window.
   */
  function fetchImpl(url: string, init: RequestInit): Promise<Response> {
    return fetchRetryingRateLimit(rawFetch, url, init, sleep);
  }
  const callbacks = new Map<number, (data: unknown) => void>();
  let nextCallbackId = 1;

  function unregisterCallback(id: number): void {
    callbacks.delete(id);
  }

  function transformCallback(
    callback?: (data: unknown) => void,
    once = false,
  ): number {
    const id = nextCallbackId++;
    callbacks.set(id, (data: unknown) => {
      if (once) {
        unregisterCallback(id);
      }
      if (callback) {
        callback(data);
      }
    });
    return id;
  }

  function runCallback(id: number, data: unknown): void {
    const cb = callbacks.get(id);
    if (cb) {
      cb(data);
    }
  }

  const metadata = {
    currentWindow: { label: "remote-0" },
    currentWebview: { label: "remote-0" },
  };

  async function invoke(
    cmd: string,
    args?: unknown,
    invokeOptions?: { headers?: Record<string, string> },
  ): Promise<unknown> {
    if (cmd === "plugin:window|set_title") {
      const value =
        args && typeof args === "object" && "value" in args
          ? (args as { value?: unknown }).value
          : undefined;
      if (typeof value === "string" && typeof document !== "undefined") {
        document.title = value;
      }
      return null;
    }
    if (
      cmd === "plugin:window|is_maximized" ||
      cmd === "plugin:window|is_minimized" ||
      cmd === "plugin:window|is_fullscreen"
    ) {
      return false;
    }
    if (cmd === "plugin:window|is_focused") {
      return typeof document !== "undefined" ? document.hasFocus() : true;
    }
    if (cmd === "plugin:window|get_all_windows") {
      return [metadata.currentWindow.label];
    }
    if (cmd === "plugin:webview|get_all_webviews") {
      return [
        {
          label: metadata.currentWebview.label,
          windowLabel: metadata.currentWindow.label,
        },
      ];
    }
    if (LOCAL_NOOP_COMMANDS.has(cmd)) {
      return null;
    }
    // Only SSH state and payload-free worktree refreshes may cross this boundary.
    if (
      (cmd === "plugin:event|listen" || cmd === "plugin:event|unlisten") &&
      !["remote://state", "tyller:worktree-changed"].includes((args as { event?: string } | undefined)?.event ?? "")
    ) {
      return null;
    }
    if (cmd === "plugin:opener|open_url") {
      const url =
        args && typeof args === "object" && "url" in args
          ? (args as { url?: unknown }).url
          : undefined;
      if (typeof url === "string" && typeof window !== "undefined") {
        // "noopener" would hide a blocked tab: window.open then returns null
        // either way. The opener is cut before the address loads, and the
        // server's Referrer-Policy already sends no referrer.
        const tab = window.open("", "_blank");
        if (!tab) throw new Error("The browser blocked the new tab");
        tab.opener = null;
        tab.location.replace(url);
      }
      return null;
    }

    const session = await options.waitForSession();
    const documentNonce = options.documentNonce?.() ?? "";
    const extraHeaders: Record<string, string> = {};
    if (documentNonce) extraHeaders["X-Tyller-Document"] = documentNonce;
    if (invokeOptions?.headers) {
      extraHeaders["X-Tyller-Invoke-Headers"] = JSON.stringify(
        invokeOptions.headers,
      );
    }
    // A dropped link fails every command in flight at once; say which.
    const post = (init: RequestInit) =>
      fetchImpl("/api/app/invoke", init).catch((error: unknown) => {
        if (error instanceof TypeError)
          throw new TypeError(`${error.message} (${cmd})`);
        throw error;
      });
    let response: Response;
    if (isRawBody(args)) {
      const body =
        args instanceof Uint8Array
          ? (args.buffer.slice(
              args.byteOffset,
              args.byteOffset + args.byteLength,
            ) as ArrayBuffer)
          : args;
      response = await post({
        method: "POST",
        headers: {
          "X-Tyller-Remote": "1",
          "X-Tyller-Session": session.id,
          "X-Tyller-Cmd": cmd,
          "Content-Type": "application/octet-stream",
          ...extraHeaders,
        },
        body,
      });
    } else {
      response = await post({
        method: "POST",
        headers: {
          "X-Tyller-Remote": "1",
          "Content-Type": "application/json",
          ...extraHeaders,
        },
        body: JSON.stringify({
          session: session.id,
          cmd,
          args: args ?? {},
        }),
      });
    }

    const contentType = response.headers.get("content-type") ?? "";
    if (!response.ok) {
      // Preserve JSON error objects (`{ code, message }`) so callers can
      // classify stale/expired/denied results without losing the code.
      const text = await response.text().catch(() => "");
      let parsed: unknown;
      try {
        parsed = text ? (JSON.parse(text) as unknown) : null;
      } catch {
        parsed = null;
      }
      if (parsed !== null && typeof parsed === "object") {
        const code = errorCodeOf(parsed);
        if (
          response.status === 401 ||
          code === "unauthenticated" ||
          code === "session_superseded"
        ) {
          options.onSessionLost?.();
        } else if (code === "grant_changed" || code === "unassigned") {
          options.onAccessLost?.(code);
        }
        throw parsed;
      }
      if (isSessionLost(response.status, text)) options.onSessionLost?.();
      throw new Error(text || `${cmd} failed (HTTP ${response.status})`);
    }
    if (contentType.includes("application/octet-stream")) {
      return response.arrayBuffer();
    }
    if (contentType.includes("application/json")) {
      return response.json();
    }
    return response.text();
  }

  function convertFileSrc(filePath: string, protocol = "asset"): string {
    const session = options.getSession();
    return `/scheme/${encodeURIComponent(protocol)}/${encodeURIComponent(
      session.id,
    )}/${encodeURIComponent(filePath)}`;
  }

  const tauriInternals: TauriInternalsLike = {
    invoke,
    transformCallback,
    unregisterCallback,
    runCallback,
    callbacks,
    convertFileSrc,
    metadata,
    plugins: {
      path: {
        sep: "/",
        delimiter: ":",
      },
    },
  };

  const eventPluginInternals: TauriEventPluginInternalsLike = {
    unregisterListener(event: string, eventId: number): void {
      void invoke("plugin:event|unlisten", { event, eventId }).catch(() => {});
    },
  };

  return { tauriInternals, eventPluginInternals };
}
