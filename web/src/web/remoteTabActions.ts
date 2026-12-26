import {
  commands,
  renderedWorkspaceStamp,
  type Stamp,
  type WorkspaceCommand_Deserialize,
} from "@/core/commands";
import type { RemoteContext } from "@/core/remoteWorkspace";
import { setLeaveToMonitorHandler } from "@/features/web-remote/leaveToMonitor";
import { toast } from "@/ui/toast";
import { createEffect, createSignal, onCleanup } from "solid-js";
import { requestTabAction } from "./api";
import { createInputGuard } from "./terminal/inputGuard";
import { leavePage } from "./remoteApi";
import { isConflictError, isStaleRevisionError } from "./tabErrors";
import type { TabsSnapshotController } from "./tabs";

/** Bounded stale-revision recovery: 1 initial attempt + this many retries. */
export const MAX_STALE_RETRIES = 3;
const STALE_RETRY_WAIT_MS = 3000;
/** The stream normally delivers the newer version on its own this fast. */
const STALE_PUSH_WAIT_MS = 1000;

/** True when the tabs SSE snapshot shows a PTY target for `tabId`. */
export function hasPtyInSnapshot(
  tabs: Pick<TabsSnapshotController, "snapshot">,
  tabId: number,
): boolean {
  const entry = tabs
    .snapshot()
    ?.tabs.find((candidate) => candidate.id === tabId);
  return (entry?.panes ?? []).some((pane) => pane.ptyId !== null);
}

/**
 * Remote tab mutations go through POST /api/tabs bound to the last delivered
 * snapshot version; a returned tabId selects the tab once the scoped space
 * view delivers it.
 */
