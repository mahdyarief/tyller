import { createEffect, createSignal } from "solid-js";
import { GROUPS } from "./taskListState";
import type { createTaskListState, Entry } from "./taskListState";

export function createTaskEntries(taskState: ReturnType<typeof createTaskListState>) {
  const { liveTasks, order, closedOpen, holdsBox, closedTasks, openGroup, plannedLimit, setMenuIds, setOpened, session } = taskState;

  const entries = (): Entry[] => {
    const byId = new Map(liveTasks().map((task) => [task.id, task]));
    const keys = [...order()];
    const result: Entry[] = [];
    for (const key of keys) {
      if (key.startsWith("t:")) {
        const id = Number(key.slice(2));
        const task = byId.get(id);
        if (!task) continue;
        if (
          (task.status === "done" || task.status === "canceled") &&
          !closedOpen() &&
          !holdsBox(id)
        )
          // Closed rows stay out of the DOM until the group is opened.
          continue;
        result.push({ key, kind: "task", task });
        continue;
      }
      if (key === "h:closed") {
        result.push({
          key,
          kind: "header",
          group: "closed",
          count: closedTasks().length,
        });
        continue;
      }
      if (key === "m:planned") {
        const remaining = Math.max(
          0,
          openGroup("planned").length - plannedLimit(),
        );
        if (remaining) result.push({ key, kind: "more", remaining });
        continue;
      }
      if (key.startsWith("h:")) {
        const group = key.slice(2);
        const found = GROUPS.find((item) => item.key === group);
        if (!found) continue;
        const count = openGroup(found.status).length;
        if (count) result.push({ key, kind: "header", group, count });
      }
    }
    return result;
  };

  const setMenuOpen = (id: number, open: boolean) => {
    setMenuIds((previous) => {
      const next = new Set(previous);
      if (open) next.add(id);
      else next.delete(id);
      return next;
    });
  };
  const toggleOpened = (id: number) => {
    setOpened((previous) => {
      const next = new Set(previous);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };
  const openRow = (id: number) => {
    setOpened((previous) => {
      if (previous.has(id)) return previous;
      const next = new Set(previous);
      next.add(id);
      return next;
    });
  };

  const groupLabel = (key: string) =>
    key === "closed"
      ? "Closed"
      : (GROUPS.find((group) => group.key === key)?.label ?? key);
  const [needsSpoken, setNeedsSpoken] = createSignal("");
  let knownNeeds = new Set<number>();
  let needsSpace = "";
  createEffect(
    () => ({ key: session.key, tasks: liveTasks() }),
    ({ key, tasks }) => {
      if (key !== needsSpace) {
        needsSpace = key;
        knownNeeds = new Set<number>();
        setNeedsSpoken("");
      }
      const needs = tasks.filter((task) => task.status === "needs_you");
      const fresh = needs.filter((task) => !knownNeeds.has(task.id));
      knownNeeds = new Set(needs.map((task) => task.id));
      if (fresh.length)
        setNeedsSpoken(
          fresh.map((task) => `${task.title} needs you`).join(". "),
        );
    },
  );
  return {
    needsSpoken,
    entries,
    groupLabel,
    toggleOpened,
    openRow,
    setMenuOpen,
  };
}
