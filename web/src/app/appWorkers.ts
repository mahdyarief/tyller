import type { AppBase } from "@/app/appBase";
import { useTopic } from "@/core/state";
import { keyedTopic } from "@/core/keyedTopic";
import type { WorkerEnd } from "@/features/terminal/EndedTerminal";
import type {
  WorkerRequest,
  WorkerResult,
} from "@/features/orchestration/WorkerPanel";
import { workerStatus } from "@/features/orchestration/workerStatus";
import { invoke } from "@tauri-apps/api/core";
import { createEffect, createMemo, createSignal } from "solid-js";

/** The Agents and Usage panel, and the workers of the shown Space. */
export function createAppWorkers(app: AppBase) {
  const {
    remoteContext,
    meta,
    workspace,
    native,
  } = app;
  const [panelKind, setPanelKind] = createSignal<"agents" | "usage">();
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
  function closePanel() {
    if (panelKind() === undefined) return;
    setPanelKind(undefined);
    const target = panelReturnFocus;
    panelReturnFocus = null;
    if (target?.isConnected) queueMicrotask(() => target.focus());
  }
  function toggleAgentsPanel() {
    if (panelKind() === "agents") closePanel();
    else openPanel("agents");
  }
  function toggleUsagePanel() {
    if (panelKind() === "usage") closePanel();
    else openPanel("usage");
  }
  const spacePanelKey = createMemo(
    () => `${remoteContext?.session.label ?? "local"}:${meta()?.id ?? ""}`,
  );
  createEffect(spacePanelKey, () => {
    setPanelKind(undefined);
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
  const canManageWorkers = () =>
    native ||
    (meta() as { orchestrationManage?: boolean } | undefined)
      ?.orchestrationManage === true;
  const [workerRights, setWorkerRights] = createSignal<
    Record<string, boolean>
  >({});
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
      request: { spaceId, bootId, activationEpoch, action },
    }).then((result) => {
      if (
        action.kind === "list" &&
        result &&
        typeof (result as WorkerResult).canStart === "boolean"
      ) {
        const can = (result as WorkerResult).canStart === true;
        setWorkerRights((previous) =>
          previous[spaceId] === can
            ? previous
            : { ...previous, [spaceId]: can },
        );
      }
      return result;
    });
  }
  async function panelSend(request: WorkerRequest): Promise<WorkerResult> {
    const context = panelContext();
    if (
      request.kind === "list" &&
      context?.spaceId === request.spaceId &&
      !context.enabled
    ) {
      // The host names the options it adds; without the right to view it refuses.
      const manage = canManageWorkers();
      return workersRequest<WorkerResult>(request).catch(() => ({
        runs: [],
        canStart: manage,
        canManage: manage,
      }));
    }
    return workersRequest<WorkerResult>(request);
  }
  const workersTopic = keyedTopic(
    () => {
      const context = panelContext();
      return context?.enabled ? context.spaceId : undefined;
    },
    (spaceId) =>
      useTopic(`workers:${spaceId}`) as {
        value?: {
          activationEpoch: number;
          revision: number;
          waiting?: number;
        };
      },
  );
  const [workerEnds, setWorkerEnds] = createSignal<WorkerEnd[]>([]);
  const workerEnd = (leafId: number) =>
    workerEnds().find((end) => end.pane === leafId);
  const [openRun, setOpenRun] = createSignal<{ runId: string }>();
  const openTask = (runId: string) => {
    setOpenRun({ runId });
    openPanel("agents");
  };
  const [sidebarWorkers, setSidebarWorkers] = createSignal<{
    spaceId: string;
    key: string;
    coordinator?: {
      tabId?: number;
      name?: string;
      state?: string;
      provider?: string;
    };
    children: {
      tabId?: number;
      tabName: string;
      title?: string;
      provider?: string;
      status: string;
      updatedAt?: number;
    }[];
  }>();
  let sidebarWorkersQuery = "";
  let sidebarWorkersSeq = 0;
  createEffect(
    () => {
      const context = panelContext();
      const topic = workersTopic();
      if (!context?.enabled) return null;
      const revision =
        topic?.value?.activationEpoch === context.activationEpoch
          ? topic.value.revision
          : undefined;
      return { context, queryKey: `${context.key}:${revision ?? "none"}` };
    },
    (value) => {
      if (!value) {
        setSidebarWorkers(undefined);
        setWorkerEnds([]);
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
          const state = result.coordinatorState;
          setWorkerEnds(result.ended ?? []);
          setSidebarWorkers({
            spaceId: context.spaceId,
            key: context.key,
            coordinator: state
              ? {
                  tabId: state.tabId,
                  name: state.name,
                  state: state.state,
                  provider: state.provider,
                }
              : undefined,
            children: (result.runs ?? [])
              .filter((run) => run.child)
              .map((run) => ({
                tabId: run.tabId,
                tabName: run.tabName,
                title: run.title,
                provider: run.provider,
                status: workerStatus(run, result.tasks),
                updatedAt: run.updatedAt,
              })),
          });
        })
        .catch(() => {
          if (current !== sidebarWorkersSeq) return;
          setSidebarWorkers((previous) =>
            previous?.spaceId === context.spaceId ? undefined : previous,
          );
        });
    },
  );
  return {
    workerEnd,
    openTask,
    toggleAgentsPanel,
    spaceContext,
    sidebarWorkers,
    panelContext,
    workerRights,
    workersRequest,
    canManageWorkers,
    panelKind,
    toggleUsagePanel,
    panelSend,
    closePanel,
    openRun,
  };
}

export type AppWorkers = AppBase & ReturnType<typeof createAppWorkers>;