export function createRemoteTabActions(
  tabs: TabsSnapshotController,
  context: RemoteContext,
  spaceId: () => string | undefined,
  tabIds: () => readonly number[],
  reportError: (error: unknown) => void,
  version: () => number | null = () => tabs.snapshot()?.version ?? null,
  /** The live workspace stamp, read at dispatch; null before first publish. */
  stamp: () => Stamp | null = () => renderedWorkspaceStamp(),
  /**
   * Whether a tab id currently has a PTY target in the rendered workspace
   * snapshot. Optional because App.tsx already wires the workspace view
   * elsewhere; when absent, terminal focus uses a bounded timeout on the
   * tabs snapshot (`ptyId` there) instead of the workspace projection.
   */
  /** Defaults to the tabs snapshot (`ptyId` there); injectable for tests. */
  hasPty: (tabId: number) => boolean = (tabId) => hasPtyInSnapshot(tabs, tabId),
  /** The active tab id as currently rendered; observed by `inputPending`. */
  activeTabId?: () => number | undefined,
) {
  const [pending, setPending] = createSignal<number | null>(null);
  const pendingMode = { current: null as "terminal" | "blocks" | null };
  // Keyboard handlers can run before Solid flushes signal writes. Close the
  // gate synchronously, then wait for both the command and its projection.
  let inputGen = 0;
  let waitingFor: (() => boolean) | null = null;
  function beginInputGate() {
    waitingFor = () => true;
    return ++inputGen;
  }
  function inputPending() {
    if (waitingFor?.()) return true;
    waitingFor = null;
    return false;
  }
  createEffect(
    () => [activeTabId?.(), spaceId()] as const,
    () => {
      inputPending();
    },
  );
  async function selectTarget(
    gen: number,
    command: Extract<WorkspaceCommand_Deserialize, { kind: "focusTab" | "switchSpace" }>,
  ) {
    const ok = await workspaceAction(command);
    if (gen !== inputGen) return;
    waitingFor = !ok
      ? null
      : command.kind === "switchSpace"
        ? () => spaceId() !== command.spaceId
        : () => !!activeTabId && activeTabId() !== command.tabId;
    inputPending();
  }
  let pendingGen = 0;
  function focusPending(tabId: number) {
    if (pendingGen === inputGen) void selectTarget(pendingGen, { kind: "focusTab", tabId });
  }
  // One at a time: each action moves the version, so quick repeats would
  // refuse one another.
  let last: Promise<unknown> = Promise.resolve();
  createEffect(
    () => [pending(), tabIds(), tabs.snapshot()] as const,
    ([id, ids]) => {
      if (id === null || !ids.includes(id)) return;
      if (pendingMode.current === "terminal" && !hasPty(id)) return;
      setPending(null);
      pendingMode.current = null;
      focusPending(id);
    },
  );
  // Bounded fallback: a terminal tab whose PTY never arrives still focuses
  // (best effort) instead of leaving the pending focus dangling forever.
  createEffect(
    () => pending(),
    (id) => {
      if (id === null || pendingMode.current !== "terminal") return;
      const timer = setTimeout(() => {
        if (pending() !== id) return;
        setPending(null);
        pendingMode.current = null;
        focusPending(id);
      }, STALE_RETRY_WAIT_MS);
      onCleanup(() => clearTimeout(timer));
    },
  );
  // Wait until a refreshed snapshot delivers a version newer than the one
  // that just went stale, so the retry carries the latest stamp.
  function waitFreshVersion(
    stale: number | null,
    wait = STALE_RETRY_WAIT_MS,
  ): Promise<number | null> {
    return new Promise((resolve) => {
      const deadline = Date.now() + wait;
      const poll = () => {
        const current = version();
        if (current !== null && current !== stale) return resolve(current);
        if (Date.now() >= deadline) return resolve(current);
        setTimeout(poll, 25);
      };
      poll();
    });
  }
  function markPending(gen: number, tabId: number | null, mode: "terminal" | "blocks") {
    if (gen !== inputGen) return;
    if (tabId === null) {
      waitingFor = null;
      return;
    }
    pendingGen = gen;
    pendingMode.current = mode;
    setPending(tabId);
  }
  function action(
    payload: Parameters<typeof requestTabAction>[0],
    select = false,
    propagate = false,
  ): Promise<number | null> {
    const id = spaceId();
    if (!id) return Promise.resolve(null);
    const gateGen = select ? beginInputGate() : 0;
    const body = { ...payload, spaceId: id };
    const mode =
      payload.action === "new" && payload.mode === "blocks" ? "blocks" : "terminal";
    const run = async (): Promise<number | null> => {
      // Always stamp with the latest delivered snapshot version at dispatch;
      // there is none while the stream reconnects.
      let base = version() ?? (await waitFreshVersion(null));
      try {
        const tabId = await requestTabAction(body, base, tabs.nonce(), context.session.id);
        if (select) markPending(gateGen, tabId, mode);
        return tabId;
      } catch (error: unknown) {
        let current = error;
        // Bounded multi-revision recovery: the backend may publish several
        // successive revisions (e.g. open_tab then PTY attach), so retry
        // up to MAX_STALE_RETRIES times, each with a strictly newer version.
        for (let attempt = 0; attempt < MAX_STALE_RETRIES; attempt += 1) {
          if (!isConflictError(current)) break;
          let fresh = await waitFreshVersion(base, STALE_PUSH_WAIT_MS);
          if (fresh === null || fresh === base) {
            // Reopening drops the snapshot, and the host refuses this page
            // until the new stream is bound: only when nothing was pushed.
            tabs.refresh();
            fresh = await waitFreshVersion(base);
          }
          if (fresh === null || fresh === base) break;
          base = fresh;
          try {
            const tabId = await requestTabAction(
              body,
              base,
              tabs.nonce(),
              context.session.id,
            );
            if (select) markPending(gateGen, tabId, mode);
            return tabId;
          } catch (retryError) {
            current = retryError;
          }
        }
        const code =
          typeof current === "object" && current !== null
            ? (current as { code?: unknown }).code
            : null;
        if (select && gateGen === inputGen) waitingFor = null;
        if (code === "confirmation_required") throw current;
        if (propagate) throw current;
        reportError(current);
        return null;
      }
    };
    const result = last.then(run);
    last = result.catch(() => {});
    return result;
  }
  // Wait for the next workspace revision, so a stale command retries against
  // a stamp the host has already published.
  function waitFreshStamp(stale: Stamp | null): Promise<Stamp | null> {
    return new Promise((resolve) => {
      const deadline = Date.now() + STALE_RETRY_WAIT_MS;
      const poll = () => {
        const current = stamp();
        if (
          current &&
          (!stale ||
            current.rev !== stale.rev ||
            current.bootId !== stale.bootId)
        )
          return resolve(current);
        if (Date.now() >= deadline) return resolve(current);
        setTimeout(poll, 25);
      };
      poll();
    });
  }
  function workspaceAction(command: WorkspaceCommand_Deserialize): Promise<boolean> {
    const bootId = stamp()?.bootId;
    const result = last.then(async (): Promise<boolean> => {
      let base = stamp();
      if (!base) {
        reportError(new Error("workspace stamp is not available yet"));
        return false;
      }
      // Bounded multi-revision recovery: new terminal tabs publish two
      // successive revs (open_tab, then PTY attach), so a single retry
      // still races. Retry up to MAX_STALE_RETRIES times (4 attempts max),
      // each waiting for a strictly newer rendered stamp.
      for (let attempt = 0; attempt <= MAX_STALE_RETRIES; attempt += 1) {
        // Tab ids start again with the host: the id may name another tab now.
        if ("tabId" in command && bootId && base.bootId !== bootId) return false;
        try {
          // The rendered stamp is a live Solid store. Keep the revision we
          // sent even when a new snapshot mutates that store during the RPC.
          base = { bootId: base.bootId, rev: base.rev };
          await commands.workspaceCommand(command, base);
          return true;
        } catch (error) {
          const fresh: Stamp | null =
            attempt < MAX_STALE_RETRIES && isStaleRevisionError(error)
              ? await waitFreshStamp(base)
              : null;
          if (
            !fresh ||
            (fresh.rev === base.rev && fresh.bootId === base.bootId)
          ) {
            reportError(error);
            return false;
          }
          base = fresh;
        }
      }
      return false;
    });
    last = result.catch(() => {});
    return result;
  }
  // The monitor lists the host's main window: this page's spaces go back
  // there first, and their shells keep running.
  onCleanup(
    setLeaveToMonitorHandler(async () => {
      let stay: number;
      try {
        stay = await leavePage();
      } catch (error) {
        console.error("[tyller] handing spaces to main failed:", error);
        toast.error("Could not move your tabs", {
          id: "leave-to-monitor",
          description: "They are still here. Try again in a moment.",
        });
        return false;
      }
      if (stay > 0)
        toast(`Save or close ${stay} tab(s) first`, {
          description:
            "Private terminals and unsaved editors cannot move to the monitor.",
        });
      return stay === 0;
    }),
  );
  return {
    inputPending,
    allowInput: createInputGuard(inputPending, (message) => toast(message, { id: "terminal-input-transition" })),
    focusTab(tabId: number) {
      void selectTarget(beginInputGate(), { kind: "focusTab", tabId });
    },
    switchSpace(spaceId: string) {
      void selectTarget(beginInputGate(), { kind: "switchSpace", spaceId });
    },
    /** A command of this page, after those before it and with a fresh stamp. */
    run: workspaceAction,
    newTab(mode: "terminal" | "blocks" | "private", shell?: string) {
      return action({ action: "new", spaceId: spaceId() ?? "", mode, shell }, true).catch(() => null);
    },
    // The host opens the group and types the command into each shell.
    launchAgents(title: string, instances: number, command: string) {
      void action(
        {
          action: "agents",
          spaceId: spaceId() ?? "",
          title,
          instances,
          command,
        },
        true,
      ).catch(() => {});
    },
    closeTab(tabId: number, confirmed = false, group = false) {
      return action(
        {
          action: "close",
          window: "main",
          spaceId: spaceId() ?? "",
          tabId,
          confirmed,
          ...(group && { group }),
          bootId: stamp()?.bootId,
        },
        false,
        true,
      );
    },
  };
}
