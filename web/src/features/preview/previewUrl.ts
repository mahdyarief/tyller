import { isRemoteRuntime } from "@/lib/remoteRuntime";
import {
  isAllowedPreviewUrl as allowedWebUrl,
  remoteProxyUrl as remoteProxyUrlBase,
} from "@/features/preview/lib/previewUrl";

export function remoteProxyUrl(rawUrl: string): string {
  return remoteProxyUrlBase(rawUrl);
}

export function isAllowedPreviewUrl(raw: string): boolean {
  if (isRemoteRuntime() && raw.startsWith("/proxy/")) return true;
  if (!allowedWebUrl(raw)) return false;
  // The Solid shell also registers a state-stream origin on WebView2.
  return new URL(raw).hostname.replace(/\.$/, "") !== "tyller-state.localhost";
}
