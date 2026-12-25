import { invoke } from "@tauri-apps/api/core";
import type { WorkspaceEnv } from "@/core/commands";

/** Downloads a file the terminal produced. Session-scoped like upload. */
export async function downloadFile(
  name: string,
  sessionId: string,
  fetchFn: typeof fetch = globalThis.fetch.bind(globalThis),
): Promise<Blob> {
  const res = await fetchFn(`/api/app/download/${encodeURIComponent(name)}?session=${encodeURIComponent(sessionId)}`, {
    headers: { "X-Tyller-Remote": "1", "X-Tyller-Session": sessionId },
    credentials: "same-origin",
  });
  if (!res.ok) throw new Error(`Download failed (${res.status})`);
  return res.blob();
}

/** Triggers a browser save for a downloaded blob; caller revokes the URL. */
export function saveBlob(blob: Blob, name: string): string {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  return url;
}

// ── Web download flow equivalent to React (fs_download_grant) ────────────

export type DownloadGrant = {
  token: string;
  /** Cosmetic: the browser's download list and "Save as" show it. */
  name: string;
  kind: "file" | "zip";
};

/** The download URL. The token decides what is sent; only `name` is cosmetic. */
export function downloadHref(token: string, name: string): string {
  return `/api/app/download/${encodeURIComponent(token)}/${encodeURIComponent(name)}`;
}

/**
 * Downloads one file, one folder, or a selection. The host answers a file as
 * itself and anything else as one zip. Only the browser runtime may call this.
 * Mirrors React's `downloadPaths`: ask the host for a one-time grant, then
 * navigate so the browser streams to disk (no full-file memory hold).
 */
export async function downloadPaths(
  paths: readonly string[],
  workspace?: WorkspaceEnv,
): Promise<DownloadGrant> {
  const grant = await invoke<DownloadGrant>("fs_download_grant", {
    paths: [...paths],
    workspace,
  });
  const anchor = document.createElement("a");
  anchor.href = downloadHref(grant.token, grant.name);
  anchor.download = grant.name;
  anchor.style.display = "none";
  document.body.appendChild(anchor);
  anchor.click();
  document.body.removeChild(anchor);
  return grant;
}
