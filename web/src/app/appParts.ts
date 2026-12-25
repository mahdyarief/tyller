import { reportError } from "@/app/close";
import type {
  OpenTab_Deserialize,
  PaneAction_Deserialize,
  SpaceView_Serialize,
  Tab_Serialize,
  WorkspaceEnv,
} from "@/core/commands";
import type { FileExplorerHandle } from "@/features/explorer";
import type { DetectedAgent } from "@/features/orchestration/WorkerPanel";
import type { createCardLayout } from "@/features/panes";
import type { createTerminalFeature } from "@/features/terminal";
import type { Accessor } from "solid-js";

/** What several parts of the page write to; none of it is reactive. */
export interface AppRefs {
  transferAbort: AbortController | null;
  explorer: FileExplorerHandle | undefined;
  pendingSearch: boolean;
  explorerSearch: (() => void) | undefined;
  pendingFocus: boolean;
  surface: HTMLDivElement;
  focusSearch: (() => void) | undefined;
}

export function createAppRefs(): AppRefs {
  return {
    transferAbort: null,
    explorer: undefined,
    pendingSearch: false,
    explorerSearch: undefined,
    pendingFocus: false,
    // Set when the panes are drawn.
    surface: undefined as unknown as HTMLDivElement,
    focusSearch: undefined,
  };
}

/** Made by a later part of the page than the ones that call it. Read it only
 * from inside a callback: it is empty until that part has run. */
export interface AppLater {
  cards: ReturnType<typeof createCardLayout>;
  detectedAgents: Accessor<DetectedAgent[]>;
  environment: Accessor<WorkspaceEnv | undefined>;
  focusTab: (tabId: number) => void;
  insert: (
    tabId: number,
    text: string,
    pane?: number,
    may?: () => boolean,
  ) => Promise<boolean>;
  localSpace: () => boolean;
  open: (tab: OpenTab_Deserialize) => void;
  openFileToSide: (path: string, line?: number) => Promise<void>;
  pane: (action: PaneAction_Deserialize) => void;
  panels: Accessor<Tab_Serialize[]>;
  remoteTabs:
    | ReturnType<typeof import("@/web/tabs").createRemoteTabActions>
    | undefined;
  root: Accessor<string | null>;
  settings: (section?: string | null) => void;
  shownTabId: Accessor<number | undefined>;
  shownView: () => SpaceView_Serialize | null | undefined;
  terminalFeature: ReturnType<typeof createTerminalFeature> | undefined;
}

export async function runPaneAction(action: () => void | Promise<void>) {
  try {
    await action();
  } catch (error) {
    reportError(error);
  }
}
