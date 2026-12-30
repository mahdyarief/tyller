import type { AppBase } from "@/app/appBase";
import { keyedTopic } from "@/core/keyedTopic";
import { useTopic } from "@/core/state";
import type {
  BoardCard,
  BoardView,
} from "@/features/orchestration/board/boardState";
import type { WorkerResult } from "@/features/orchestration/WorkerPanel";
import { createWorkerSnapshot } from "@/features/orchestration/workerSessionModel";
import { workerBoard } from "@/features/orchestration/workerStatus";
import { invoke } from "@tauri-apps/api/core";
import {
  type Accessor,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
} from "solid-js";

const PANEL_COLUMN_QUERY = "(min-width: 1100px)";

function usePanelColumn(): Accessor<boolean> {
  if (typeof matchMedia !== "function") return () => false;
  const list = matchMedia(PANEL_COLUMN_QUERY);
  const [matches, setMatches] = createSignal(list.matches);
  const onChange = (event: MediaQueryListEvent) => setMatches(event.matches);
  list.addEventListener?.("change", onChange);
  onCleanup(() => list.removeEventListener?.("change", onChange));
  return matches;
}

/** The Agents and Usage panel, and the workers of the shown Space. */
export function createAppWorkers(app: AppBase) {
  const { drawerMode, remoteContext, meta, workspace } = app;
  const [panelKind, setPanelKind] = createSignal<"agents" | "usage">();
  const [openRun, setOpenRun] = createSignal<
    { runId: string } | { taskId: number; key: string }
  >();
  let panelReturnFocus: HTMLElement | null = null;
  function openPanel(kind: "agents" | "usage") {
    if (panelKind() === undefined) {
      const current = document.activeElement;
      panelReturnFocus =
        current instanceof HTMLElement && current !== document.body
          ? current
          : null;
    }
    setPanelKind(kind);
  }
  function closePanel(restoreFocus = true) {
    if (panelKind() === undefined) return;
    setPanelKind(undefined);
    setOpenRun(undefined);
    const target = panelReturnFocus;
    panelReturnFocus = null;
    if (restoreFocus && target?.isConnected) queueMicrotask(() => target.focus());
  }
  function toggleAgentsPanel() {
    if (!agentsContext()) return;
    if (panelKind() === "agents") closePanel();
    else openPanel("agents");
  }
  function toggleUsagePanel() {
    if (panelKind() === "usage") closePanel();
    else openPanel("usage");
  }
  /** The open task board, and the Space it starts with. */
  const [board, setBoard] = createSignal<{ spaceId?: string }>();
  const [visibleDecisions, setVisibleDecisions] = createSignal<
    readonly BoardCard[]
  >([]);
  const boardView: BoardView = { onVisible: setVisibleDecisions };
  const spacePanelKey = createMemo(
    () => `${remoteContext?.session.label ?? "local"}:${meta()?.id ?? ""}`,
  );
  createEffect(spacePanelKey, () => {
    setPanelKind(undefined);
    setOpenRun(undefined);
    panelReturnFocus = null;
  });
  const spaceContext = (current: ReturnType<typeof meta>) => {
    const bootId = workspace()?.stamp?.bootId;
    if (!bootId || !current) return;
    const control = current.orchestration;
    const activationEpoch = control?.activationEpoch ?? 0;
    return {
      name: current.name,
      spaceId: current.id,
      bootId,
      enabled: control?.enabled === true,
      revision: control?.revision ?? 0,
      activationEpoch,
      key: JSON.stringify([bootId, current.id, activationEpoch]),
    };
  };
  // Equal for the same Space sent again: a new value would rebuild the panel,
  // whose subscription makes the host send everything once more, without end.
  const panelContext = createMemo(() => spaceContext(meta()), {
    equals: (a, b) => JSON.stringify(a) === JSON.stringify(b),
  });
  const agentsContext = createMemo(() => {
    const context = panelContext();
    return context?.enabled ? context : undefined;
  });
  const panelColumn = usePanelColumn();
  const panelOpen = () =>
    panelKind() === "agents"
      ? !!agentsContext()
      : panelKind() === "usage" && !!panelContext();
  /** The open panel lies over the terminal and what is below it. */
  const panelCovers = () => panelOpen() && (drawerMode() || !panelColumn());
  createEffect(agentsContext, (context) => {
    if (!context && panelKind() === "agents") closePanel();
  });
  type WorkerCall = {
    spaceId: string;
    bootId: string;
    activationEpoch: number;
    kind: string;
    [key: string]: unknown;
  };
  function workersRequest<T = WorkerResult>(request: WorkerCall): Promise<T> {
    const { spaceId, bootId, activationEpoch, ...action } = request;
    return invoke<T>("orchestration_workers", {
      ...(action.kind === "resolveArtifact" && { open: true }),
      request: { spaceId, bootId, activationEpoch, action },
    });
  }
  const workersTopic = keyedTopic(
    () => agentsContext()?.spaceId,
    (spaceId) =>
      useTopic(`workers:${spaceId}`) as {
        value?: {
          activationEpoch: number;
          revision: number;
          waiting?: number;
        };
      },
  );
  // Keep one store per Space activation. While mounted, Tasks owns the
  // revision subscription and applies its action replies to the same store.
  const workerKey = createMemo(() => agentsContext()?.key);
  const workerSnapshot = createMemo(() => workerKey() ? createWorkerSnapshot() : undefined);
  // The panel also mounts rows behind Sessions. Only count decisions on
  // screen in this activation, even when the same task number exists elsewhere.
  const [panelRows, setPanelRows] = createSignal<{
    key: string;
    ids: ReadonlySet<number>;
  }>();
  function observePanel(element: () => HTMLElement, key: string) {
    createEffect(
      () =>
        !board() && workerKey() === key
          ? workerSnapshot()?.catalog[0]()?.tasks
          : undefined,
      (tasks) => {
        setPanelRows(undefined);
        if (!tasks?.length) return;
        const waiting = new Set(
          tasks
            .filter((task) => task.status === "needs_you")
            .map((task) => task.id),
        );
        if (!waiting.size) return;
        const ids = new Set<number>();
        let active = true;
        const observer =
          typeof IntersectionObserver === "undefined"
            ? undefined
            : new IntersectionObserver((entries) => {
                if (!active) return;
                for (const entry of entries) {
                  const id = Number(entry.target.getAttribute("data-task-id"));
                  if (entry.isIntersecting && entry.intersectionRatio > 0)
                    ids.add(id);
                  else ids.delete(id);
                }
                setPanelRows({ key, ids: new Set(ids) });
              });
        for (const row of element().querySelectorAll("[data-task-id]")) {
          const id = Number(row.getAttribute("data-task-id"));
          if (!waiting.has(id)) continue;
          if (observer) observer.observe(row);
          else if (!row.closest(".hidden, [hidden]")) ids.add(id);
        }
        if (!observer) setPanelRows({ key, ids });
        return () => {
          active = false;
          observer?.disconnect();
        };
      },
    );
    onCleanup(() => setPanelRows(undefined));
  }
  const workerEnd = (leafId: number) =>
    workerSnapshot()?.catalog[0]()?.ended?.find(end => end.pane === leafId);
  /** `key`: only while that activation of a Space is on screen. */
  const openChatTask = (taskId: number, key?: string) => {
    const context = agentsContext();
    if (!context || (key && key !== context.key)) return;
    setOpenRun({ taskId, key: context.key });
    openPanel("agents");
  };
  const openTask = (runId: string) => {
    if (!agentsContext()) return;
    setOpenRun({ runId });
    openPanel("agents");
  };
  const sidebarWorkers = createMemo(() => {
    const snapshot = workerSnapshot();
    const result = snapshot?.catalog[0]();
    if (!snapshot || !result) return;
    return { key: workerKey(), ...workerBoard({ ...result, runs: snapshot.runs[0]() }) };
  });
  let sidebarWorkersQuery = "";
  let sidebarWorkersSeq = 0;
  createEffect(
    () => {
      const context = agentsContext();
      const topic = workersTopic();
      if (!context || panelKind() === "agents") return null;
      const revision =
        topic?.value?.activationEpoch === context.activationEpoch
          ? topic.value.revision
          : undefined;
      return { context, queryKey: `${context.key}:${revision ?? "none"}` };
    },
    (value) => {
      if (!value) {
        sidebarWorkersSeq++;
        sidebarWorkersQuery = "";
        return;
      }
      if (value.queryKey === sidebarWorkersQuery) return;
      sidebarWorkersQuery = value.queryKey;
      const context = value.context;
      const current = ++sidebarWorkersSeq;
      void workersRequest<WorkerResult>({
        spaceId: context.spaceId,
        bootId: context.bootId,
        activationEpoch: context.activationEpoch,
        kind: "list",
      })
        .then((result) => {
          if (current !== sidebarWorkersSeq) return;
          const snapshot = workerSnapshot();
          snapshot?.runs[1](result.runs ?? []);
          snapshot?.catalog[1](result);
        })
        .catch(() => {
          if (current !== sidebarWorkersSeq) return;
          const snapshot = workerSnapshot();
          snapshot?.runs[1]([]);
          snapshot?.catalog[1](undefined);
        });
    },
  );
  return {
    workerEnd,
    workerSnapshot,
    openTask,
    toggleAgentsPanel,
    spaceContext,
    sidebarWorkers,
    panelContext,
    agentsContext,
    workersRequest,
    panelKind,
    panelRows,
    observePanel,
    panelColumn,
    panelOpen,
    panelCovers,
    toggleUsagePanel,
    closePanel,
    openRun,
    openChatTask,
    board,
    boardView,
    visibleDecisions,
    setBoard,
  };
}

export type AppWorkers = AppBase & ReturnType<typeof createAppWorkers>;
