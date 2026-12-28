import { commands } from "@/core/commands";
import { formatDroppedPaths } from "@/features/terminal/lib/quoteShellPath";
import type { RulesPlace } from "../rules";
import { place } from "./attachments/markers";

export type PathRow = {
  name: string;
  path: string;
  rel: string;
  is_dir: boolean;
};
const limit = 12;

export function searchPaths(
  place: RulesPlace,
  query: string,
  key: string,
  publish: (rows: PathRow[]) => void,
) {
  const { root, env } = place;
  if (!root || place.blocked) return;
  let live = true;
  let pending = false;
  const timer = setTimeout(async () => {
    pending = true;
    try {
      // The host skips empty queries. A negated dot prefix lists visible paths.
      const result = await commands.fsSearch(
        root,
        query || "!^.",
        limit,
        env,
        false,
        key,
        false,
        false,
      );
      if (live) publish(result.cancelled ? [] : result.hits.slice(0, limit));
    } catch {
      if (live) publish([]);
    } finally {
      pending = false;
    }
  }, 120);
  return () => {
    live = false;
    clearTimeout(timer);
    if (pending)
      void commands.fsWarmIndex(root, env, false, key, true).catch(() => {});
  };
}

export function insertPath(
  input: HTMLTextAreaElement,
  start: number,
  end: number,
  path: string,
) {
  place(input, formatDroppedPaths([path]).trimEnd(), start, end);
  return input.value;
}
