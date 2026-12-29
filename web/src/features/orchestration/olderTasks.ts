import { createEffect, createSignal, untrack } from "solid-js";
import { errorText } from "./approveGroup";
import type { TaskItem } from "./WorkerPanel";

/** A list that says whether it has older closed tasks, and how to read those. */
type TaskSource = {
  list: () => { tasks?: TaskItem[]; closedMore?: boolean; cleaned?: number } | undefined;
  read: (before?: number) => Promise<{ closed?: TaskItem[]; closedNext?: number }>;
};

/** Closed tasks that the list no longer holds, read when the person asks. */
export function createOlderTasks({ list, read: readPage }: TaskSource) {
  const [older, setOlder] = createSignal<TaskItem[]>([]);
  const [next, setNext] = createSignal<number>();
  const [loaded, setLoaded] = createSignal(false);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal("");
  let read = 0;

  const reset = () => {
    read++;
    setOlder([]);
    setNext(undefined);
    setLoaded(false);
    setLoading(false);
    setError("");
  };
  createEffect(
    () => list()?.closedMore,
    (more) => {
      if (!more) reset();
    },
  );

  // A closed task that leaves the list stays in view while older ones are shown.
  let listed: TaskItem[] = [];
  createEffect(
    () => ({
      tasks: list()?.tasks ?? [],
      more: list()?.closedMore,
      cleaned: list()?.cleaned,
    }),
    ({ tasks, more, cleaned }, previous) => {
      // Some of what was read may be removed now.
      if (previous && cleaned !== previous.cleaned) {
        listed = tasks;
        reset();
        return;
      }
      const ids = new Set(tasks.map((task) => task.id));
      const left = listed.filter(
        (task) => !ids.has(task.id) && (task.status === "done" || task.status === "canceled"),
      );
      listed = tasks;
      if (!left.length || !more || !untrack(loaded)) return;
      const gone = new Set(left.map((task) => task.id));
      setOlder((known) => [...known.filter((task) => !gone.has(task.id)), ...left]);
    },
  );

  async function loadOlder() {
    if (untrack(loading)) return;
    const current = ++read;
    const before = untrack(next);
    setLoading(true);
    setError("");
    try {
      const page = await readPage(before);
      if (current !== read) return;
      const rows = page.closed ?? [];
      const ids = new Set(rows.map((task) => task.id));
      setOlder((known) => [...known.filter((task) => !ids.has(task.id)), ...rows]);
      setNext(page.closedNext);
      setLoaded(true);
    } catch (e) {
      if (current === read) setError(errorText(e));
    } finally {
      if (current === read) setLoading(false);
    }
  }

  const hasOlder = () =>
    list()?.closedMore === true && (!loaded() || next() !== undefined);
  return { older, hasOlder, loadOlder, loadingOlder: loading, olderError: error };
}
