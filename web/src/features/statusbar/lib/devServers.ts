// Row 162: dev-server URL detection (ported from React devServers.ts) + dedupe.
// B/I supply URLs via StatusBar `devServers` prop (from live terminal output
// only); this module only validates, dedupes and formats. No probes/network.
const LOOPBACK_URL = /\b(https?):\/\/(\[[^\]]+\]|[^\s/:]+):(\d+)(\/[^\s]*)?/gi;
const ESCAPES = /\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]/g;
const MAX_PENDING = 4096;
export type FoundDevServer = { port: number; url: string };
export function findLoopbackUrls(text: string): FoundDevServer[] {
  const found: FoundDevServer[] = [];
  for (const m of text.matchAll(LOOPBACK_URL)) {
    const port = Number(m[3]);
    if (port < 1 || port > 65535) continue;
    const raw = m[2].toLowerCase();
    const host = raw === "0.0.0.0" || raw === "[::]" ? "localhost" : raw;
    if (host !== "localhost" && host !== "127.0.0.1" && host !== "::1" && host !== "[::1]") continue;
    const hostOut = host === "::1" ? "[::1]" : host;
    const path = (m[4] ?? "/").replace(/[.,;:!]+$/, "") || "/";
    found.push({ port, url: `${m[1].toLowerCase()}://${hostOut}:${port}${path}` });
  }
  return found;
}
export class DevServerUrlScanner {
  private decoder = new TextDecoder();
  private pending = "";
  push(bytes: Uint8Array): FoundDevServer[] {
    const text = this.pending + this.decoder.decode(bytes, { stream: true });
    const end = Math.max(text.lastIndexOf("\n"), text.lastIndexOf("\r"));
    let complete: string;
    if (end >= 0) { complete = text.slice(0, end); this.pending = text.slice(end + 1); }
    else { complete = ""; this.pending = text; }
    if (this.pending.length > MAX_PENDING) { complete += this.pending; this.pending = ""; }
    if (!complete.includes("://") && !complete.includes("\x1b")) return [];
    return findLoopbackUrls(complete.replace(ESCAPES, ""));
  }
}
export type DevServer = { port: number; url: string; host: string | null };
/** Validate + dedupe by port+host (host: SSH host or null=local). Syntactic only. */
export function dedupeDevServers(input: readonly (string | DevServer)[]): DevServer[] {
  const out: DevServer[] = [];
  for (const item of input) {
    const raw = typeof item === "string" ? item : item.url;
    const host = typeof item === "string" ? null : item.host;
    const found = findLoopbackUrls(raw);
    const candidates = found.length ? found : (() => { try { const u = new URL(raw); const p = Number(u.port); return p >= 1 && p <= 65535 && (u.protocol === "http:" || u.protocol === "https:") ? [{ port: p, url: raw }] : []; } catch { return []; } })();
    for (const c of candidates) {
      if (!out.some((o) => o.port === c.port && o.host === host)) out.push({ port: c.port, url: c.url, host });
    }
  }
  return out;
}
export function devServerPortOf(url: string): number | null {
  const f = findLoopbackUrls(url)[0];
  return f ? f.port : null;
}
