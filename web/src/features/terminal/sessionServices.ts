import {
  commands,
  type TerminalColors,
  type WorkspaceEnv,
  type WorkspaceView_Serialize,
} from "@/core/commands";
import { imageFrame } from "@/core/imageFrame";
import { ptyLifecycle, type WorkspaceProjection } from "@/core/ptyLifecycle";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { shellDialect } from "@/core/shellQuote";
import { useTopic } from "@/core/state";
import type { BeginEditorNavigation } from "@/features/panes";
import {
  createPtyBridge,
  type PtyColors,
} from "@/features/terminal/lib/ptyBridge";
import { toast } from "@/ui/toast";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { untrack } from "solid-js";
import { devicePng } from "./lib/deviceImage";
import { pasteClipboardImage } from "./lib/pasteImage";
import { useTerminalAgents } from "./terminalAgents";
import {
  createTerminalSettings,
  createTerminalVisualSettings,
} from "./terminalSettings";

const LOCAL: WorkspaceEnv = { kind: "local" };

function wireColors(colors: PtyColors): TerminalColors {
  if (colors.palette.length !== 16)
    throw new RangeError("Expected the 16 ANSI terminal colors.");
  return {
    foreground: [...colors.foreground],
    background: [...colors.background],
    cursor: [...colors.cursor],
    palette: colors.palette.map((rgb) => [...rgb]) as TerminalColors["palette"],
  };
}

function showOutputPaused(
  status: "stalled" | "failed",
  retry: () => void,
  dismissPrevious: (() => void) | undefined,
) {
  dismissPrevious?.();
  const id = toast.error("Terminal output paused", {
    duration: Number.POSITIVE_INFINITY,
    description:
      status === "failed"
        ? "The terminal could not process output. Reopen this terminal to recover."
        : "Waiting for the terminal connection. Delivery will resume automatically.",
    action:
      status === "stalled" ? { label: "Retry", onClick: retry } : undefined,
  });
  return () => toast.dismiss(id);
}

export function useTerminalSessionServices(
  beginEditorNavigation?: BeginEditorNavigation,
) {
  const settings = createTerminalSettings();
  const { font, themeRevision } = createTerminalVisualSettings();
  const agents = useTerminalAgents();
  const workspace = isTauri()
    ? (useTopic("workspace") as { value?: WorkspaceView_Serialize })
    : undefined;
  const label = "__TAURI_INTERNALS__" in window ? getCurrentWindow().label : "";
  const own = label.startsWith("space-") ? label.slice(6) : null;
  const space = () => {
    const view = workspace?.value;
    return view?.spaces.find(({ id }) => id === (own ?? view.activeId));
  };
  const owner = untrack(space);
  const ownerId = owner?.id;
  const env = owner ? { ...owner.env } : LOCAL;
  const getProjection = (): WorkspaceProjection | null => {
    const view = workspace?.value as
      | {
          stamp?: WorkspaceProjection["stamp"];
          panes?: WorkspaceProjection["panes"];
        }
      | undefined;
    return view?.stamp ? { stamp: view.stamp, panes: view.panes ?? [] } : null;
  };
  const openPty = createPtyBridge({
    lifecycle: ptyLifecycle,
    getProjection,
    ipc: {
      open: ({
        cols,
        rows,
        cwd,
        workspace,
        blocks,
        shell,
        paneId,
        presentation,
        colors,
      }) =>
        commands.ptyOpen(
          cols,
          rows,
          cwd,
          workspace,
          blocks,
          shell,
          paneId,
          presentation,
          colors ? wireColors(colors) : null,
        ),
      streamOpen: commands.ptyStreamOpen,
      resize: (id, cols, rows) =>
        commands.ptyResize(id, cols, rows, null, null),
      setColors: (id, colors) => commands.ptySetColors(id, wireColors(colors)),
    },
    getWorkspace: () => env,
    // PTY lifecycle and agent detection publish directly to the Rust topic.
    ensureAgentActivity: async () => {},
    clearAgentActivity: () => {},
    showOutputPaused,
  });

  return {
    font,
    settings,
    themeRevision,
    services: {
      getPreferences: () => env.kind === "ssh" ? {...untrack(settings),terminalShell:""} : untrack(settings),
      showCopyFailure: () =>
        toast.error("Could not copy terminal selection", {
          id: "terminal-copy",
        }),
      openPty,
      isAgentActive: (ptyId: number) =>
        untrack(() => agents()?.[ptyId]?.activity != null),
      localClipboard: isTauri() && !isRemoteWorkspace() && env.kind === "local",
      pasteImage: async (id: number, file?: Blob) => {
        if (!isTauri() || isRemoteWorkspace()) return null;
        try {
          const frame = file && await imageFrame(env, await devicePng(file));
          const value = await pasteClipboardImage(
            () => frame ? invoke<string>("pty_save_image", frame) : commands.ptyPasteImage({ ...env }),
            async () => shellDialect(await commands.ptySessionShell(id)) ??
              (env.kind !== "local" ? "posix" : null),
            (error) => { throw error; },
          );
          if (file && !value) throw Error("Could not read the clipboard image.");
          return value ?? "";
        } catch (error) {
          toast.error("Could not paste image", { description: String(error) });
          return null;
        }
      },
      activateLink: (
        hit: import("@/features/terminal/ghostty/core/terminalLinks").TerminalLinkHit,
        context: {
          cwd: string | null;
          isCurrent: () => boolean;
          focus: () => void;
        },
      ) => {
        if (ownerId === undefined || !context.isCurrent()) return;
        const navigation =
          hit.kind === "path" || /^file:/i.test(hit.uri)
            ? beginEditorNavigation?.(ownerId)
            : undefined;
        const isCurrent = () =>
          context.isCurrent() &&
          (navigation?.isCurrent() ?? true) &&
          untrack(() => {
            const active = space();
            return active?.id === ownerId && sameEnvironment(active.env, env);
          });
        const focus = () => {
          if (isCurrent()) context.focus();
        };
        void import("./openTerminalLink")
          .then(({ openTerminalLink }) =>
            openTerminalLink(
              hit,
              { ...context, isCurrent, focus },
              ownerId,
              env,
              navigation?.open,
            ),
          )
          .catch(focus);
      },
    },
  };
}

function sameEnvironment(first: WorkspaceEnv, second: WorkspaceEnv) {
  if (first.kind !== second.kind) return false;
  if (first.kind === "local") return true;
  if (first.kind === "wsl" && second.kind === "wsl") {
    return first.distro === second.distro;
  }
  if (first.kind === "ssh" && second.kind === "ssh") {
    return first.host === second.host;
  }
  return false;
}
