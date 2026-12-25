import { createSignal, onCleanup, type Accessor } from "solid-js";

export const NARROW_QUERY = "(max-width: 767px)";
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

export function useCoarsePointer(): Accessor<boolean> {
  return useMediaQuery(COARSE_QUERY);
}
