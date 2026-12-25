/**
 * What a browser is about to upload: relative paths, sizes and blobs, plus the
 * folders to create (dropping a folder keeps its empty folders; the folder
 * picker cannot).
 */

export type UploadPlanFile = {
  /** `/`-separated, relative, no leading or trailing slash. */
  path: string;
  size: number;
  blob: Blob;
};

export type UploadPlan = {
  files: UploadPlanFile[];
  /** Every folder, including empty ones. */
  dirs: string[];
};

/**
 * A dropped entry, already resolved: a directory's presence (which is all an
 * empty folder needs) or a file's path and contents.
 */
export type DroppedEntry =
  | { kind: "file"; path: string; file: File }
  | { kind: "dir"; path: string };

/** Slash-separated, without `.` segments or empty ones. */
export function normalizeRelativePath(path: string): string {
  return path
    .replace(/\\/g, "/")
    .split("/")
    .filter((segment) => segment !== "" && segment !== ".")
    .join("/");
}

function parentsOf(path: string): string[] {
  const segments = path.split("/");
  const parents: string[] = [];
  for (let end = 1; end < segments.length; end += 1) {
    parents.push(segments.slice(0, end).join("/"));
  }
  return parents;
}

/**
 * The folder/file pickers' plan. Each `File` keeps its `webkitRelativePath`
 * (a folder picker's tree); folders are added so an implied tree exists even
 * before its files land. An empty folder cannot come from the picker.
 */
export function planFromFiles(files: readonly File[]): UploadPlan {
  const dirs = new Set<string>();
  const planFiles: UploadPlanFile[] = [];
  for (const file of files) {
    const relative =
      (file as File & { webkitRelativePath?: string }).webkitRelativePath ||
      file.name;
    const path = normalizeRelativePath(relative);
    if (!path) continue;
    planFiles.push({ path, size: file.size, blob: file });
    for (const parent of parentsOf(path)) dirs.add(parent);
  }
  return { files: planFiles, dirs: [...dirs].sort() };
}

/** A drop's plan: every file and every folder, the empty ones included. */
export function planFromEntries(entries: readonly DroppedEntry[]): UploadPlan {
  const files: UploadPlanFile[] = [];
  const dirs = new Set<string>();
  for (const entry of entries) {
    const path = normalizeRelativePath(entry.path);
    if (!path) continue;
    if (entry.kind === "dir") {
      dirs.add(path);
    } else {
      files.push({ path, size: entry.file.size, blob: entry.file });
      for (const parent of parentsOf(path)) dirs.add(parent);
    }
  }
  return { files, dirs: [...dirs].sort() };
}
