const TERMINAL_SURFACE_SELECTOR = "[data-tyller-terminal-surface]";

export function isTerminalSurfaceTarget(target: EventTarget | null): boolean {
  const candidate = target as {
    readonly parentElement?: { closest?: (selector: string) => Element | null };
    readonly closest?: (selector: string) => Element | null;
  } | null;
  const closest = candidate?.closest ?? candidate?.parentElement?.closest;
  if (!closest) return false;
  return (
    closest.call(
      candidate?.closest ? candidate : candidate?.parentElement,
      TERMINAL_SURFACE_SELECTOR,
    ) !== null
  );
}

/** Return the numeric leaf id under viewport coordinates `(x, y)`, if any. */
export function leafAt(x: number, y: number): number | null {
  const leaf = document
    .elementFromPoint(x, y)
    ?.closest<HTMLElement>("[data-terminal-drop-leaf]");
  if (!leaf) return null;
  const id = Number(leaf.dataset.terminalDropLeaf);
  return Number.isSafeInteger(id) ? id : null;
}
