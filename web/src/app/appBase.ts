import { type AppLater, type AppRefs, createAppRefs } from "@/app/appParts";
import { reportError } from "@/app/close";
import { installThemeEditing } from "@/app/theme-editing/themeEditBridge";
import type {
  AgentEntity_Serialize,
  AgentsSummary_Serialize,
  Settings_Serialize,
} from "@/core/commands";
import { getRemoteContext, isRemoteWorkspace } from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { workspaceTopics } from "@/core/workspace";
import { useNarrowViewport } from "@/core/useNarrowViewport";
import type {
  RemoteAccessBridge,
  RemoteAccessInfo,
} from "@/features/web-remote/RemoteAccessPill";
import {
  type createTerminalFeature,
  loadTerminalDiagnostics,
  terminalDiagnosticsEnabled,
} from "@/features/terminal";
import { isTauri, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { PaneContentRegistry } from "@/features/panes";

export type AppProps = {
  registry?: PaneContentRegistry;
  terminals?: typeof createTerminalFeature;
  tabs?: typeof import("@/web/tabs");
  spaceWindowId?: string | null;
};

/** What the page is, and what every part of it reads: grants, topics, transfers. */
export function createAppBase(props: AppProps) {
  const refs: AppRefs = createAppRefs();
  // Filled further down, by the part that makes each one.
  const later = {} as AppLater;
  const remote = isRemoteWorkspace();
  const remoteContext = remote ? getRemoteContext() : null;
  const native = isTauri() && !remote;
  const windowLabel = props.spaceWindowId
    ? `space-${props.spaceWindowId}`
    : remote
      ? (getRemoteContext()?.session.label ?? "remote-0")
      : "main";
  const narrow = useNarrowViewport();
  // /app/ on a phone swaps the resizable sidebar for a drawer (§8.2).
  const drawerMode = () => remote && narrow();
  const [drawer, setDrawer] = createSignal(false);
  const remoteAccessBridge: RemoteAccessBridge = {
    invoke: (cmd, args) => invoke(cmd, args),
    listen: async (onInfo) =>
      listen<RemoteAccessInfo>("tyller:remote-access", (event) =>
        onInfo(event.payload),
      ),
    openSettings: () => later.settings("remote"),
  };
  const workspaceAvailable = native || remote;
  // Set further down, where the page knows its Spaces and what it shows.
  const [heldSpaces, setHeldSpaces] = createSignal<readonly string[]>([]);
  const { workspace, space, heldSpace } = workspaceTopics(
    workspaceAvailable,
    props.spaceWindowId,
    heldSpaces,
  );
  installThemeEditing({ native, workspace, space, reportError });
  const scopedTabs =
    remote && remoteContext && props.tabs
      ? props.tabs.createTabsSnapshot({
          session: remoteContext.session.id,
          documentNonce: remoteContext.documentNonce,
        })
      : undefined;
  const remoteGrant = remoteContext?.grant ?? {
    input: false,
    tabs: false,
    app: false,
  };
  const [transferState, setTransferState] = createSignal<{
    name: string;
    done: number;
    total: number;
    startedAt: number;
    status: "uploading" | "copying" | "done" | "error" | "cancelled";
    message?: string;
  } | null>(null);
  const [transferNow, setTransferNow] = createSignal(Date.now());
  createEffect(
    () => transferState(),
    (t) => {
      if (!t || (t.status !== "uploading" && t.status !== "copying")) return;
      const id = setInterval(() => setTransferNow(Date.now()), 500);
      onCleanup(() => clearInterval(id));
    },
  );
  const transferBridge = remote
    ? {
        async upload(files: File[], destDir: string) {
          if (refs.transferAbort) throw new Error("A transfer is already running");
          const controller = new AbortController();
          refs.transferAbort = controller;
          const { planFromFiles } = await import(
            "@/features/web-remote/transfers/uploadPlan"
          );
          const plan = planFromFiles(files);
          const firstName = plan.files[0]?.path.split("/").pop();
          const name =
            plan.files.length === 1
              ? firstName || plan.files[0].path
              : plan.files.length > 1
                ? `${plan.files.length} files`
                : plan.dirs[0]?.split("/").pop() || "folder";
          const total = plan.files.reduce((sum, file) => sum + file.size, 0);
          const startedAt = Date.now();
          setTransferNow(startedAt);
          setTransferState({ name, done: 0, total, startedAt, status: "uploading" });
          try {
            const { runUpload } = await import(
              "@/features/web-remote/transfers/upload"
            );
            await runUpload(plan, destDir, {
              workspace: later.environment(),
              signal: controller.signal,
              onProgress: ({ done, total: t }) =>
                setTransferState((current) =>
                  current ? { ...current, done, total: t } : current,
                ),
            });
            setTransferState((current) =>
              current
                ? { ...current, done: total, status: "done", message: `In ${destDir}` }
                : current,
            );
            return { failed: [] as string[] };
          } catch (error) {
            const aborted =
              (error as { name?: string })?.name === "AbortError" ||
              controller.signal.aborted;
            setTransferState((current) =>
              current
                ? {
                    ...current,
                    status: aborted ? "cancelled" : "error",
                    message: aborted
                      ? "Nothing was written to the folder."
                      : String((error as Error)?.message ?? error),
                  }
                : current,
            );
            throw error;
          } finally {
            if (refs.transferAbort === controller) refs.transferAbort = null;
          }
        },
        async downloadFile(path: string) {
          const { downloadPaths } = await import(
            "@/features/web-remote/transfers/download"
          );
          await downloadPaths([path], later.environment());
        },
        async downloadZip(paths: string[]) {
          const { downloadPaths } = await import(
            "@/features/web-remote/transfers/download"
          );
          await downloadPaths(paths, later.environment());
        },
        cancel() {
          refs.transferAbort?.abort();
          refs.transferAbort = null;
        },
      }
    : null;
  function serveWithLiveServer(path: string) {
    void (async () => {
      const { liveServerUrl, useLiveServerStore } = await import(
        "@/features/live-server/liveServer"
      );
      try {
        const server = await useLiveServerStore
          .getState()
          .start(path, { workspace: later.environment() });
        later.open({ kind: "preview", url: liveServerUrl(server, path) });
      } catch (e) {
        reportError(e);
      }
    })();
  }
  const prefs = native
    ? (useTopic("settings") as { value?: Settings_Serialize })
    : undefined;
  // /app/ reads the agent start commands for its launcher and a few terminal
  // and explorer choices; no other desktop setting applies to the page.
  const remotePrefs = remote
    ? (useTopic("settings") as { value?: Settings_Serialize })
    : undefined;
  if (native && terminalDiagnosticsEnabled()) {
    void loadTerminalDiagnostics()
      .then(({ installTerminalDiagnostics }) =>
        installTerminalDiagnostics(
          () => prefs?.value?.terminalRenderer ?? "auto",
        ),
      )
      .catch(reportError);
  }
  const decisions = remote
    ? (useTopic("cli-decisions") as { value?: import("@/features/header/Header").WebDecision[] })
    : undefined;
  const entities = native
    ? (useTopic("agents") as { value?: Record<string, AgentEntity_Serialize> })
    : undefined;
  const summary = native || remote
    ? (useTopic("agents:summary") as { value?: AgentsSummary_Serialize })
    : undefined;
  const meta = createMemo(() =>
    workspace()?.spaces.find((s) => s.id === workspace()?.activeId),
  );
  return {
    props,
    refs,
    later,
    remoteContext,
    meta,
    workspace,
    native,
    space,
    remote,
    drawerMode,
    workspaceAvailable,
    entities,
    summary,
    prefs,
    remotePrefs,
    decisions,
    scopedTabs,
    windowLabel,
    heldSpace,
    narrow,
    setHeldSpaces,
    heldSpaces,
    setDrawer,
    remoteGrant,
    serveWithLiveServer,
    transferBridge,
    drawer,
    remoteAccessBridge,
    transferState,
    transferNow,
    setTransferState,
  };
}

export type AppBase = ReturnType<typeof createAppBase>;
