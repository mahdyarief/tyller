import {
  commands,
  renderedWorkspaceStamp,
  type Stamp,
  type WorkspaceCommand_Deserialize,
} from "@/core/commands";
import type { RemoteContext } from "@/core/remoteWorkspace";
import { setLeaveToMonitorHandler } from "@/features/web-remote/leaveToMonitor";
import { toast } from "@/ui/toast";
import {
  type Accessor,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
} from "solid-js";
import {
  documentQuery,
  newDocumentNonce,
  RemoteError,
  requestTabAction,
} from "./api";
import { whenSettled } from "./terminal/hiddenPanes";
import { createInputGuard } from "./terminal/inputGuard";
import { leavePage } from "./remoteApi";

export type RemotePane = {
  leafId: number;
  ptyId: number | null;
  /** It had a terminal that is gone, unlike one that is still to open. */
  ended?: boolean;
  active: boolean;
};

export type RemoteTab = {
  window: string;
  id: number;
  title: string;
  kind: string;
  spaceId?: string;
  workspace?: { key: string; label: string };
  spaceName?: string;
  spaceColor?: number;
  cwd?: string;
  mode?: "terminal" | "blocks";
  panes?: RemotePane[];
  agent?: {
    kind: string | null;
    state: string;
    silent?: boolean;
    quietSince?: number;
    pane?: number;
  } | null;
};

export type TabSnapshot = { version: number; tabs: RemoteTab[] };

/** Both shapes: api.ts `RemoteError` (status+code) and plain wire object `{code,version}` from runtime/internals.ts. */
export function isStaleRevisionError(error: unknown): boolean {
  if (error instanceof RemoteError)
    return error.status === 409 && error.code === "stale_revision";
  if (error && typeof error === "object") {
    const e = error as { code?: unknown; status?: unknown };
    if (e.code === "stale_revision")
      return e.status === undefined || e.status === 409;
  }
  return false;
}
export function isConfirmationRequiredError(error: unknown): boolean {
  if (error instanceof RemoteError)
    return error.status === 409 && error.code === "confirmation_required";
  if (error && typeof error === "object") {
    const e = error as { code?: unknown; status?: unknown };
    if (e.code === "confirmation_required")
      return e.status === undefined || e.status === 409;
  }
  return false;
}
export function isConflictError(error: unknown): boolean {
  if (isConfirmationRequiredError(error)) return false;
  if (error instanceof RemoteError) return error.status === 409;
  if (error && typeof error === "object") {
    const e = error as { code?: unknown; status?: unknown };
    return e.status === 409 || e.code === "stale_revision";
  }
  return false;
}

export type TabsStatus =
  | "connecting"
  | "live"
  | "reconnecting"
  | "unassigned"
  | "revoked"
  | "denied";

export type TabsSnapshotController = {
  snapshot: Accessor<TabSnapshot | null>;
  status: Accessor<TabsStatus>;
  nonce: Accessor<string>;
  /** Reconnect within the same document/epoch, keeping the nonce. */
  refresh: () => void;
  /** Explicit retry after epoch change/unassigned: fresh nonce/session. */
  retry: () => void;
};

export type TabsSnapshotOptions = {
  /** App pages bind their session; the monitor omits it. */
  session?: string;
  /** Supplied document nonce; minted fresh when absent. */
  documentNonce?: string;
};

/** Last delivered snapshot version, or null before the first frame. */

/** A safe-integer snapshot version, or null for malformed frames. */
export function parseSnapshot(data: string): TabSnapshot | null {
  try {
    const parsed = JSON.parse(data) as TabSnapshot;
    if (
      typeof parsed?.version !== "number" ||
      !Number.isSafeInteger(parsed.version) ||
      !Array.isArray(parsed.tabs)
    ) {
      return null;
    }
    return parsed;
  } catch {
    return null;
  }
}

const MAX_EXPIRED_REOPENS = 2;

