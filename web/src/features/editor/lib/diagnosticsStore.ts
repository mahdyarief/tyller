// Every open editor's diagnostics, by file, for the sidebar Problems panel
// and its rail badge. An editor publishes on each change of its lint state
// and clears its file when it closes. Scoped publishes also index by
// host/space/tab/path so control clients can page one file's diagnostics.
import { createRoot, createSignal } from "solid-js";

export type DiagnosticItem = {
  severity: "error" | "warning" | "info";
  message: string;
  line: number;
  column: number;
};

export type FileDiagnostics = {
  errors: number;
  warnings: number;
  items: DiagnosticItem[];
};

export type DiagnosticsScope = {
  spaceId: string;
  tabId: number;
  host: string;
};

export type DiagnosticsPage = {
  status: "not_analyzed" | "stale" | "ok";
  revision?: number;
  items: DiagnosticItem[];
  nextOffset?: number;
};

const MAX_PAGE_BYTES = 24 * 1024;
const NEXT_OFFSET_PREFIX_BYTES = 14; // `,"nextOffset":`
const encoder = new TextEncoder();

type ScopedEntry = {
  revision: number;
  path: string;
  items: DiagnosticItem[];
};

const scoped = new Map<string, ScopedEntry>();
// A single sequence keeps reopened files distinct without retaining closed paths.
let nextRevision = 0;

function scopedKey(scope: DiagnosticsScope, path: string): string {
  return JSON.stringify([scope.host, scope.spaceId, scope.tabId, path]);
}

function jsonBytes(value: unknown): number {
  return encoder.encode(JSON.stringify(value)).length;
}

const [byPath, setByPath] = createRoot(() =>
  createSignal<Readonly<Record<string, FileDiagnostics>>>({}),
);

export const diagnosticsByPath = byPath;

function updateByPath(path: string, items: DiagnosticItem[]): void {
  let errors = 0;
  let warnings = 0;
  for (const item of items) {
    if (item.severity === "error") errors++;
    else if (item.severity === "warning") warnings++;
  }
  setByPath((all) => {
    if (!items.length) {
      if (!(path in all)) return all;
      const { [path]: _, ...rest } = all;
      return rest;
    }
    return { ...all, [path]: { errors, warnings, items } };
  });
}

export function publishDiagnostics(
  path: string,
  items: DiagnosticItem[],
  scope?: DiagnosticsScope,
): void {
  updateByPath(path, items);
  if (!scope) return;
  const key = scopedKey(scope, path);
  const revision = ++nextRevision;
  scoped.set(key, { revision, path, items: items.slice() });
}

export function clearDiagnostics(path: string, scope?: DiagnosticsScope): void {
  updateByPath(path, []);
  if (scope) {
    scoped.delete(scopedKey(scope, path));
    return;
  }
  for (const [key, entry] of scoped) {
    if (entry.path === path) scoped.delete(key);
  }
}

export function readDiagnostics(
  scope: DiagnosticsScope,
  path: string,
  offset = 0,
  revision?: number,
): DiagnosticsPage {
  const entry = scoped.get(scopedKey(scope, path));
  if (!entry) return { status: "not_analyzed", items: [] };
  if (revision !== undefined && revision !== entry.revision) {
    return { status: "stale", revision: entry.revision, items: [] };
  }

  const total = entry.items.length;
  const start = Number.isFinite(offset) ? Math.max(0, Math.floor(offset)) : 0;
  if (start >= total) {
    return { status: "ok", revision: entry.revision, items: [] };
  }

  const emptyBytes = jsonBytes({
    status: "ok",
    revision: entry.revision,
    items: [],
  });
  const page: DiagnosticItem[] = [];
  let pageBytes = emptyBytes;
  let index = start;
  let nextOffset: number | undefined;

  while (index < total) {
    const item = entry.items[index];
    const itemBytes = jsonBytes(item);
    const candidateNext = index + 1 < total ? index + 1 : undefined;
    const suffixBytes =
      candidateNext === undefined
        ? 0
        : NEXT_OFFSET_PREFIX_BYTES + String(candidateNext).length;
    const separatorBytes = page.length === 0 ? 0 : 1;
    if (
      pageBytes + separatorBytes + itemBytes + suffixBytes <=
      MAX_PAGE_BYTES
    ) {
      page.push(item);
      pageBytes += separatorBytes + itemBytes;
      index++;
      nextOffset = index < total ? index : undefined;
      continue;
    }
    if (page.length === 0) {
      // A single oversized item still occupies a page; only its message shrinks.
      const truncated = truncateItem(
        item,
        (candidate) =>
          emptyBytes + jsonBytes(candidate) + suffixBytes <= MAX_PAGE_BYTES,
      );
      page.push(truncated);
      index++;
      nextOffset = index < total ? index : undefined;
    } else {
      nextOffset = index;
    }
    break;
  }

  const result: DiagnosticsPage = {
    status: "ok",
    revision: entry.revision,
    items: page,
  };
  if (nextOffset !== undefined) result.nextOffset = nextOffset;
  return result;
}

function safePrefix(value: string, length: number): string {
  if (length <= 0) return "";
  if (length >= value.length) return value;
  let end = length;
  const last = value.charCodeAt(end - 1);
  if (last >= 0xd800 && last <= 0xdbff) end--; // never split a surrogate pair
  return value.slice(0, end);
}

function truncateItem(
  item: DiagnosticItem,
  fits: (item: DiagnosticItem) => boolean,
): DiagnosticItem {
  let lo = 0;
  let hi = item.message.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (fits({ ...item, message: safePrefix(item.message, mid) })) lo = mid;
    else hi = mid - 1;
  }
  return { ...item, message: safePrefix(item.message, lo) };
}

/** Errors plus warnings across every file. */
export function problemCount(
  all: Readonly<Record<string, FileDiagnostics>>,
): number {
  let total = 0;
  for (const counts of Object.values(all))
    total += counts.errors + counts.warnings;
  return total;
}
