import { createEffect, createSignal, onCleanup, type Accessor } from "solid-js";

export type PresenceState = "open" | "closed";

/**
 * Keeps a node mounted for one exit-animation duration after `open` flips to
 * false, so CSS keyframes keyed on `data-state` can animate it out before it
 * unmounts. Mirrors React's `usePresence`.
 */
export function usePresence(
  open: boolean | Accessor<boolean>,
  exitMs = 150,
): { mounted: Accessor<boolean>; state: Accessor<PresenceState> } {
  const isOpen =
    typeof open === "function" ? (open as Accessor<boolean>) : () => open;

  const [mounted, setMounted] = createSignal(isOpen());
  let timer: ReturnType<typeof setTimeout> | null = null;

  createEffect(
    () => isOpen(),
    (openNow) => {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (openNow) {
      setMounted(true);
    } else if (mounted()) {
      timer = setTimeout(() => setMounted(false), exitMs);
    }
    onCleanup(() => {
      if (timer) {
        clearTimeout(timer);
        timer = null;
      }
    });
  });

  return {
    mounted,
    state: () => (isOpen() ? "open" : "closed"),
  };
}