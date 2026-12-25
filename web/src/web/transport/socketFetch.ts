/**
 * The page's requests to Tyller, carried on one WebSocket.
 *
 * Over plain HTTP a browser opens at most six connections to one host for
 * all its tabs together, and each Tyller page held two or more of them open
 * (event streams, the terminal's long poll). Requests queued behind those
 * could wait 30 s, past a handoff's deadline. On the socket a held request is
 * a number, not a connection. The server answers each one with the same
 * handler as before (`src-tauri/src/modules/web_remote/ws.rs`).
 *
 * When the socket cannot open (an older Tyller, an unpaired device) requests
 * go out as plain `fetch`es, as they always did.
 */

export const SOCKET_PATH = "/api/ws";

/** Mirrors `carries` in ws.rs: routes the server accepts on the socket. */
export function carriedPath(path: string): boolean {
  return (
    (path.startsWith("/api/") || path.startsWith("/scheme/")) &&
    path !== SOCKET_PATH &&
    path !== "/api/pair" &&
    !path.startsWith("/api/app/upload") &&
    !path.startsWith("/api/app/download/")
  );
}

type Pending = {
  method: string;
  resolve: (response: Response) => void;
  reject: (error: unknown) => void;
  controller: ReadableStreamDefaultController<Uint8Array> | null;
  answered: boolean;
};

type SocketFrame =
  | { t: "head"; id: number; status: number; headers: [string, string][] }
  | { t: "end"; id: number };

const UNSUPPORTED = Symbol("unsupported body");
const NULL_BODY_STATUS = new Set([101, 204, 205, 304]);
/** After a socket fails to open, requests use plain fetch this long. */
const RETRY_AFTER_MS = 5000;
/**
 * A socket can die without closing (a phone changing networks or sleeping):
 * requests then wait for nothing while the browser still calls it open. A
 * socket quiet this long is pinged, and one that does not answer within
 * PONG_TIMEOUT_MS is dropped, so the next request opens a new one.
 */
export const PING_AFTER_QUIET_MS = 15000;
export const PONG_TIMEOUT_MS = 10000;
const WATCHDOG_TICK_MS = 2500;

export type SocketTransportDeps = {
  socketUrl: string;
  origin: string;
  makeSocket: (url: string) => WebSocket;
  fallbackFetch: typeof fetch;
  now?: () => number;
};

