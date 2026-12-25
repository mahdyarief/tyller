/**
 * Where a table export lands. Desktop: beside the document, never
 * overwriting (` (2)`, ` (3)`… when the name exists). Browser `/app`: the
 * phone's own download. The pure name helpers live here so they can be
 * tested without Tauri.
 */

export type ExportKind = "csv" | "md" | "png";

export const EXPORT_EXTENSIONS: Record<ExportKind, string> = {
  csv: "csv",
  md: "md",
  png: "png",
};

/** `<doc name>-table-<n>.<ext>` from a document path. */
export function exportBaseName(docPath: string, tableIndex: number): string {
  const file = docPath.split(/[\\/]/).pop() ?? docPath;
  const dot = file.lastIndexOf(".");
  const stem = dot > 0 ? file.slice(0, dot) : file;
  return `${stem}-table-${tableIndex}`;
}

export function exportFileName(
  docPath: string,
  tableIndex: number,
  kind: ExportKind,
): string {
  return `${exportBaseName(docPath, tableIndex)}.${EXPORT_EXTENSIONS[kind]}`;
}

/** The next free sibling: the plain name, then `" (2)"`, `" (3)"`… */
export function nextFreeName(
  base: string,
  ext: string,
  exists: (name: string) => boolean,
): string {
  const plain = `${base}.${ext}`;
  if (!exists(plain)) return plain;
  for (let n = 2; n < 10000; n += 1) {
    const candidate = `${base} (${n}).${ext}`;
    if (!exists(candidate)) return candidate;
  }
  throw new Error("Could not find a free file name");
}

/** Splits a full path into its folder (with separator) and file name. */
export function splitDir(path: string): { dir: string; name: string } {
  const at = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  if (at < 0) return { dir: "", name: path };
  return { dir: path.slice(0, at + 1), name: path.slice(at + 1) };
}
