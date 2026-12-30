import { createEffect, untrack } from "solid-js";
import { showQuestion, waiting } from "./coordinator-chat/OwnerQuestion";
import type { createTaskListState } from "./taskListState";
import { GROUPS } from "./taskListState";

export function maintainTaskOrder(taskState: ReturnType<typeof createTaskListState>) {
  const { setOrder, buildOrder, plannedLimit, closedOpen, locked, liveTasks, order, session, setClosedOpen, setOpened, hasOlder, loadOlder, loadingOlder, olderError } = taskState;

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

  // Preserve the section and relative position of every mounted row while
  // interacting. Only new rows need a place in the current sorted order.
  function mergeOrder(fresh: string[], ids: Set<number>) {
    const current = untrack(order).filter(key =>
      key.startsWith("t:") ? ids.has(Number(key.slice(2))) :
      !key.startsWith("m:") || fresh.includes(key),
    );
    const headers = [...GROUPS, "closed"].map(group => `h:${group}`);
    let start = 0;
    for (const [i, key] of fresh.entries()) {
      if (key.startsWith("h:")) {
        const rank = headers.indexOf(key);
        if (!current.includes(key)) {
          const at = current.findIndex(other => headers.indexOf(other) > rank);
          current.splice(at < 0 ? current.length : at, 0, key);
        }
        start = current.indexOf(key) + 1;
      } else if (!current.includes(key)) {
        let at = start;
        while (current[at]?.startsWith("t:") && fresh.indexOf(current[at]) < i) at++;
        current.splice(at, 0, key);
      }
    }
    return current;
  }

  let known = new Set<number>();
  let lastLimit = -1;
  let lastClosed = false;
  createEffect(
    () => {
      const hold = locked() && plannedLimit() === lastLimit && closedOpen() === lastClosed;
      return {
        hold, limit: plannedLimit(), closed: closedOpen(),
        ids: new Set(liveTasks().map(task => task.id)),
        fresh: buildOrder(hold ? known : undefined),
      };
    },
    ({ hold, limit, closed, ids, fresh }) => {
      known = ids;
      lastLimit = limit;
      lastClosed = closed;
      const next = hold ? mergeOrder(fresh, ids) : fresh;
      if (untrack(order).join() !== next.join()) setOrderKeepingPlace(next);
    },
  );

  // The wanted task can be an old one that the list no longer holds.
  createEffect(
    () => {
      const wanted = session.props.openRun;
      return (
        !!wanted && "taskId" in wanted && wanted.key === session.props.key &&
        hasOlder() && !loadingOlder() && !olderError() &&
        !liveTasks().some((item) => item.id === wanted.taskId)
      );
    },
    (missing) => {
      if (missing) void loadOlder();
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
      const asks = waiting(found.task);
      setTimeout(() => {
        const row = taskState.listRef?.querySelector(`[data-task-id="${id}"]`);
        row?.scrollIntoView?.({ block: asks ? "start" : "nearest" });
        if (asks) showQuestion(row?.querySelector<HTMLElement>("[data-owner-question]"));
      });
    },
  );
}
