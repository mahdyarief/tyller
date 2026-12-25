import type { WorkspaceEnv } from "@/core/commands";
import type { PaneCapabilities, PaneContentData } from "@/features/panes";

export type PendingJump = { line: number; column?: number; focus: boolean };

export type TextPaneRuntime = {
  autoSaveDelay(): number | null;
  saved(): void;
  capabilities: PaneCapabilities["editor"];
};

export type FilePaneProps = PaneContentData<"editor"> & {
  registerCapabilities(capabilities: PaneCapabilities["editor"]): () => void;
  spaceId?: string;
  workspace?: WorkspaceEnv;
  workspaceRoot?: string | null;
  /** False beside the active tab: a pane shown there leaves the focus alone. */
  active?: boolean;
  onClose?(): void;
  onOpenFile?(
    path: string,
    line?: number,
    column?: number,
  ): void | Promise<void>;
};
