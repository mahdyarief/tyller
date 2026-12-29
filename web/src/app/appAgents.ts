import type { AppViews } from "@/app/AppViews";
import { commands } from "@/core/commands";
import { hasFullAccess } from "@/core/remoteWorkspace";
import { displayAgent } from "@/features/agents";
import { sessionStatus } from "@/features/agents/monitor/activity";
import type { RulesPlace } from "@/features/orchestration/rules";
import type { DetectedAgent } from "@/features/orchestration/WorkerPanel";
import { sshHosts } from "@/features/ssh/connections";
import { createEffect, createMemo, createRoot, createSignal } from "solid-js";

/** The agents found in the Space, the approval bar and turning workers on. */
export function createAppAgents(app: AppViews) {
  const {
    meta,
    space,
    remote,
    scopedTabs,
    entities,
    environment,
    sshHost,
    native,
    workspace,
    windowLabel,
    spaceContext,
    sidebarWorkers,
    panelContext,
    agentsContext,
    later,
  } = app;
  type PaneLeaf = { id: number };
  function paneLeaves(
    tree: import("@/core/commands").PaneNode_Serialize,
  ): PaneLeaf[] {
    if (tree.kind === "leaf") return [{ id: tree.id }];
    return tree.children.flatMap(paneLeaves);
  }
  const detectedAgents = createMemo<DetectedAgent[]>(() => {
    const id = meta()?.id;
    if (!id) return [];
    const spaceTabs = new Map(
      (space()?.tabs ?? []).map((tab) => [tab.id, tab]),
    );
    const titles = new Map(
      (space()?.tabs ?? [])
        .filter((tab) => tab.kind === "terminal" && !tab.private)
        .map((tab) => [tab.id, tab.title]),
    );
    const found = new Map<string, DetectedAgent>();
    if (remote) {
      for (const tab of scopedTabs?.snapshot()?.tabs ?? []) {
        if (tab.spaceId !== id || tab.kind !== "terminal" || !tab.agent)
          continue;
        const title = titles.get(tab.id);
        if (title === undefined) continue;
        const spaceTab = spaceTabs.get(tab.id);
        if (spaceTab?.kind !== "terminal") continue;
        const leaves = paneLeaves(spaceTab.tree);
        const kind = tab.agent.kind ?? "";
        const agentPane = tab.agent.pane;
        const pane =
          typeof agentPane === "number" &&
          leaves.some((leaf) => leaf.id === agentPane)
            ? agentPane
            : leaves.length === 1
              ? leaves[0]?.id
              : undefined;
        if (pane === undefined) continue;
        const status =
          tab.agent.silent && tab.agent.state === "idle"
            ? "running"
            : tab.agent.state;
        found.set(`${tab.id}:${pane}`, {
          tabId: tab.id,
          pane,
          title,
          name: kind ? displayAgent(kind) : "Agent",
          status,
          provider: kind || undefined,
        });
      }
    } else {
      for (const entity of Object.values(entities?.value ?? {})) {
        const { tabId, leafId, session, managed, activity } = entity;
        if (tabId == null) continue;
        const title = titles.get(tabId);
        if (title === undefined) continue;
        if (!session && !managed && !activity) continue;
        const status = managed?.pendingReview
          ? "needs-review"
          : (managed?.phase ??
            (session ? sessionStatus(session) : activity));
        if (!status) continue;
        const provider = session?.agent;
        const tab = spaceTabs.get(tabId);
        const leaves =
          tab?.kind === "terminal" ? paneLeaves(tab.tree) : [];
        const rawPane = leafId ?? managed?.leafId;
        const pane =
          rawPane != null
            ? leaves.some((leaf) => leaf.id === rawPane)
              ? rawPane
              : null
            : leaves.length === 1
              ? leaves[0]?.id
              : null;
        if (pane == null) continue;
        const key = `${tabId}:${pane}`;
        if (found.has(key) && !provider) continue;
        found.set(key, {
          tabId,
          pane,
          title,
          name: provider ? displayAgent(provider) : "Agent",
          status: String(status),
          provider,
        });
      }
    }
    return [...found.values()];
  });
  later.detectedAgents = detectedAgents;
  const localSpace = () => environment()?.kind === "local";
  later.localSpace = localSpace;
  const rulesPlace = (): RulesPlace | undefined => {
    const env = environment();
    const host = sshHost();
    return (
      env && {
        root: meta()?.root ?? null,
        env,
        canWrite: native || hasFullAccess(),
        blocked:
          host && sshHosts()[host]?.state !== "ready"
            ? `SSH host ${host} is not connected`
            : undefined,
      }
    );
  };
  const [barSlot, setBarSlot] = createSignal<HTMLElement>();
  const [panelBarSlot, setPanelBarSlot] = createSignal<HTMLElement>();
  const [heldDecisions, setHeldDecisions] = createSignal<
    Record<string, boolean | undefined>
  >({});
  function noteApprovalHold(key: string, held: boolean) {
    setHeldDecisions((previous) =>
      (previous[key] ?? false) === held
        ? previous
        : { ...previous, [key]: held },
    );
  }
  // A page may show any Space, a reloaded one often another than before, so a
  // decision waiting elsewhere is asked for here too. Another desktop window
  // asks for its own Spaces.
  const askingSpaces = createMemo(() =>
    (workspace()?.spaces ?? [])
      .filter(
        (space) =>
          !native ||
          space.id === meta()?.id ||
          (space.view ?? "main") === windowLabel,
      )
      .flatMap((space) => {
        const context = spaceContext(space);
        return context?.enabled ? [context] : [];
      }),
  );
  /** The board reads the Spaces of every window. */
  const boardSpaces = createMemo(() =>
    (workspace()?.spaces ?? []).flatMap((space) => {
      const context = spaceContext(space);
      const view = space.view ?? "main";
      return context?.enabled
        ? [
            {
              ...context,
              window: native && view !== windowLabel ? view : undefined,
              folder: (space.env?.kind ?? "local") === "local" ? (space.root ?? undefined) : undefined,
            },
          ]
        : [];
    }),
  );
  // Only the main window may open one; the others bring an open one forward.
  const showSpaceWindow = (spaceId: string) =>
    commands
      .openSpaceWindow(spaceId)
      .catch(() => commands.focusSpaceWindow(spaceId));
  const [waitingSpaces, setWaitingSpaces] = createSignal<
    Record<string, number | undefined>
  >({});
  /** Every Space that may have something for the bar. The host also counts a
   * task that only says "Needs you", for which the bar has no question. */
  const barKeys = createMemo(() => {
    const held = heldDecisions();
    const waiting = waitingSpaces();
    return askingSpaces()
      .filter(
        (space) =>
          held[space.key] || waiting[space.spaceId] === space.activationEpoch,
      )
      .map((space) => space.key);
  });
  /** The one bar on screen: it has a question, of the shown Space first. */
  const shownBar = createMemo(() => {
    const held = heldDecisions();
    const asking = askingSpaces().filter((space) => held[space.key]);
    return (asking.find((space) => space.spaceId === meta()?.id) ?? asking[0])
      ?.key;
  });
  const sidebarBoard = () => {
    const board = sidebarWorkers();
    const context = agentsContext();
    if (!board || !context || board.key !== context.key) return undefined;
    return board;
  };
  function readEnabledEpoch(spaceId: string, before: number) {
    const view = workspace();
    const current = view?.spaces.find((s) => s.id === spaceId);
    const control = current?.orchestration;
    const bootId = view?.stamp?.bootId;
    if (
      current &&
      control?.enabled &&
      control.activationEpoch !== before &&
      bootId
    )
      return { epoch: control.activationEpoch, bootId };
    return undefined;
  }
  function waitForEpoch(
    spaceId: string,
    before: number,
  ): Promise<{ epoch: number; bootId: string }> {
    const immediate = readEnabledEpoch(spaceId, before);
    if (immediate) return Promise.resolve(immediate);
    return new Promise((resolve, reject) => {
      let done = false;
      let dispose: () => void = () => {};
      const finish = (value: { epoch: number; bootId: string }) => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        dispose();
        resolve(value);
      };
      const timer = setTimeout(() => {
        if (done) return;
        done = true;
        dispose();
        reject(new Error("The Space did not turn on in time."));
      }, 5000);
      dispose = createRoot((root) => {
        createEffect(
          () => readEnabledEpoch(spaceId, before),
          (found) => {
            if (done) return;
            if (found) finish(found);
          },
        );
        return root;
      });
      if (done) dispose();
    });
  }
  async function ensureOrchestration(): Promise<{
    spaceId: string;
    bootId: string;
    activationEpoch: number;
    switched: boolean;
  }> {
    const context = panelContext();
    if (!context) throw new Error("No Space is open.");
    if (context.enabled)
      return {
        spaceId: context.spaceId,
        bootId: context.bootId,
        activationEpoch: context.activationEpoch,
        switched: false,
      };
    const control = meta()?.orchestration;
    const before = control?.activationEpoch ?? 0;
    await commands.workspaceCommand({
      kind: "setOrchestration",
      spaceId: context.spaceId,
      enabled: true,
      expectedRevision: control?.revision ?? 0,
      activationEpoch: before,
    });
    const next = await waitForEpoch(context.spaceId, before);
    return {
      spaceId: context.spaceId,
      bootId: next.bootId,
      activationEpoch: next.epoch,
      switched: true,
    };
  }
  return {
    ensureOrchestration,
    paneLeaves,
    sidebarBoard,
    localSpace,
    setBarSlot,
    panelBarSlot,
    barSlot,
    barKeys,
    askingSpaces,
    boardSpaces,
    showSpaceWindow,
    shownBar,
    noteApprovalHold,
    rulesPlace,
    detectedAgents,
    setPanelBarSlot,
    setWaitingSpaces,
  };
}

export type AppAgents = AppViews & ReturnType<typeof createAppAgents>;
