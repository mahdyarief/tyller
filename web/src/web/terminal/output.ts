import type { PaneCapabilities } from "@/features/panes";
import { GhosttySearchController } from "@/features/terminal/remote";
import type { PaneState } from "./paneState";

export function createOutput(
  model: NonNullable<PaneState["refs"]["modelRef"]>,
  focus: () => void,
  schedule: () => void,
  blocks: { navigate(direction: -1 | 1): boolean } | null,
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
  const navigateBlocks = blocks
    ? (direction: -1 | 1) => {
        if (blocks.navigate(direction)) schedule();
      }
    : undefined;
  return { model, search, target, navigateBlocks };
}

export type RemoteOutput = ReturnType<typeof createOutput>;
