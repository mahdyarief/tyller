import { commands } from "@/core/bindings";
import { isTauri } from "@tauri-apps/api/core";
import { downloadDir, join } from "@tauri-apps/api/path";
import { isRemoteRuntime } from "./remoteRuntime";

export function downloadBlob(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/**
 * Saves a text among the downloads and says where. In a browser that is a
 * download. A desktop window writes the file itself, as the macOS one ignores
 * downloads; the caller gives a name that no other file has.
 */
export async function saveText(text: string, filename: string, type: string) {
  if (isTauri() && !isRemoteRuntime()) {
    const path = await join(await downloadDir(), filename);
    await commands.fsWriteFile(path, text, null, null);
    return path;
  }
  downloadBlob(new Blob([text], { type: `${type};charset=utf-8` }), filename);
  return filename;
}
