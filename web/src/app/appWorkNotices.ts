import { reportError } from "@/app/close";
import {
  commands,
  type WorkDecisionFocus_Deserialize,
  type WorkFocus_Deserialize,
  type WorkNotice,
} from "@/core/commands";
import { createWorkAlerts } from "@/features/agents/workAlerts";
import { questionRevision, workNotices } from "@/features/agents/workNotices";
import {
  isCoordinator,
  openTurn,
  pendingTurn,
  visibleChat,
} from "@/features/orchestration/coordinatorTab";
import { emitTo, listen } from "@tauri-apps/api/event";
import {
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  untrack,
} from "solid-js";
import type { AppPlaces } from "./appPlaces";
import type { AppTabs } from "./appTabs";

// The destination Space can mount Home before the deferred click is delivered.
const [arriving, setArriving] = createSignal<{
  spaceId: string;
  activationEpoch: number;
}>();

/** A Board may show decisions from multiple Spaces, but never a whole task list. */
export function workView(app: AppPlaces): WorkFocus_Deserialize | undefined {
  if (app.board()) {
    const spaceId = app.meta()?.id;
    if (!spaceId) return;
    return {
      spaceId,
      chat: false,
      tasks: false,
      decisions: visibleDecisions(app),
    };
  }
  const spaceId = app.agentsContext()?.spaceId;
  if (!spaceId) return;
  const seen = visibleChat();
  const target = arriving() ?? pendingTurn();
  const chat =
    !seen?.locating &&
    !(
      target?.spaceId === spaceId &&
      target.activationEpoch === seen?.activationEpoch
    ) &&
    seen?.spaceId === spaceId &&
    seen.activationEpoch === app.agentsContext()?.activationEpoch &&
    isCoordinator(app.active() ?? undefined) &&
    !app.panelCovers();
  const panel = app.panelKind() === "agents";
  return {
    spaceId,
    chat,
    ...(chat && { visibleChat: seen }),
    tasks: panel && !app.openRun(),
    ...(panel && { decisions: visibleDecisions(app) }),
  };
}

function shownCards(app: AppPlaces) {
  if (app.board()) return app.visibleDecisions();
  const space = app.agentsContext();
  const rows = app.panelRows();
  if (!rows || !space || space.key !== rows.key) return [];
  const tasks = app.workerSnapshot()?.catalog[0]()?.tasks ?? [];
  return tasks
    .filter((task) => rows.ids.has(task.id) && task.status === "needs_you")
    .map((task) => ({ space, task }));
}

function visibleDecisions(app: AppPlaces): WorkDecisionFocus_Deserialize[] {
  const decisions: WorkDecisionFocus_Deserialize[] = [];
  for (const { space, task } of shownCards(app)) {
    const { spaceId, activationEpoch } = space;
    const { id, revision, decision } = task;
    if (
      !spaceId ||
      !Number.isSafeInteger(activationEpoch) ||
      !Number.isSafeInteger(id) ||
      !Number.isSafeInteger(revision)
    )
      continue;
    const item: WorkDecisionFocus_Deserialize = {
      spaceId,
      activationEpoch,
      task: id,
      revision,
    };
    if (decision && !decision.answer && !decision.closed) {
      if (!Number.isSafeInteger(decision.revision)) continue;
      item.questionRevision = decision.revision;
    }
    decisions.push(item);
  }
  return decisions.sort(
    (a, b) => a.spaceId.localeCompare(b.spaceId) || a.task - b.task,
  );
}

/** Keep only the clicked destination. A read receipt can change during the switch. */
function targetOf(row: WorkNotice) {
  const {
    id,
    spaceId,
    activationEpoch,
    task,
    revision,
    at,
    kind,
    group,
    chatId,
  } = row;
  return {
    id,
    spaceId,
    activationEpoch,
    task,
    revision,
    at,
    kind,
    group,
    chatId,
    question: questionRevision(row),
  };
}

type NoticeTarget = ReturnType<typeof targetOf>;

function sameNotice(row: NoticeTarget, next: WorkNotice) {
  return (
    row.id === next.id &&
    row.chatId === next.chatId &&
    row.spaceId === next.spaceId &&
    row.activationEpoch === next.activationEpoch &&
    row.task === next.task &&
    row.revision === next.revision &&
    row.question === questionRevision(next) &&
    row.at === next.at &&
    row.kind === next.kind &&
    row.group === next.group
  );
}

