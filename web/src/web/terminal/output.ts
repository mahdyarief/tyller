import type { PaneCapabilities } from "@/features/panes";
import { GhosttySearchController } from "@/features/terminal";
import type { PaneState } from "./paneState";

export function createOutput(
  model: NonNullable<PaneState["refs"]["modelRef"]>,
  focus: () => void,
  schedule: () => void,
) {
  const search = new GhosttySearchController(model, schedule);
  const target: NonNullable<PaneCapabilities["terminal"]["search"]> = {
    kind: "terminal",
    setQuery(query) {
      if (query) search.findNext(query);
      else search.clearDecorations();
    },
    clearQuery: () => search.clearDecorations(),
    findNext: (query) => search.findNext(query),
    findPrevious: (query) => search.findPrevious(query),
    focus,
  };
  return { model, search, target };
}

export type RemoteOutput = ReturnType<typeof createOutput>;