/** Bounded stale-revision recovery: 1 initial attempt + this many retries. */
export const MAX_STALE_RETRIES = 3;
const STALE_RETRY_WAIT_MS = 3000;
/** The stream normally delivers the newer version on its own this fast. */
const STALE_PUSH_WAIT_MS = 1000;

/**
 * The registry's whole snapshot over SSE, as Solid signals.
 * A fresh document nonce binds this page's stream; the nonce is resent
 * on mutations (see api.ts). Hidden tabs give the connection back.
 * A closed stream is probed once against /api/me: 401 surfaces as
 * `revoked` (caller clears state and returns to pairing); an
 * authenticated session with `assigned: false` surfaces as stable
 * `unassigned`; an authenticated session whose stream expired (410)
 * reopens a bounded number of times with a fresh nonce; any other
 * authenticated denial is stable `denied` — no reload, no reconnect loop.
 */
export function createTabsSnapshot(
  options: TabsSnapshotOptions = {},
): TabsSnapshotController {
  const [snapshot, setSnapshot] = createSignal<TabSnapshot | null>(null);
  const [status, setStatus] = createSignal<TabsStatus>("connecting");
  // Keep the current value in a plain variable too: a fresh nonce must be
  // used by the very next connect() call, before a reactive write settles.
  let currentNonce = options.documentNonce ?? newDocumentNonce();
  const [nonce, setNonce] = createSignal(currentNonce);
  const session = options.session;
  let source: EventSource | null = null;
  let generation = 0;
  let probingGeneration = -1;
  let expiredReopens = 0;

  function closeSource() {
    source?.close();
    source = null;
  }

  function connect(gen: number) {
    const next = new EventSource(
      `/api/tabs${documentQuery(currentNonce, session)}`,
      { withCredentials: true },
    );
    source = next;
    next.addEventListener("tabs", (event) => {
      if (gen !== generation) return;
      const parsed = parseSnapshot((event as MessageEvent<string>).data);
      if (!parsed) return;
      expiredReopens = 0;
      setSnapshot(parsed);
      setStatus("live");
    });
    next.addEventListener("open", () => {
      if (gen === generation) setStatus("live");
    });
    next.addEventListener("access", (event) => {
      if (gen !== generation) return;
      let code = "";
      try {
        const parsed = JSON.parse(
          (event as MessageEvent<string>).data ?? "{}",
        ) as { code?: unknown };
        code = typeof parsed.code === "string" ? parsed.code : "";
      } catch {
        code = "";
      }
      setSnapshot(null);
      closeSource();
      generation += 1;
      const nextGen = generation;
      if (code === "unauthenticated") {
        setStatus("revoked");
        return;
      }
      // grant_changed: probe once for the current grant state.
      probe(nextGen);
    });
    next.addEventListener("error", () => {
      if (gen !== generation) return;
      if (next.readyState === (EventSource.CLOSED ?? 2)) {
        // Server refused the stream. Probe the session once: 401 means
        // unpaired/revoked; assigned=false means owner guidance; anything
        // else is a stable denial — never reload/reconnect in a loop.
        setSnapshot(null);
        probe(gen);
      } else {
        setStatus("reconnecting");
      }
    });
  }

  function reopenWithFreshNonce() {
    generation += 1;
    const gen = generation;
    closeSource();
    setSnapshot(null);
    currentNonce = newDocumentNonce();
    setNonce(currentNonce);
    setStatus("connecting");
    if (document.visibilityState !== "hidden") connect(gen);
  }

  function probe(gen: number) {
    if (probingGeneration === gen) return;
    probingGeneration = gen;
    setStatus("reconnecting");
    void fetch("/api/me", { credentials: "same-origin" })
      .then(async (response) => {
        if (gen !== generation) return;
        if (response.status === 401)
          return void (setSnapshot(null), setStatus("revoked"));
        let body: { assigned?: unknown } | null = null;
        try {
          body =
            typeof response.json === "function" ? await response.json() : null;
        } catch {
          body = null;
        }
        if (gen !== generation) return;
        if (body?.assigned === false)
          return void (setSnapshot(null), setStatus("unassigned"));
        if (body?.assigned === true && expiredReopens < MAX_EXPIRED_REOPENS) {
          expiredReopens += 1;
          reopenWithFreshNonce();
          return;
        }
        setSnapshot(null);
        setStatus("denied");
      })
      .catch(() => {
        if (gen === generation) setStatus("denied");
      });
  }

  function refresh(): void {
    generation += 1;
    const gen = generation;
    closeSource();
    setSnapshot(null);
    setStatus("connecting");
    if (document.visibilityState !== "hidden") connect(gen);
  }

  function retry(): void {
    expiredReopens = 0;
    probingGeneration = -1;
    reopenWithFreshNonce();
  }

  const onVisibility = () => {
    if (document.visibilityState === "hidden") {
      generation += 1;
      closeSource();
    } else if (
      !source &&
      status() !== "denied" &&
      status() !== "revoked" &&
      status() !== "unassigned"
    ) {
      generation += 1;
      connect(generation);
    }
  };
  document.addEventListener("visibilitychange", onVisibility);
  if (document.visibilityState !== "hidden") connect(generation);

  onCleanup(() => {
    generation += 1;
    document.removeEventListener("visibilitychange", onVisibility);
    closeSource();
  });

  return { snapshot, status, nonce, refresh, retry };
}