export function createSocketTransport(deps: SocketTransportDeps): {
  fetch: typeof fetch;
  /** Whether `url` (absolute or page-relative) is carried. */
  carries: (url: string | URL) => boolean;
} {
  const now = deps.now ?? Date.now;
  const pending = new Map<number, Pending>();
  let nextId = 1;
  let opening: Promise<WebSocket | null> | null = null;
  let failedAt = Number.NEGATIVE_INFINITY;

  const lost = () => new TypeError("The connection to Tyller was lost.");

  function failAll(): void {
    for (const [, request] of pending) {
      if (!request.answered) request.reject(lost());
      else request.controller?.error(lost());
    }
    pending.clear();
  }

  function onFrame(data: unknown): void {
    if (typeof data === "string") {
      let frame: SocketFrame;
      try {
        frame = JSON.parse(data) as SocketFrame;
      } catch {
        return;
      }
      const request = pending.get(frame.id);
      if (!request) return;
      if (frame.t === "head") {
        request.answered = true;
        const nullBody =
          request.method === "HEAD" || NULL_BODY_STATUS.has(frame.status);
        const body = nullBody
          ? null
          : new ReadableStream<Uint8Array>({
              start(controller) {
                request.controller = controller;
              },
              cancel() {
                pending.delete(frame.id);
                send({ t: "cancel", id: frame.id });
              },
            });
        request.resolve(
          new Response(body, { status: frame.status, headers: frame.headers }),
        );
      } else if (frame.t === "end") {
        pending.delete(frame.id);
        try {
          request.controller?.close();
        } catch {
          // The reader already cancelled it.
        }
      }
      return;
    }
    if (data instanceof ArrayBuffer && data.byteLength >= 4) {
      const id = new DataView(data).getUint32(0);
      try {
        pending.get(id)?.controller?.enqueue(new Uint8Array(data, 4));
      } catch {
        // The reader already cancelled it.
      }
    }
  }

  let socket: WebSocket | null = null;
  let lastFrameAt = 0;
  let pingSentAt: number | null = null;
  let watchdog: ReturnType<typeof setInterval> | null = null;

  function ping(): void {
    if (socket?.readyState !== 1 || pingSentAt !== null) return;
    pingSentAt = now();
    socket.send(JSON.stringify({ t: "ping" }));
  }

  function checkAlive(): void {
    const ws = socket;
    if (!ws) return;
    if (pingSentAt !== null) {
      if (now() - pingSentAt >= PONG_TIMEOUT_MS) drop(ws);
    } else if (now() - lastFrameAt >= PING_AFTER_QUIET_MS) {
      ping();
    }
  }

  /** Gives up on a socket that stopped answering. */
  function drop(ws: WebSocket): void {
    if (socket === ws) socket = null;
    stopWatchdog();
    try {
      ws.close();
    } catch {
      // Already closing.
    }
    failAll();
  }

  function stopWatchdog(): void {
    if (watchdog !== null) clearInterval(watchdog);
    watchdog = null;
    pingSentAt = null;
  }

  // Back from sleep or a network change: find out now, not after the quiet.
  if (typeof window !== "undefined" && typeof document !== "undefined") {
    const wake = () => {
      if (document.visibilityState === "visible") ping();
    };
    document.addEventListener("visibilitychange", wake);
    window.addEventListener("online", wake);
  }

  function send(frame: object): void {
    if (socket?.readyState === 1) socket.send(JSON.stringify(frame));
  }

  function open(): Promise<WebSocket | null> {
    if (socket?.readyState === 1) return Promise.resolve(socket);
    if (opening) return opening;
    if (now() - failedAt < RETRY_AFTER_MS) return Promise.resolve(null);
    opening = new Promise((resolve) => {
      let ws: WebSocket;
      try {
        ws = deps.makeSocket(deps.socketUrl);
      } catch {
        failedAt = now();
        opening = null;
        resolve(null);
        return;
      }
      ws.binaryType = "arraybuffer";
      let opened = false;
      ws.onopen = () => {
        opened = true;
        socket = ws;
        opening = null;
        lastFrameAt = now();
        stopWatchdog();
        watchdog = setInterval(checkAlive, WATCHDOG_TICK_MS);
        resolve(ws);
      };
      ws.onmessage = (event) => {
        if (socket === ws) {
          lastFrameAt = now();
          pingSentAt = null;
        }
        onFrame(event.data);
      };
      ws.onclose = () => {
        if (!opened) {
          failedAt = now();
          opening = null;
          resolve(null);
          return;
        }
        // A socket the watchdog dropped has already failed its requests.
        if (socket !== ws) return;
        socket = null;
        stopWatchdog();
        failAll();
      };
    });
    return opening;
  }

  function carries(url: string | URL): boolean {
    const parsed = new URL(String(url), deps.origin);
    return parsed.origin === deps.origin && carriedPath(parsed.pathname);
  }

  async function socketFetch(
    input: RequestInfo | URL,
    init?: RequestInit,
  ): Promise<Response> {
    const request = input instanceof Request ? input : null;
    const url = new URL(request ? request.url : String(input), deps.origin);
    const method = (init?.method ?? request?.method ?? "GET").toUpperCase();
    if (
      url.origin !== deps.origin ||
      !carriedPath(url.pathname) ||
      !["GET", "HEAD", "POST"].includes(method)
    ) {
      return deps.fallbackFetch(input, init);
    }
    const signal = init?.signal ?? request?.signal ?? null;
    const rawBody =
      init?.body !== undefined
        ? init.body
        : request && method === "POST"
          ? await request.clone().arrayBuffer()
          : null;
    const body = await encodeBody(rawBody);
    if (body === UNSUPPORTED) return deps.fallbackFetch(input, init);
    const ws = await open();
    if (!ws) return deps.fallbackFetch(input, init);
    if (signal?.aborted) throw abortError(signal);

    const headers = new Headers(init?.headers ?? request?.headers);
    if (typeof rawBody === "string" && !headers.has("content-type")) {
      headers.set("content-type", "text/plain;charset=UTF-8");
    }
    const id = nextId++;
    return new Promise<Response>((resolve, reject) => {
      const entry: Pending = {
        method,
        resolve,
        reject,
        controller: null,
        answered: false,
      };
      pending.set(id, entry);
      signal?.addEventListener(
        "abort",
        () => {
          if (!pending.has(id)) return;
          pending.delete(id);
          send({ t: "cancel", id });
          const error = abortError(signal);
          if (!entry.answered) reject(error);
          else entry.controller?.error(error);
        },
        { once: true },
      );
      send({
        t: "req",
        id,
        method,
        path: url.pathname + url.search,
        headers: [...headers.entries()],
        ...(body === null ? {} : { body }),
      });
    });
  }

  return { fetch: socketFetch as typeof fetch, carries };
}

function abortError(signal: AbortSignal): unknown {
  return signal.reason ?? new DOMException("The request was aborted.", "AbortError");
}

async function encodeBody(
  body: BodyInit | null | undefined,
): Promise<string | null | typeof UNSUPPORTED> {
  if (body === null || body === undefined) return null;
  let bytes: Uint8Array;
  if (typeof body === "string") bytes = new TextEncoder().encode(body);
  else if (body instanceof URLSearchParams)
    bytes = new TextEncoder().encode(body.toString());
  else if (body instanceof ArrayBuffer) bytes = new Uint8Array(body);
  else if (ArrayBuffer.isView(body))
    bytes = new Uint8Array(body.buffer, body.byteOffset, body.byteLength);
  else if (typeof Blob !== "undefined" && body instanceof Blob)
    bytes = new Uint8Array(await body.arrayBuffer());
  else return UNSUPPORTED;
  return toBase64(bytes);
}

export function toBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}
