import { commands } from "@/core/commands";
import type { RulesPlace } from "../rules";
import { formatDroppedPaths } from "@/features/terminal/lib/quoteShellPath";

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
      if (query) {
        const result = await commands.fsSearch(
          root,
          query,
          limit,
          env,
          false,
          key,
          false,
          false,
        );
        if (live) publish(result.cancelled ? [] : result.hits.slice(0, limit));
      } else {
        // Empty fuzzy searches return nothing. Use a bounded, shallow index sample.
        const { files } = await commands.fsListFiles(
          root,
          limit,
          2,
          env,
          false,
        );
        if (!live) return;
        const rows = new Map<string, PathRow>();
        for (const file of files) {
          const [name, child] = file.split(/[\\/]/);
          const path = `${root.replace(/[\\/]$/, "")}/${name}`;
          rows.set(name, { name, rel: name, path, is_dir: !!child });
        }
        publish([...rows.values()].slice(0, limit));
      }
    } catch {
      if (live) publish([]);
    } finally {
      pending = false;
    }
  }, 120);
  return () => {
    live = false;
    clearTimeout(timer);
    if (query && pending)
      void commands.fsWarmIndex(root, env, false, key, true).catch(() => {});
  };
}

export function insertPath(
  input: HTMLTextAreaElement,
  start: number,
  end: number,
  path: string,
) {
  input.setRangeText(formatDroppedPaths([path]).trimEnd(), start, end, "end");
  return input.value;
}
