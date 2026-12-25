// Row 112: transfer menu rules (ported from React transferMenu.ts).
export type TransferTarget = { path: string; isDir: boolean } | null;
export function uploadTargetDir(rootPath: string | null, target: TransferTarget, parent: (p: string, r: string) => string): string | null {
  if (!rootPath) return null;
  if (!target) return rootPath;
  return target.isDir ? target.path : parent(target.path, rootPath);
}
export function downloadMenuItem(remote: boolean, target: TransferTarget, batch: boolean): "file" | "zip" | null {
  if (!remote || !target) return null;
  return batch || target.isDir ? "zip" : "file";
}
export function showsUploadItems(remote: boolean, target: TransferTarget): boolean {
  if (!remote) return false;
  return target === null || target.isDir;
}
export function isZipPath(path: string): boolean { return /\.zip$/i.test(path); }
