import { FetchEventSource } from "./fetchEventSource";
import { createSocketTransport, SOCKET_PATH } from "./socketFetch";

/**
 * Sends this page's Tyller requests and event streams over one WebSocket.
 * Call before anything captures `fetch` or opens an `EventSource`; code
 * that uses them stays as it is.
 */
export function installSocketTransport(): void {
  if (
    typeof WebSocket === "undefined" ||
    typeof location === "undefined" ||
    typeof EventSource === "undefined"
  ) {
    return;
  }
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  const transport = createSocketTransport({
    socketUrl: `${scheme}//${location.host}${SOCKET_PATH}`,
    origin: location.origin,
    makeSocket: (url) => new WebSocket(url),
    fallbackFetch: globalThis.fetch.bind(globalThis),
  });
  const NativeEventSource = globalThis.EventSource;
  class SocketEventSource {
    static readonly CONNECTING = 0;
    static readonly OPEN = 1;
    static readonly CLOSED = 2;
    constructor(url: string | URL, init?: EventSourceInit) {
      // A constructor may return another object: the caller gets that one.
      // biome-ignore lint/correctness/noConstructorReturn: see above
      return transport.carries(url)
        ? (new FetchEventSource(url, transport.fetch) as unknown as EventSource)
        : new NativeEventSource(url, init);
    }
  }
  globalThis.fetch = transport.fetch;
  globalThis.EventSource = SocketEventSource as unknown as typeof EventSource;
}
