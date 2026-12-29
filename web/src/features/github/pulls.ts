import { commands, type GithubFound_Serialize, type GithubRepo } from "@/core/commands";
import { createEffect, createSignal } from "solid-js";
import { nameOf } from "./lib/links";
import { createMine } from "./mine";
import { inTurn } from "./repository";

export type Pull = Pick<GithubFound_Serialize, "number" | "title" | "state" | "checks">;
type Kept = { at: number; pull?: Pull; asking?: Promise<Pull | undefined> };

/** Also for a pull request that cannot be read, so that is not asked for ever. */
const KEEP_MS = 5 * 60_000;
const MOST = 300;
const items = new Map<string, Kept>();

/** One pull request of any author, also when it is closed or merged. */
function askPull(repo: GithubRepo, number: number) {
  const key = `${nameOf(repo)}#${number}`;
  const last = items.get(key);
  if (last?.asking) return last.asking;
  if (last && Date.now() - last.at < KEEP_MS) return Promise.resolve(last.pull);
  if (items.size > MOST) items.clear();
  const asking = inTurn(() => commands.githubItem(repo, number))
    .then(
      ({ pull, title, state }): Pull | undefined =>
        pull ? { number, title, state, checks: pull.checks?.state ?? null } : undefined,
    )
    .catch(() => last?.pull)
    .then((pull) => {
      items.set(key, { at: Date.now(), pull });
      return pull;
    });
  items.set(key, { at: Date.now(), pull: last?.pull, asking });
  return asking;
}

/** The pull requests of one task in the repository of a folder. It asks only
 * while its owner is there, and never about another repository. */
export function createPulls(options: {
  folder(): string;
  branch(): string | undefined;
  numbers(repo: GithubRepo): number[];
}) {
  const mine = createMine({ folder: options.folder, shown: () => true });
  const [read, setRead] = createSignal<ReadonlyMap<number, Pull>>(new Map());
  const listed = (number: number) => mine.rows().find((row) => row.number === number);
  createEffect(
    () => {
      const repo = mine.repo();
      // The own open ones come in one answer, so that one is waited for.
      if (!repo || !mine.looked()) return undefined;
      return { repo, numbers: options.numbers(repo).filter((number) => !listed(number)) };
    },
    (wanted) => {
      let gone = false;
      void (async () => {
        for (const number of wanted?.numbers ?? []) {
          if (gone || !wanted) return;
          const pull = await askPull(wanted.repo, number);
          if (pull && !gone) setRead((all) => new Map(all).set(number, pull));
        }
      })();
      return () => {
        gone = true;
      };
    },
  );
  return {
    repo: mine.repo,
    isHere(repo: GithubRepo) {
      const here = mine.repo();
      return here !== undefined && nameOf(here).toLowerCase() === nameOf(repo).toLowerCase();
    },
    get: (number: number): Pull | undefined => listed(number) ?? read().get(number),
    /** The open one of the branch; none when it is not clear which. */
    ofBranch(): Pull | undefined {
      const branch = options.branch();
      const found = branch ? mine.rows().filter((row) => row.branch === branch) : [];
      return found.length === 1 ? found[0] : undefined;
    },
  };
}
