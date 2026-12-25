import type { Meta } from "@/core/commands";
import type { TreeNodes } from "../tree";

// The host keeps the expansion of as many folders per window.
const PLACE_LIMIT = 8;
/** The last live tree, and the stream session it came from. */
type HeldTree = { session: string; meta: Meta; nodes: TreeNodes };
type Place = {
  /** First row on screen. */
  row: number;
  active: string | null;
  selected: ReadonlySet<string>;
  anchor: string | null;
  tree?: HeldTree;
};
/** Per folder shown before. */
export const places = new Map<string, Place>();
let knownSpaces: ReadonlySet<string> | undefined;

export function rememberPlace(spaceId: string, key: string, place: Place) {
  places.delete(key);
  // A Space that is gone unmounts its explorer after `keepExplorerSpaces`.
  if (knownSpaces && !knownSpaces.has(spaceId)) return;
  places.set(key, place);
  if (places.size > PLACE_LIMIT)
    places.delete(places.keys().next().value as string);
}

/** Forgets the folders of every other Space: deleted, or no longer granted. */
export function keepExplorerSpaces(ids: ReadonlySet<string>) {
  knownSpaces = ids;
  for (const key of places.keys())
    if (!ids.has(key.slice(0, key.indexOf("|")))) places.delete(key);
}
