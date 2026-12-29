import { createSignal, untrack } from "solid-js";
import { errorText } from "../approveGroup";
import type { BoardRequests, BoardSpace, CleanupPreview } from "./boardRequests";
import { saveTasks } from "./saveTasks";
import { countTasks, type ExportedSpace } from "./transfer";

export const AGES = [
  { value: "90", label: "More than 90 days ago" },
  { value: "30", label: "More than 30 days ago" },
  { value: "7", label: "More than 7 days ago" },
  { value: "0", label: "At any time" },
];

export type CleanupRow = {
  space: BoardSpace;
  preview?: CleanupPreview;
  error?: string;
  removed?: number;
};

export type CleanupRequests = Pick<
  BoardRequests,
  "previewCleanup" | "applyCleanup" | "setCleanup" | "everyTask"
>;

/** Counts what would go, and removes only what was counted. */
export function createCleanup(spaces: readonly BoardSpace[], requests: CleanupRequests) {
  const [age, setAge] = createSignal("90");
  const [rows, setRows] = createSignal<CleanupRow[]>(spaces.map((space) => ({ space })));
  const [busy, setBusy] = createSignal(false);
  const [saved, setSaved] = createSignal("");
  const [failed, setFailed] = createSignal("");
  let run = 0;

  const put = (key: string, more: Partial<CleanupRow>) =>
    setRows((all) => all.map((row) => (row.space.key === key ? { ...row, ...more } : row)));

  async function preview(space: BoardSpace, days: number, current: number) {
    try {
      const found = await requests.previewCleanup(space, days);
      if (current === run) put(space.key, { preview: found });
    } catch (error) {
      if (current === run) put(space.key, { preview: undefined, error: errorText(error) });
    }
  }

  /** Counts again; an answer for an earlier choice is dropped. */
  async function look(next = untrack(age)) {
    const current = ++run;
    setAge(next);
    setSaved("");
    setFailed("");
    setRows(spaces.map((space) => ({ space })));
    for (const space of spaces) {
      await preview(space, Number(next), current);
      if (current !== run) return;
    }
  }

  async function working(work: () => Promise<void>) {
    setBusy(true);
    setSaved("");
    setFailed("");
    try {
      await work();
    } catch (error) {
      setFailed(errorText(error));
    } finally {
      setBusy(false);
    }
  }

  return {
    age,
    rows,
    busy,
    saved,
    failed,
    look,
    total: () => rows().reduce((sum, { preview }) => sum + (preview?.count ?? 0), 0),
    counting: () => rows().some(({ preview, error }) => !preview && !error),
    save: () =>
      working(async () => {
        const read: ExportedSpace[] = [];
        for (const { space, preview } of untrack(rows)) {
          if (!preview?.count) continue;
          read.push({ space, tasks: await requests.everyTask(space, preview.until) });
        }
        const count = read.reduce((sum, { tasks }) => sum + tasks.length, 0);
        setSaved(`Saved ${countTasks(count)} to ${await saveTasks("csv", read)}.`);
      }),
    remove: () =>
      working(async () => {
        const current = run;
        for (const { space, preview: counted } of untrack(rows)) {
          if (!counted?.count) continue;
          let error: string | undefined;
          let removed: number | undefined;
          try {
            ({ removed } = await requests.applyCleanup(space, counted));
          } catch (reason) {
            error = errorText(reason);
          }
          put(space.key, { removed, error });
          // What is left, or what changed meanwhile.
          await preview(space, Number(untrack(age)), current);
        }
      }),
    setAuto: (space: BoardSpace, on: boolean) =>
      working(async () => {
        const { auto, autoFrom } = await requests.setCleanup(space, on);
        setRows((all) =>
          all.map((row) =>
            row.space.key === space.key && row.preview
              ? { ...row, preview: { ...row.preview, auto, autoFrom } }
              : row,
          ),
        );
      }),
  };
}
