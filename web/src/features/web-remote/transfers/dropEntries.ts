/**
 * Reads a browser file drop into entries, folders included.
 *
 * `webkitGetAsEntry()` must be called for every item before the first `await`:
 * Chromium empties `dataTransfer.items` once the drop event returns. After
 * that, directories are read with `readEntries()`, which Chromium answers at
 * most 100 entries at a time, so it is looped until a batch comes back empty.
 */

import {
  type DroppedEntry,
  normalizeRelativePath,
} from "./uploadPlan";

/** The parts of the File and Directory Entries API this needs, so a test can
 * pass a plain object. */
export type EntryLike = {
  isFile: boolean;
  isDirectory: boolean;
  name: string;
  file?: (
    success: (file: File) => void,
    error?: (error: unknown) => void,
  ) => void;
  createReader?: () => ReaderLike;
};

export type ReaderLike = {
  readEntries: (
    success: (entries: EntryLike[]) => void,
    error?: (error: unknown) => void,
  ) => void;
};

export type DropItemLike = {
  webkitGetAsEntry?: () => EntryLike | null;
};

export type DataTransferLike = {
  items?: ArrayLike<DropItemLike>;
  files?: ArrayLike<File>;
};

function readBatch(reader: ReaderLike): Promise<EntryLike[]> {
  return new Promise((resolve, reject) => {
    reader.readEntries(resolve, reject);
  });
}

/** Every entry, `readEntries()` called again until it returns none. */
export async function readAllEntries(reader: ReaderLike): Promise<EntryLike[]> {
  const all: EntryLike[] = [];
  for (;;) {
    const batch = await readBatch(reader);
    if (batch.length === 0) return all;
    all.push(...batch);
  }
}

function fileOf(entry: EntryLike): Promise<File> {
  return new Promise((resolve, reject) => {
    if (!entry.file) {
      reject(new Error(`cannot read ${entry.name}`));
      return;
    }
    entry.file(resolve, reject);
  });
}

async function walkEntry(
  entry: EntryLike,
  path: string,
  out: DroppedEntry[],
): Promise<void> {
  if (entry.isFile) {
    out.push({ kind: "file", path, file: await fileOf(entry) });
    return;
  }
  if (!entry.isDirectory) return;
  out.push({ kind: "dir", path });
  const reader = entry.createReader?.();
  if (!reader) return;
  for (const child of await readAllEntries(reader)) {
    await walkEntry(child, `${path}/${child.name}`, out);
  }
}

/**
 * One drop's entries: a folder arrives with its tree and its empty folders.
 * Files without entries (older or synthetic drops) still arrive, flat.
 */
export async function collectDropEntries(
  dataTransfer: DataTransferLike,
): Promise<DroppedEntry[]> {
  const items = dataTransfer.items ? Array.from(dataTransfer.items) : [];
  const roots = items
    .map((item) => item.webkitGetAsEntry?.() ?? null)
    .filter((entry): entry is EntryLike => entry !== null);
  const out: DroppedEntry[] = [];
  if (roots.length === 0) {
    for (const file of Array.from(dataTransfer.files ?? [])) {
      out.push({
        kind: "file",
        path: normalizeRelativePath(file.name),
        file,
      });
    }
    return out;
  }
  for (const entry of roots) {
    await walkEntry(entry, entry.name, out);
  }
  return out;
}
