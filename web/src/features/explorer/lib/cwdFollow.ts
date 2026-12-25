// Row 90: explorer follows terminal `cd` only inside the space root.
// Pure rule, ported from React useWorkspaceCwd isWithinRoot, hardened:
// prefix-only siblings (/root2 vs /root) and missing/stale input never follow.

function normalize(path: string): string {
  const slashed = path.replace(/\\/g, "/");
  const trimmed = slashed.length > 1 ? slashed.replace(/\/+$/, "") : slashed;
  return /^[a-z]:/i.test(trimmed) ? trimmed.toLowerCase() : trimmed;
}

export function isWithinRoot(path: string | null | undefined, root: string | null | undefined): boolean {
  if (!path || !root) return false;
  const p = normalize(path);
  const r = normalize(root);
  if (!p || !r) return false;
  if (p === r) return true;
  const base = r.endsWith("/") ? r : `${r}/`;
  return p.startsWith(base);
}

/**
 * The folder the explorer shows: the active (or last) terminal's folder while
 * it is inside the Space root, so `cd` moves the explorer; the root otherwise.
 * Without a Space root, the terminal's folder.
 */
export function explorerViewRoot(
  cwd: string | null | undefined,
  spaceRoot: string | null | undefined,
): string | null {
  if (!spaceRoot) return cwd ?? null;
  if (!cwd || !isWithinRoot(cwd, spaceRoot)) return spaceRoot;
  // `cd ..` past a folder's own spelling (slash, drive case) is still the root.
  return isWithinRoot(spaceRoot, cwd) ? spaceRoot : cwd;
}
