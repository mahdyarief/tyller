/**
 * A loopback server address a terminal printed, such as Vite's
 * `Local: http://localhost:5173/`. Reported to the app through the session's
 * `onDevServer` callback (integration enriches it with the space); the
 * scanner itself keeps no store.
 */
export type DevServerHit = {
  readonly port: number;
  readonly url: string;
};

/** A loopback URL with a port. 0.0.0.0 and [::] are how servers say "all". */
const LOOPBACK_URL =
  /\b(https?):\/\/(localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\]):(\d{1,5})(?!\d|\.\d)([/?#][^\s'"<>`)\]]*)?/gi;

/** CSI, OSC (up to BEL or ST), and two-character escapes. */
const ESCAPES =
  /\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]/g;

/** Longest line kept waiting for its end before it is scanned as it is. */
const MAX_PENDING = 4096;

/** Finds loopback server addresses in text with escapes already removed. */
export function findLoopbackUrls(text: string): DevServerHit[] {
  const found: DevServerHit[] = [];
  for (const m of text.matchAll(LOOPBACK_URL)) {
    const port = Number(m[3]);
    if (port < 1 || port > 65535) continue;
    const rawHost = m[2].toLowerCase();
    const host =
      rawHost === "0.0.0.0" || rawHost === "[::]" ? "localhost" : rawHost;
    // Sentence punctuation after a URL is not part of it.
    const path = (m[4] ?? "/").replace(/[.,;:!]+$/, "") || "/";
    found.push({ port, url: `${m[1].toLowerCase()}://${host}:${port}${path}` });
  }
  return found;
}

/**
 * Reads a terminal's output as it arrives and returns the loopback addresses
 * on each line once the line is complete, so an address split across chunks
 * is read whole. Colors inside an address (Vite bolds the port) are removed
 * first.
 */
export class DevServerUrlScanner {
  private readonly decoder = new TextDecoder();
  private pending = "";

  push(bytes: Uint8Array): DevServerHit[] {
    const text = this.pending + this.decoder.decode(bytes, { stream: true });
    const end = Math.max(text.lastIndexOf("\n"), text.lastIndexOf("\r"));
    let complete: string;
    if (end >= 0) {
      complete = text.slice(0, end);
      this.pending = text.slice(end + 1);
    } else {
      complete = "";
      this.pending = text;
    }
    if (this.pending.length > MAX_PENDING) {
      complete += this.pending;
      this.pending = "";
    }
    // Most output has no address at all; skip the work for it.
    if (!complete.includes("://") && !complete.includes("\x1b")) return [];
    return findLoopbackUrls(complete.replace(ESCAPES, ""));
  }
}

/** Addresses kept per terminal; a server prints a handful at most. */
export const MAX_DEV_SERVERS_PER_TERMINAL = 6;
