import type { AppAgents } from "@/app/appAgents";
import { reportError } from "@/app/close";
import { toast } from "@/ui/toast";
import { commands } from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { newRequestId } from "@/features/orchestration/approveGroup";
import type { WorkerResult } from "@/features/orchestration/WorkerPanel";

/** Focusing a tab, and starting, adopting and writing to agents. */
export function createAppAgentActions(app: AppAgents) {
  const {
    remote,
    remoteTabs,
    space,
    active,
    paneRuntime,
    ensureOrchestration,
    workersRequest,
    terminalFeature,
    remoteGrant,
    paneLeaves,
    later,
  } = app;
  later.focusTab = focusTab;
  later.insert = insert;
  function focusTab(tabId: number) {
    if (remote) {
      remoteTabs?.focusTab(tabId);
      return;
    }
    void commands
      .workspaceCommand({ kind: "focusTab", tabId })
      .catch(reportError);
  }
  /** Shows the tab and gives its terminal the keyboard, also when that tab is
   * on screen already or the closed panel gave the focus back elsewhere. */
  async function openTabToType(tabId: number) {
    focusTab(tabId);
    const terminals = remote
      ? await import("@/web/terminal/remoteFileDrop")
      : undefined;
    const deadline = Date.now() + 3000;
    while (space()?.activeTabId !== tabId) {
      if (Date.now() >= deadline) return;
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
    // After the pane is drawn: a hidden one refuses the focus.
    await new Promise((resolve) => setTimeout(resolve, 50));
    const tab = active();
    if (tab?.id !== tabId || tab.kind !== "terminal") return;
    if (terminals) {
      if (tab.activeLeafId != null)
        terminals.focusRemoteTerminal(tab.activeLeafId);
    } else paneRuntime.focusTab(tabId);
  }
  let startFlight: Promise<void> | undefined;
  let startRequest = { key: "", id: "" };
  function startWorkers(provider: string, command: string): Promise<void> {
    if (startFlight) return startFlight;
    const run = async () => {
      const key = `${provider}\u0000${command}\u00000`;
      if (startRequest.key !== key)
        startRequest = { key, id: newRequestId() };
      const scope = await ensureOrchestration();
      try {
        const result = await workersRequest<WorkerResult>({
          spaceId: scope.spaceId,
          bootId: scope.bootId,
          activationEpoch: scope.activationEpoch,
          kind: "startCoordinator",
          requestId: startRequest.id,
          provider,
          command,
          resume: false,
        });
        startRequest = { key: "", id: "" };
        if (result.tabId !== undefined) focusTab(result.tabId);
      } catch (error) {
        if (scope.switched) toast.error(errorMessage(error));
        throw error;
      }
    };
    const flight = run();
    startFlight = flight;
    const clear = () => {
      if (startFlight === flight) startFlight = undefined;
    };
    void flight.then(clear, clear);
    return flight;
  }
  const adoptFlights = new Map<number, Promise<void>>();
  function adopt(tabId: number, pane: number): Promise<void> {
    const existing = adoptFlights.get(tabId);
    if (existing) return existing;
    const run = async () => {
      const scope = await ensureOrchestration();
      try {
        const result = await workersRequest<WorkerResult>({
          spaceId: scope.spaceId,
          bootId: scope.bootId,
          activationEpoch: scope.activationEpoch,
          kind: "bindCoordinator",
          pane,
          enable: true,
        });
        const target = result.tabId ?? tabId;
        if (result.startText !== undefined)
          void insert(target, result.startText, pane);
        focusTab(target);
      } catch (error) {
        if (scope.switched) toast.error(errorMessage(error));
        throw error;
      }
    };
    const flight = run();
    adoptFlights.set(tabId, flight);
    const clear = () => {
      if (adoptFlights.get(tabId) === flight) adoptFlights.delete(tabId);
    };
    void flight.then(clear, clear);
    return flight;
  }
  async function insert(
    tabId: number,
    text: string,
    pane?: number,
    may?: () => boolean,
  ): Promise<boolean> {
    if (!remote) {
      return (await terminalFeature?.insert(tabId, text, pane, may)) ?? false;
    }
    if (!remoteGrant.input) {
      toast("This device has no input permission", {
        description: "Nothing was pasted.",
      });
      return false;
    }
    const tab = (space()?.tabs ?? []).find((item) => item.id === tabId);
    if (tab?.kind !== "terminal") {
      toast("Tab is gone", { description: "Nothing was pasted." });
      return false;
    }
    if (tab.private) {
      toast("Tab is private", { description: "Nothing was pasted." });
      return false;
    }
    const leaves = paneLeaves(tab.tree);
    let leaf = tab.activeLeafId;
    if (pane !== undefined) {
      if (!leaves.some((item) => item.id === pane)) {
        toast("Another pane is active", { description: "Nothing was pasted." });
        return false;
      }
      leaf = pane;
    } else if (tab.tree.kind !== "leaf") {
      toast("Another pane is active", { description: "Nothing was pasted." });
      return false;
    }
    if (leaf == null) {
      toast("Tab is gone", { description: "Nothing was pasted." });
      return false;
    }
    remoteTabs?.focusTab(tabId);
    if (tab.activeLeafId !== leaf || tab.tree.kind !== "leaf") {
      try {
        await commands.workspacePane(tabId, { kind: "focus", leafId: leaf });
      } catch (error) {
        reportError(error);
        return false;
      }
    }
    const mod = await import("@/web/terminal/remoteFileDrop");
    const deadline = Date.now() + 3000;
    let ready = false;
    let active = false;
    for (;;) {
      const current = space()?.tabs.find((item) => item.id === tabId);
      active =
        current?.kind === "terminal" &&
        current.activeLeafId === leaf &&
        space()?.activeTabId === tabId;
      if (active && mod.hasRemotePty(leaf) && mod.remoteTextReady(leaf)) {
        ready = true;
        break;
      }
      if (Date.now() >= deadline) break;
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
    if (!ready) {
      const current = space()?.tabs.find((item) => item.id === tabId);
      if (current?.kind !== "terminal") {
        toast("Tab is gone", { description: "Nothing was pasted." });
      } else if (current.private) {
        toast("Tab is private", { description: "Nothing was pasted." });
      } else if (!active) {
        toast("Another pane is active", { description: "Nothing was pasted." });
      } else if (!mod.remoteTextReady(leaf)) {
        toast("This terminal is not ready for text.", {
          description: "Nothing was pasted.",
        });
      } else {
        toast("Another pane is active", { description: "Nothing was pasted." });
      }
      return false;
    }
    if (may && !may()) return false;
    if (!mod.pasteRemoteCommand(leaf, text)) {
      toast("This terminal is not ready for text.", {
        description: "Nothing was pasted.",
      });
      return false;
    }
    return true;
  }
  async function setApprovalMode(mode: "ask" | "always"): Promise<void> {
    const scope = await ensureOrchestration();
    try {
      await workersRequest<WorkerResult>({
        spaceId: scope.spaceId,
        bootId: scope.bootId,
        activationEpoch: scope.activationEpoch,
        kind: "setApproval",
        mode,
      });
    } catch (error) {
      if (scope.switched) toast.error(errorMessage(error));
      throw error;
    }
  }
  return {
    adopt,
    focusTab,
    startWorkers,
    insert,
    openTabToType,
    setApprovalMode,
  };
}

export type AppAgentActions = AppAgents & ReturnType<typeof createAppAgentActions>;
