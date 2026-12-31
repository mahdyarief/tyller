import { type Accessor, createSignal, onCleanup } from "solid-js";

/** A narrow window, or a phone in landscape; `max-md` in globals.css is the same rule. */
export const NARROW_QUERY =
  "(max-width: 767px), (pointer: coarse) and (max-device-width: 500px), (pointer: coarse) and (max-device-height: 500px)";
const COARSE_QUERY = "(pointer: coarse)";

function useMediaQuery(query: string): Accessor<boolean> {
  if (typeof matchMedia !== "function") return () => false;
  const list = matchMedia(query);
  const [matches, setMatches] = createSignal(list.matches);
  const onChange = (event: MediaQueryListEvent) => setMatches(event.matches);
  list.addEventListener("change", onChange);
  onCleanup(() => list.removeEventListener("change", onChange));
  return matches;
}

export function useNarrowViewport(): Accessor<boolean> {
  return useMediaQuery(NARROW_QUERY);
}

/** This key moves the focus. A touch keyboard also sends keys, for text only. */
export const movesFocus = (key: string) =>
  key === "Tab" ||
  typeof matchMedia !== "function" ||
  !matchMedia(COARSE_QUERY).matches;

export function useCoarsePointer(): Accessor<boolean> {
  return useMediaQuery(COARSE_QUERY);
}