/** Opens a row of the bell in its Space, and tells a paired page what is new. */
export function createAppWorkNotices(app: AppTabs, openChat: () => void) {
  const { agentsContext, meta, space, workspace, remote, summary } = app;
  type Target = { row: NoticeTarget; key: string; from?: string };
  const [wanted, want] = createSignal<Target>();
  let expiry: ReturnType<typeof setTimeout> | undefined;
  let deferred: ReturnType<typeof setTimeout> | undefined;
  let click = 0;
  let reached = false;
  let disposed = false;
  function clearTimers() {
    clearTimeout(expiry);
    clearTimeout(deferred);
    deferred = undefined;
  }
  function cancel() {
    clearTimers();
    reached = false;
    const previous = untrack(wanted)?.row;
    setArriving((row) => (row === previous ? undefined : row));
    want(undefined);
  }
  // A notification id survives new questions and even new activations.
  function destination(row: NoticeTarget) {
    const target = workspace()?.spaces.find((each) => each.id === row.spaceId);
    if (!target || !summary?.value?.work?.some((next) => sameNotice(row, next)))
      return;
    const context = app.spaceContext(target);
    if (!context?.enabled || context.activationEpoch !== row.activationEpoch)
      return;
    const label = target.view ?? "main";
    const otherWindow =
      !remote && label !== (app.windowLabel ?? "main") && label;
    return { key: context.key, otherWindow };
  }
  const open = (notice: WorkNotice) => {
    if (disposed) return;
    cancel();
    const serial = ++click;
    const row = targetOf(notice);
    const target = destination(row);
    if (!target) return;
    const { spaceId } = row;
    const from = meta()?.id;
    if (target.otherWindow) {
      const label = target.otherWindow;
      let focus: Promise<unknown> = Promise.resolve();
      if (label !== "main")
        focus = app.windowLabel?.startsWith("space-")
          ? commands.focusSpaceWindow(spaceId)
          : commands.openSpaceWindow(spaceId);
      void focus
        .then(() => {
          const next = destination(row);
          if (
            !disposed &&
            click === serial &&
            next?.key === target.key &&
            next.otherWindow === label
          )
            return emitTo(label, "work:open", { row, key: target.key });
        })
        .catch(reportError);
      return;
    }
    if (row.task == null) setArriving(row);
    want({ row, key: target.key, from });
    expiry = setTimeout(cancel, 10_000);
    if (from === spaceId) return;
    if (remote) app.switchRemoteSpace(spaceId);
    else app.act({ kind: "switchSpace", spaceId });
  };
  function valid({ row, key }: Target) {
    const place = destination(row);
    return place?.key === key && !place.otherWindow;
  }
  const arrived = ({ row, key }: Target) =>
    meta()?.id === row.spaceId && agentsContext()?.key === key && !!space();
  createEffect(
    () => {
      const target = wanted();
      if (!target) return;
      const { row, from } = target;
      const current = meta()?.id;
      if (!valid(target) || (current !== from && current !== row.spaceId))
        return null;
      return { target, here: current === row.spaceId, ready: arrived(target) };
    },
    (state) => {
      if (state === null) return cancel();
      if (!state) return;
      const { target, here, ready } = state;
      // A Space can appear before its tabs. Leaving it cancels the click too.
      if (reached && !here) return cancel();
      reached = here;
      if (!ready && deferred !== undefined) return cancel();
      if (!ready || deferred !== undefined) return;
      // Let the previous Space's panel close before opening the new one.
      deferred = setTimeout(() => {
        if (disposed || wanted() !== target) return;
        const { row, key } = target;
        cancel();
        if (!arrived(target) || !valid(target)) return;
        if (app.board()) {
          app.boardView.returning = true;
          app.setBoard(undefined);
        }
        if (row.task == null) {
          openTurn(row);
          openChat();
        } else app.openChatTask(row.task, key);
      });
    },
  );
  if (app.native) {
    const off = listen<Target>("work:open", ({ payload }) => {
      if (!payload?.row || disposed || !valid(payload)) return;
      const current = summary?.value?.work?.find((next) =>
        sameNotice(payload.row, next),
      );
      if (current) {
        window.focus();
        open(current);
      }
    });
    onCleanup(() => void off.then((stop) => stop()).catch(reportError));
  }
  workNotices.open = open;
  workNotices.spaceOf = (tabId) => {
    const view = workspace();
    const pane = view?.panes?.find((each) => each.tabId === tabId)?.pane;
    return view?.spaces.find((each) => each.id === pane?.spaceId)?.name;
  };
  onCleanup(() => {
    disposed = true;
    cancel();
    if (workNotices.open !== open) return;
    workNotices.open = undefined;
    workNotices.spaceOf = undefined;
  });
  if (!remote) return;
  const view = createMemo(() => workView(app));
  const enabled = () =>
    !summary?.value?.workOff &&
    app.remotePrefs?.value?.agentNotifications !== false;
  const tell = createWorkAlerts(
    open,
    () =>
      !disposed &&
      untrack(
        () =>
          enabled() && app.remotePrefs?.value?.agentNotificationSound !== false,
      ),
  );
  createEffect(
    () =>
      summary?.value && {
        rows: summary.value.work ?? [],
        view: view(),
        enabled: enabled(),
      },
    (now) => {
      if (now) tell(now.rows, now.view, now.enabled);
    },
  );
}
