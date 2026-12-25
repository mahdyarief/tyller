/** Tab ids that should mount in split mode on next render. */
export const pendingSplitTabs = new Set<number>();

/** Tab ids that are currently in split mode, kept across remounts so the
 *  choice survives switching tabs (React stores markdownView on the tab). */
export const splitTabs = new Set<number>();

/** Source line to open in the editor when a markdown tab switches view. */
export const pendingSplitLine = new Map<number, number>();

/** Persisted mermaid view mode per tab id. */
export type MermaidMode = "rendered" | "split" | "raw" | "visual";
const mermaidModeTabs = new Map<number, { path: string; mode: MermaidMode }>();

export function mermaidView(id: number, path: string): MermaidMode {
  const saved = mermaidModeTabs.get(id);
  return saved?.path === path ? saved.mode : "rendered";
}

export function rememberMermaidView(id: number, path: string, mode: MermaidMode) {
  mermaidModeTabs.delete(id);
  if (mode === "rendered") return;
  mermaidModeTabs.set(id, { path, mode });
  // Closed tabs do not remount, so bound the remembered choices.
  if (mermaidModeTabs.size > 128) {
    const oldest = mermaidModeTabs.keys().next();
    if (!oldest.done) mermaidModeTabs.delete(oldest.value);
  }
}
