import {
  isAllowedPreviewUrl as allowedWebUrl,loopbackPreviewOrigin, 
  remoteProxyUrl as remoteProxyUrlBase
} from "@/features/preview/lib/previewUrl";
import { isRemoteRuntime } from "@/lib/remoteRuntime";

export function remoteProxyUrl(rawUrl: string): string {
  return remoteProxyUrlBase(rawUrl);
}

export function isAllowedPreviewUrl(raw: string): boolean {
  if (isRemoteRuntime() && raw.startsWith("/proxy/")) return true;
  if (!allowedWebUrl(raw)) return false;
  // The Solid shell also registers a state-stream origin on WebView2.
  return new URL(raw).hostname.replace(/\.$/, "") !== "tyller-state.localhost";
}

/** A server on this computer that refuses the connection: its frame would only
 * be blank. A slow one counts as reachable, and so does any public site. */
export async function previewUnreachable(url: string): Promise<boolean> {
  const address = remoteProxyUrl(url);
  const proxied = address.startsWith("/proxy/");
  if (!proxied && !loopbackPreviewOrigin(url)) return false;
  try {
    const response = await fetch(address, {
      cache: "no-store",
      signal: AbortSignal.timeout(4000),
      ...(proxied ? { redirect: "manual" } : { mode: "no-cors" }),
    });
    void response.body?.cancel();
    return proxied && response.headers.has("x-tyller-proxy");
  } catch (error) {
    return (error as Error).name !== "TimeoutError";
  }
}
