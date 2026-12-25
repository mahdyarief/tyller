/**
 * `EventSource` over a `fetch`, so a page's event streams can ride the
 * socket transport instead of each holding a connection. It keeps the
 * browser's rules: a refused stream (not 200 + text/event-stream) closes for
 * good; a dropped one reconnects after `retry` ms.
 */

const CONNECTING = 0;
const OPEN = 1;
const CLOSED = 2;
const DEFAULT_RETRY_MS = 3000;

export class FetchEventSource extends EventTarget {
  static readonly CONNECTING = CONNECTING;
  static readonly OPEN = OPEN;
  static readonly CLOSED = CLOSED;
  readonly CONNECTING = CONNECTING;
  readonly OPEN = OPEN;
  readonly CLOSED = CLOSED;
  readonly url: string;
  readonly withCredentials = false;
  readyState: number = CONNECTING;
  onopen: ((ev: Event) => unknown) | null = null;
  onmessage: ((ev: MessageEvent) => unknown) | null = null;
  onerror: ((ev: Event) => unknown) | null = null;

  private readonly fetchFn: typeof fetch;
  private abort: AbortController | null = null;
  private retryMs = DEFAULT_RETRY_MS;
  private lastEventId = "";
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(url: string | URL, fetchFn: typeof fetch) {
    super();
    this.url = String(url);
    this.fetchFn = fetchFn;
    void this.connect();
  }

  close(): void {
    this.readyState = CLOSED;
    this.abort?.abort();
    if (this.timer) clearTimeout(this.timer);
  }

  private emit(event: Event): void {
    const handler =
      event.type === "open"
        ? this.onopen
        : event.type === "error"
          ? this.onerror
          : event.type === "message"
            ? this.onmessage
            : null;
    handler?.call(this, event as MessageEvent);
    this.dispatchEvent(event);
  }

  private fail(): void {
    if (this.readyState === CLOSED) return;
    this.readyState = CLOSED;
    this.emit(new Event("error"));
  }

  private retry(): void {
    if (this.readyState === CLOSED) return;
    this.readyState = CONNECTING;
    this.emit(new Event("error"));
    if (this.readyState === CLOSED) return; // closed by the error handler
    this.timer = setTimeout(() => void this.connect(), this.retryMs);
  }

  private async connect(): Promise<void> {
    if (this.readyState === CLOSED) return;
    const abort = new AbortController();
    this.abort = abort;
    const headers: Record<string, string> = { Accept: "text/event-stream" };
    if (this.lastEventId) headers["Last-Event-ID"] = this.lastEventId;
    let response: Response;
    try {
      response = await this.fetchFn(this.url, {
        headers,
        cache: "no-store",
        signal: abort.signal,
      });
    } catch {
      this.retry();
      return;
    }
    const type = response.headers.get("content-type") ?? "";
    if (!response.ok || !type.startsWith("text/event-stream") || !response.body) {
      void response.body?.cancel().catch(() => {});
      this.fail();
      return;
    }
    if (this.readyState === CLOSED) {
      void response.body.cancel().catch(() => {});
      return;
    }
    this.readyState = OPEN;
    this.emit(new Event("open"));
    const parser = createEventStreamParser((event) => {
      if (event.retry !== undefined) this.retryMs = event.retry;
      if (event.id !== undefined) this.lastEventId = event.id;
      if (event.data === undefined || this.readyState === CLOSED) return;
      this.emit(
        new MessageEvent(event.type || "message", {
          data: event.data,
          lastEventId: this.lastEventId,
        }),
      );
    });
    try {
      const reader = response.body.getReader();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        parser(value);
      }
    } catch {
      // Dropped: reconnect below, as a browser does.
    }
    this.retry();
  }
}

export type ParsedEvent = {
  type: string;
  data?: string;
  id?: string;
  retry?: number;
};

/** The text/event-stream format, fed in arbitrary chunks. */
export function createEventStreamParser(
  onEvent: (event: ParsedEvent) => void,
): (chunk: Uint8Array) => void {
  const decoder = new TextDecoder();
  let buffer = "";
  let type = "";
  let data: string[] = [];
  let id: string | undefined;
  let retry: number | undefined;

  function line(text: string): void {
    if (text === "") {
      if (data.length || id !== undefined || retry !== undefined) {
        onEvent({
          type,
          data: data.length ? data.join("\n") : undefined,
          id,
          retry,
        });
      }
      type = "";
      data = [];
      id = undefined;
      retry = undefined;
      return;
    }
    if (text.startsWith(":")) return;
    const colon = text.indexOf(":");
    const field = colon < 0 ? text : text.slice(0, colon);
    let value = colon < 0 ? "" : text.slice(colon + 1);
    if (value.startsWith(" ")) value = value.slice(1);
    if (field === "event") type = value;
    else if (field === "data") data.push(value);
    else if (field === "id" && !value.includes("\0")) id = value;
    else if (field === "retry" && /^\d+$/.test(value)) retry = Number(value);
  }

  return (chunk) => {
    buffer += decoder.decode(chunk, { stream: true });
    for (;;) {
      const match = /\r\n|\r|\n/.exec(buffer);
      // A lone \r at the end may be the first half of \r\n.
      if (!match || (match[0] === "\r" && match.index === buffer.length - 1)) break;
      line(buffer.slice(0, match.index));
      buffer = buffer.slice(match.index + match[0].length);
    }
  };
}
