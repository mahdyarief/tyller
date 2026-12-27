import { desktopInput, desktopFit, forgetGrid } from "./desktopControl";
import type { TerminalGpuTheme } from "@/features/terminal/ghostty/gpu/terminalVisuals";
import { NativeTerminalInitializationError } from "@/features/terminal/ghostty/initializeTerminalCore";
import {
  type PtyNativeOutput,
  PtyOutputHub,
  type PtyStreamTransport,
} from "@/features/terminal/lib/PtyOutputHub";
import {
  PtyOutputReceiver,
  type PtyOutputStatus,
} from "@/features/terminal/lib/PtyOutputReceiver";
import {
  bindLeafPty,
  leafPresentationClass,
  type PtyPresentationClass,
  ptyPresentationDiagnostics,
  unbindLeafPty,
} from "@/features/terminal/lib/ptyPresentation";
import { tokenBytes } from "@/features/terminal/lib/ptyWire";
import {
  DisconnectedPaneError,
  paneKeyOf,
  resolvePane,
  type Attachment,
  type PtyLifecycleSeam,
  type WorkspaceProjection,
} from "@/features/terminal/lib/ptyLifecycleSeam";
import type { WorkspaceEnv } from "@/core/commands";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";

const textEncoder = new TextEncoder();
const receivers = new Map<number, PtyOutputReceiver>();

/**
 * The webview side of the `tyller-pty` scheme. Requests are plain `fetch`es to
 * a custom protocol (the same mechanism Tauri's own IPC uses), so no per-chunk
 * channel eval or per-acknowledgement invoke is needed.
 */
function tauriTransport(streamOpen: PtyIpc["streamOpen"]): PtyStreamTransport {
  const request = (
    path: string,
    body: Uint8Array<ArrayBuffer>,
    signal?: AbortSignal,
  ) =>
    fetch(convertFileSrc(path, "tyller-pty"), {
      method: "POST",
      body,
      signal,
      cache: "no-store",
      credentials: "omit",
      referrerPolicy: "no-referrer",
    });
  return {
    open: async () => tokenBytes(await streamOpen()),
    poll: async (body, signal) => {
      const response = await request("poll", body, signal);
      return {
        status: response.status,
        body: new Uint8Array(await response.arrayBuffer()),
      };
    },
    ack: async (body) => {
      const response = await request("ack", body);
      await response.arrayBuffer();
      return { status: response.status, body: new Uint8Array(0) };
    },
  };
}

let hub: PtyOutputHub | null = null;

function outputHub(streamOpen: PtyIpc["streamOpen"]): PtyOutputHub {
  hub ??= new PtyOutputHub(tauriTransport(streamOpen));
  return hub;
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    hub?.dispose();
    hub = null;
  });
}

export function ptyTransportDiagnostics() {
  return {
    hub: hub?.diagnostics() ?? null,
    presentation: ptyPresentationDiagnostics(),
    receivers: [...receivers].map(([id, receiver]) => ({
      id,
      ...receiver.diagnostics(),
    })),
  };
}

export type PtyHandlers = {
  native?: (
    id: number,
    fail: (error: unknown) => void,
  ) => PtyNativeOutput & { refresh(): void; dispose(): void };
  onData: (bytes: Uint8Array) => void | Promise<void>;
  onExit?: (code: number) => void;
  onOutputStatus?: (status: PtyOutputStatus) => void;
};

/** What native answers `OSC 4/10/11/12` and `CSI ? 996 n` queries from. */
export type PtyColors = Pick<
  TerminalGpuTheme,
  "foreground" | "background" | "cursor" | "palette"
>;

export type PtySession = {
  id: number;
  write: (data: string | Uint8Array) => Promise<void>;
  resize: (cols: number, rows: number) => Promise<void>;
  setColors: (colors: PtyColors) => Promise<void>;
  /** Local release: detaches this view only. Never stops the shell. */
  detach: () => Promise<void>;
  /** Explicit owner action only; never called by teardown paths. */
  stop?: () => Promise<void>;
  requestNativeRefresh?: () => void;
};

type PtyPane = number | { leafId: number; tabId: number };

type PtyOpenArgs = {
  cols: number;
  rows: number;
  cwd: string | null;
  workspace: WorkspaceEnv;
  blocks: boolean;
  shell: string | null;
  paneId: PtyPane | null;
  presentation:
    | PtyPresentationClass
    | { class: PtyPresentationClass; nativeVt: true }
    | null;
  colors: PtyColors | null;
};

