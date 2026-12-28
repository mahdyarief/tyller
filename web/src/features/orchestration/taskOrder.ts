import { createEffect, untrack } from "solid-js";
import type { TaskItem } from "./WorkerPanel";
import { GROUPS } from "./taskListState";
import type { createTaskListState } from "./taskListState";

export function maintainTaskOrder(taskState: ReturnType<typeof createTaskListState>) {
  const { taskGroup, setOrder, holdsBox, buildOrder, plannedLimit, closedOpen, locked, liveTasks, order, session, setClosedOpen, setOpened } = taskState;

  function setOrderKeepingPlace(next: string[]) {
    const active = document.activeElement;
    let row: HTMLElement | undefined;
    let scroller: HTMLElement | undefined;
    let top = 0;
    let scroll = 0;
    if (active instanceof HTMLElement && taskState.listRef?.contains(active)) {
      row = active.closest<HTMLElement>("article[data-task-id]") ?? undefined;
      let node: HTMLElement | null = taskState.listRef.parentElement;
      while (node) {
        const style = getComputedStyle(node);
        if (/(auto|scroll)/.test(style.overflowY)) {
          scroller = node;
          break;
        }
        node = node.parentElement;
      }
      if (row) top = row.getBoundingClientRect().top;
      scroll = scroller?.scrollTop ?? 0;
    }
    setOrder(next);
    if (!row) return;
    queueMicrotask(() => {
      if (!row?.isConnected) return;
      if (scroller) {
        const delta = row.getBoundingClientRect().top - top;
        if (delta) {
          const max = Math.max(
            0,
            scroller.scrollHeight - scroller.clientHeight,
          );
          scroller.scrollTop = Math.max(0, Math.min(max, scroll + delta));
        }
      }
      if (
        active instanceof HTMLElement &&
        document.activeElement !== active &&
        active.isConnected
      )
        active.focus({ preventScroll: true });
    });
  }

  function mergeOrder(
    current: string[],
    fresh: string[],
    tasks: TaskItem[],
    closedNow: boolean,
    newIds: Set<number>,
  ) {
    const byId = new Map(tasks.map((task) => [task.id, task]));
    const merged = current.filter((key) => {
      if (key.startsWith("t:")) return byId.has(Number(key.slice(2)));
      if (key === "m:planned") return fresh.includes(key);
      if (key.startsWith("h:")) return true;
      return false;
    });
    const present = new Set(merged);
    const freshIndex = new Map(fresh.map((key, index) => [key, index]));
    const closedStatus = (task: TaskItem) =>
      task.status === "done" || task.status === "canceled";
    const groupOrder = (key: string) => {
      if (key.startsWith("h:")) {
        const group = key.slice(2);
        if (group === "closed") return GROUPS.length;
        const index = GROUPS.findIndex((item) => item.key === group);
        return index >= 0 ? index : undefined;
      }
      if (key.startsWith("t:")) {
        const task = byId.get(Number(key.slice(2)));
        if (!task) return undefined;
        if (closedStatus(task)) return GROUPS.length;
        const index = GROUPS.findIndex((item) => item.key === taskGroup(task));
        return index >= 0 ? index : undefined;
      }
      return undefined;
    };
    const insertHeader = (key: string) => {
      const order = groupOrder(key) ?? GROUPS.length;
      const at = merged.findIndex((item) => {
        const itemOrder = groupOrder(item);
        return (
          itemOrder !== undefined && itemOrder > order && item.startsWith("h:")
        );
      });
      if (at === -1) merged.push(key);
      else merged.splice(at, 0, key);
      present.add(key);
    };
    const taskBefore = (a: TaskItem, b: TaskItem) => {
      const aKey = `t:${a.id}`;
      const bKey = `t:${b.id}`;
      const ai = freshIndex.get(aKey);
      const bi = freshIndex.get(bKey);
      if (ai !== undefined && bi !== undefined) return ai < bi;
      if (closedStatus(a)) {
        const at = a.updatedAt ?? a.createdAt ?? a.id;
        const bt = b.updatedAt ?? b.createdAt ?? b.id;
        return bt - at > 0 || (bt === at && a.id > b.id);
      }
      return a.id < b.id;
    };
    const insertTask = (key: string, task: TaskItem) => {
      const group = closedStatus(task)
        ? "closed"
        : GROUPS.find((item) => item.key === taskGroup(task))?.key;
      if (!group) return;
      const headerKey = `h:${group}`;
      if (!present.has(headerKey)) insertHeader(headerKey);
      const headerAt = merged.indexOf(headerKey);
      if (headerAt === -1) return;
      let end = merged.length;
      for (let j = headerAt + 1; j < merged.length; j++)
        if (merged[j].startsWith("h:")) {
          end = j;
          break;
        }
      const section: { key: string; at: number; task?: TaskItem }[] = [];
      for (let j = headerAt + 1; j < end; j++)
        if (merged[j].startsWith("t:")) {
          section.push({
            key: merged[j],
            at: j,
            task: byId.get(Number(merged[j].slice(2))),
          });
        }
      let insertAt = -1;
      for (const item of section) {
        if (item.task && taskBefore(task, item.task)) {
          insertAt = item.at;
          break;
        }
      }
      if (insertAt === -1)
        insertAt = section.length
          ? section[section.length - 1].at + 1
          : headerAt + 1;
      merged.splice(insertAt, 0, key);
      present.add(key);
    };
    for (let i = 0; i < fresh.length; i++) {
      const key = fresh[i];
      if (present.has(key)) continue;
      if (key.startsWith("h:")) {
        insertHeader(key);
        continue;
      }
      if (key.startsWith("t:")) {
        const task = byId.get(Number(key.slice(2)));
        if (!task) continue;
        if (closedStatus(task) && !closedNow && !holdsBox(task.id)) continue;
        insertTask(key, task);
        continue;
      }
      if (key === "m:planned") {
        const almost = merged.indexOf("h:planned");
        if (almost === -1) {
          merged.push(key);
        } else {
          let end = merged.length;
          for (let j = almost + 1; j < merged.length; j++)
            if (merged[j].startsWith("h:")) {
              end = j;
              break;
            }
          merged.splice(end, 0, key);
        }
        present.add(key);
      }
    }
    for (const task of tasks) {
      if (!newIds.has(task.id)) continue;
      const key = `t:${task.id}`;
      if (present.has(key)) continue;
      if (closedStatus(task) && !closedNow && !holdsBox(task.id)) continue;
      insertTask(key, task);
    }
    return merged;
  }

  createEffect(
    () => ({
      next: buildOrder(),
      limit: plannedLimit(),
      closed: closedOpen(),
      isLocked: locked(),
      tasks: liveTasks(),
    }),
    ({ next, limit, closed, isLocked, tasks }) => {
      const current = untrack(order);
      const newIds = new Set(
        tasks.filter((task) => !taskState.knownIds.has(task.id)).map((task) => task.id),
      );
      taskState.knownIds = new Set(tasks.map((task) => task.id));
      const localChanged = limit !== taskState.lastLimit || closed !== taskState.lastClosed;
      taskState.lastLimit = limit;
      taskState.lastClosed = closed;
      if (!isLocked || localChanged) {
        if (current.join("\u0000") !== next.join("\u0000"))
          setOrderKeepingPlace(next);
        return;
      }
      const merged = mergeOrder(current, next, tasks, closed, newIds);
      if (current.join("\u0000") !== merged.join("\u0000"))
        setOrderKeepingPlace(merged);
    },
  );

  let openedFor: object | undefined;
  createEffect(
    () => {
      const wanted = session.props.openRun;
      const task =
        wanted && liveTasks().find((item) => "taskId" in wanted
          ? wanted.key === session.props.key && item.id === wanted.taskId
          : item.runs?.includes(wanted.runId));
      return wanted && task ? { wanted, task } : undefined;
    },
    (found) => {
      if (!found || found.wanted === openedFor) return;
      openedFor = found.wanted;
      const { id, status } = found.task;
      if (status === "done" || status === "canceled") setClosedOpen(true);
      if (status === "planned") taskState.setPlannedLimit(liveTasks().length);
      setOpened((previous) => new Set(previous).add(id));
      setTimeout(() =>
        taskState.listRef
          ?.querySelector(`[data-task-id="${id}"]`)
          ?.scrollIntoView?.({ block: "nearest" }),
      );
    },
  );
}
