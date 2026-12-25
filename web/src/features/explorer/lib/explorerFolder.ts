import { createSignal } from "solid-js";

/**
 * The folder the file explorer is on, for the status bar's storage figures:
 * the one selected folder, otherwise the folder the explorer has open.
 */
export function focusedFolder(
  root: string | null,
  selected: ReadonlySet<string>,
  isDir: (path: string) => boolean,
): string | null {
  if (!root) return null;
  if (selected.size === 1) {
    const [only] = selected;
    if (isDir(only)) return only;
  }
  return root;
}

const [explorerFolder, setExplorerFolder] = createSignal<string | null>(null);

export { explorerFolder, setExplorerFolder };