type PtyIpc = {
  open(args: PtyOpenArgs): Promise<number>;
  streamOpen(): Promise<string>;
  resize(id: number, cols: number, rows: number): Promise<unknown>;
  setColors(id: number, colors: PtyColors): Promise<unknown>;
};

const legacyIpc: PtyIpc = {
  open: (args) => invoke("pty_open", args),
  streamOpen: () => invoke("pty_stream_open"),
  resize: (id, cols, rows) => invoke("pty_resize", { id, cols, rows }),
  setColors: (id, colors) => invoke("pty_set_colors", { id, colors }),
};

type PtyBridgeServices = {
  ipc?: PtyIpc;
  /** Injected lifecycle facade (I's `ptyLifecycle` seam). Absent: legacy open. */
  lifecycle?: PtyLifecycleSeam;
  /** Current workspace projection; required before any lifecycle open/attach. */
  getProjection?: () => WorkspaceProjection | null | undefined;
  getWorkspace(pane?: PtyPane): WorkspaceEnv;
  ensureAgentActivity(): Promise<void>;
  clearAgentActivity(id: number): void;
  showOutputPaused(
    status: "stalled" | "failed",
    retry: () => void,
    dismissPrevious: (() => void) | undefined,
  ): () => void;
};

export function createPtyBridge(deps: PtyBridgeServices) {
  const ipc = deps.ipc ?? legacyIpc;
  const lifecycle = deps.lifecycle;
  // One in-flight open per new pane (document + pane), shared across views.
  const pendingOpens = new Map<string, Promise<Attachment>>();
  const openViewOnce = (key: string, open: () => Promise<Attachment>) => {
    const existing = pendingOpens.get(key);
    if (existing) return existing;
    const flight = open();
    pendingOpens.set(key, flight);
    const clear = () => {
      if (pendingOpens.get(key) === flight) pendingOpens.delete(key);
    };
    void flight.then(clear, clear);
    return flight;
  };
  return async function openPty(
    cols: number,
    rows: number,
    handlers: PtyHandlers,
    cwd?: string,
    blocks?: boolean,
    shell?: string,
    paneId?: PtyPane,
    colors?: PtyColors,
  ): Promise<PtySession> {
    const stream = outputHub(ipc.streamOpen);
    const leafId = typeof paneId === "number" ? paneId : paneId?.leafId;
    let id: number | null = null;
    let released = false;
    let nativeOutput:
      | ReturnType<NonNullable<PtyHandlers["native"]>>
      | undefined;
    let dismissNotice: (() => void) | undefined;
    let progress: ((processedBytes: number) => void) | null = null;
    const receiver = new PtyOutputReceiver(
      handlers.onData,
      (processedBytes) => progress?.(processedBytes),
      (status) => {
        handlers.onOutputStatus?.(status);
        if (status === "running") {
          dismissNotice?.();
          dismissNotice = undefined;
        } else if (status === "stalled" || status === "failed") {
          dismissNotice = deps.showOutputPaused(
            status,
            () => stream.retry(),
            dismissNotice,
          );
        }
      },
    );
    const releaseHandlers = () => {
      if (released) return;
      released = true;
      receiver.dispose();
      if (id !== null) {
        forgetGrid(id);
        nativeOutput?.dispose();
        stream.unregister(id);
        receivers.delete(id);
        deps.clearAgentActivity(id);
        if (leafId !== undefined) unbindLeafPty(leafId, id);
      }
      dismissNotice?.();
    };

    const presentation =
      leafId === undefined ? undefined : leafPresentationClass(leafId);
    const tabId = typeof paneId === "number" ? undefined : paneId?.tabId;
    let attachment: Attachment | null = null;
    let openedAs = presentation;
    let detached = false;
    const detachOnce = async () => {
      if (detached || !attachment) return;
      detached = true;
      releaseHandlers();
      await lifecycle?.detach(attachment);
    };
    try {
      await deps.ensureAgentActivity();
      await stream.ensureStream();
    } catch (error) {
      releaseHandlers();
      throw error;
    }
    try {
      if (lifecycle) {
        // No speculative open before projection: resolve first, then branch.
        const projection = deps.getProjection?.();
        const pane =
          projection && !released
            ? resolvePane(projection, tabId, leafId)
            : null;
        if (!pane) {
          releaseHandlers();
          throw new DisconnectedPaneError(
            "No workspace projection for this pane yet",
          );
        }
        if (pane.status === "disconnected" || !pane.target) {
          if (pane.status !== "new") {
            releaseHandlers();
            throw new DisconnectedPaneError();
          }
          const key = paneKeyOf(pane);
          if (projection == null) throw new DisconnectedPaneError();
          const shared = pendingOpens.has(key);
          const opened = await openViewOnce(key, () =>
            lifecycle.openView({
              base: projection.stamp,
              pane: pane.pane,
              cols,
              rows,
              cwd: cwd ?? null,
              workspace: deps.getWorkspace(paneId),
              blocks: blocks ?? null,
              shell: shell ?? null,
              presentation: handlers.native
                ? { class: presentation ?? "focused", nativeVt: true }
                : (presentation ?? null),
              colors: colors ?? null,
            }),
          );
          // Waiters on a shared open attach for their own view.
          attachment =
            shared && !released
              ? await lifecycle.attach(opened.target)
              : opened;
        } else {
          openedAs = undefined;
          attachment = await lifecycle.attach(pane.target);
        }
        id = attachment.target.ptyId;
      } else {
        id = await ipc.open({
          cols,
          rows,
          cwd: cwd ?? null,
          workspace: deps.getWorkspace(paneId),
          blocks: blocks ?? false,
          shell: shell ?? null,
          paneId: paneId ?? null,
          presentation: handlers.native
            ? { class: presentation ?? "focused", nativeVt: true }
            : (presentation ?? null),
          colors: colors ?? null,
        });
      }
    } catch (error) {
      releaseHandlers();
      if (handlers.native) {
        const nativeError =
          NativeTerminalInitializationError.fromPtyOpen(error);
        if (nativeError) throw nativeError;
      }
      throw error;
    }
    const sessionId = id;
    if (released) {
      deps.clearAgentActivity(sessionId);
      // Late completion after local release: detach this view once. A stale
      // completion only ever carries its own attachment, so it cannot detach
      // a newer mount's view.
      if (attachment && lifecycle && !detached) {
        detached = true;
        void lifecycle.detach(attachment).catch(() => {});
      }
    } else {
      // An existing PTY may have started in a browser without desktop colors.
      if (attachment && openedAs === undefined && handlers.native && colors) {
        void ipc.setColors(sessionId, colors).catch(() => {});
      }
      receivers.set(sessionId, receiver);
      nativeOutput = handlers.native?.(sessionId, (error) =>
        receiver.fail(error),
      );
      // Native holds this terminal's output until it is registered here, so no
      // frame can precede this call.
      progress = stream.register(
        sessionId,
        receiver,
        (code) => {
          try {
            handlers.onExit?.(code);
          } finally {
            releaseHandlers();
          }
        },
        nativeOutput,
      ).progress;
      if (leafId !== undefined && presentation !== undefined)
        bindLeafPty(leafId, sessionId, openedAs);
    }
    receiver.start();

    let closed = false;
    const headers = { "x-pty-id": String(sessionId) };

    return {
      id: sessionId,
      ...(nativeOutput && {
        requestNativeRefresh: nativeOutput.refresh,
      }),
      // Raw bytes + id header: no JSON round-trip on the per-keystroke path.
      write: (data) =>
        desktopInput(sessionId, (takeover) => invoke(
          "pty_write",
          typeof data === "string" ? textEncoder.encode(data) : data,
          { headers: takeover ? { ...headers, "x-tyller-take": takeover } : headers },
        )),
      resize: async (c, r) => {
        await desktopFit(sessionId, () => ipc.resize(sessionId, c, r));
      },
      setColors: async (next) => {
        if (!closed) await ipc.setColors(sessionId, next);
      },
      detach: async () => {
        if (closed) return;
        closed = true;
        if (attachment && lifecycle) {
          await detachOnce();
        } else {
          // Legacy fallback (no lifecycle seam wired yet): local release only.
          // Never issue a destructive close here; integrator I wires detach.
          releaseHandlers();
        }
      },
      ...(attachment && lifecycle?.stop
        ? {
            stop: async () => {
              if (closed) return;
              closed = true;
              releaseHandlers();
              await lifecycle.stop?.(attachment!);
            },
          }
        : {}),
    };
  };
}