export function panes(tab: RemoteTab): RemotePane[] {
  return tab.panes ?? [];
}

export function activePane(tab: RemoteTab): RemotePane | null {
  const list = panes(tab);
  return list.find((pane) => pane.active) ?? list[0] ?? null;
}

/** How long the Spaces stay subscribed after their menu closed on a choice. */
const MENU_HOLD_MS = 3000;

/**
 * The Spaces whose tabs /app/ keeps subscribed, so that a switch has them at
 * once: the shown one, then others, last shown first. They are added one by
 * one, so a quick switch waits for one request at most. While the Spaces menu
 * is open, which subscribes to all of them anyway, all are held.
 */
export function createHeldSpaces(options: {
  /** The Spaces this page hosts, in list order. */
  spaces: () => readonly string[];
  active: () => string | undefined;
  /** What the shown Space shows; undefined until the host sent its tabs. */
  shown: () => "terminal" | "other" | undefined;
  answered: (id: string) => boolean;
  menuOpen: () => boolean;
  /** Most Spaces to hold beside the shown one. */
  limit: () => number;
}): Accessor<string[]> {
  const [recent, setRecent] = createSignal<string[]>([]);
  createEffect(options.active, (id) => {
    if (id) setRecent((ids) => [id, ...ids.filter((other) => other !== id)]);
  });
  const [menu, setMenu] = createSignal(false);
  createEffect(options.menuOpen, (open) => {
    if (open) return void setMenu(true);
    const timer = setTimeout(() => setMenu(false), MENU_HOLD_MS);
    return () => clearTimeout(timer);
  });
  const [others, setOthers] = createSignal(0);
  const held = createMemo(() => {
    const id = options.active();
    const spaces = options.spaces();
    const order = [...new Set([...(id ? [id] : []), ...recent(), ...spaces])]
      .filter((other) => spaces.includes(other));
    if (menu()) return order;
    const count = Math.min(others(), options.limit());
    return count ? order.slice(0, count + 1) : [];
  });
  createEffect(
    () => {
      const shown = options.shown();
      const count = others();
      const more =
        count < Math.min(options.limit(), options.spaces().length - 1);
      return shown && more && held().every(options.answered)
        ? ([shown, count] as const)
        : null;
    },
    (step) => {
      if (!step) return;
      return whenSettled(() => setOthers(step[1] + 1), step[0] === "terminal");
    },
  );
  return held;
}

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
