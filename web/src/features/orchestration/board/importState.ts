import { createSignal, untrack } from "solid-js";
import { errorText } from "../approveGroup";
import type { BoardRequests, BoardSpace, ImportReply } from "./boardRequests";
import { type FileGroup, MAX_FILE_BYTES, readTasks, type TaskFile } from "./transfer";

/** The choice to leave the tasks of a Space out. */
export const SKIP = "none";

/** What goes to one Space, and what its host says about it. */
export type Target = {
  space: BoardSpace;
  rows: FileGroup["rows"];
  reply?: ImportReply;
  error?: string;
  added?: number;
};

/** Its tasks can be added; also after a failed try, as that added none. */
export const canAdd = ({ reply, added }: Target) =>
  !!reply?.count && reply.count <= reply.room && added === undefined;

/** An import from choosing the file until every Space has answered. */
export function createImport(
  spaces: () => readonly BoardSpace[],
  requests: Pick<BoardRequests, "importTasks">,
) {
  const [file, setFile] = createSignal<TaskFile & { name: string }>();
  /** The chosen Space of each group; empty while the person has to choose. */
  const [chosen, setChosen] = createSignal<string[]>([]);
  const [targets, setTargets] = createSignal<Target[]>([]);
  const [busy, setBusy] = createSignal(false);
  /** The person pressed Import: the choices are made. */
  const [started, setStarted] = createSignal(false);
  const [error, setError] = createSignal("");
  let run = 0;

  /** Asks each Space in turn; a later run replaces this one. */
  async function ask(from: Target[], apply: boolean) {
    const current = ++run;
    setTargets(from);
    setBusy(true);
    const next = [...from];
    for (const [at, target] of from.entries()) {
      if (apply && !canAdd(target)) continue;
      const rows = target.rows.map(({ title, note }) => ({ title, note }));
      try {
        const reply = await requests.importTasks(target.space, rows, apply);
        next[at] = { ...target, reply, error: undefined, added: apply ? reply.count : undefined };
      } catch (problem) {
        next[at] = { ...target, error: errorText(problem) };
      }
      if (current !== run) return;
      setTargets([...next]);
    }
    setBusy(false);
  }

  function preview(groups: FileGroup[], to: string[]) {
    const bySpace = new Map<string, Target>();
    groups.forEach((group, at) => {
      const space = spaces().find(({ spaceId }) => spaceId === to[at]);
      if (!space) return;
      const target = bySpace.get(space.spaceId) ?? { space, rows: [] };
      target.rows = [...target.rows, ...group.rows];
      bySpace.set(space.spaceId, target);
    });
    return ask([...bySpace.values()], false);
  }

  return {
    file,
    chosen,
    targets,
    busy,
    started,
    error,
    async open(picked: File) {
      run++;
      setFile(undefined);
      setTargets([]);
      setStarted(false);
      setBusy(false);
      setError("");
      if (picked.size > MAX_FILE_BYTES) return setError("The file is larger than 5 MB.");
      try {
        const read = readTasks(await picked.text());
        const known = read.groups.map(({ spaceId }) =>
          untrack(spaces).some((space) => space.spaceId === spaceId) ? spaceId : "",
        );
        setFile({ ...read, name: picked.name });
        setChosen(known);
        await preview(read.groups, known);
      } catch (problem) {
        setError(errorText(problem));
      }
    },
    choose(at: number, spaceId: string) {
      const groups = untrack(file)?.groups;
      if (!groups) return;
      const next = untrack(chosen).map((old, index) => (index === at ? spaceId : old));
      setChosen(next);
      void preview(groups, next);
    },
    apply() {
      setStarted(true);
      return ask(untrack(targets), true);
    },
  };
}
