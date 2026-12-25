import {
  type Accessor,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
} from "solid-js";
import { documentQuery, newDocumentNonce } from "./api";
import { whenSettled } from "./terminal/hiddenPanes";

export {
  isStaleRevisionError,
  isConfirmationRequiredError,
  isConflictError,
} from "./tabErrors";
export {
  MAX_STALE_RETRIES,
  hasPtyInSnapshot,
  createRemoteTabActions,
} from "./remoteTabActions";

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
