import { type Preferences, type WorkspaceEnv } from "@/core/commands";
import { type MenuAnchor } from "@/ui/menu-popup";
import { type ExplorerPathDropTarget } from "./drag";
import type { FileExplorerHandle } from "./FileExplorer";

export type Props = {
  rootPath: string | null;
  spaceId: string | null;
  workspace?: WorkspaceEnv | null;
  visible?: boolean;
  preferences: Preferences;
  activeFilePath?: string | null;
  onOpenFile(path: string, pin?: boolean): void;
  onOpenFileToSide?(path: string): void;
  onRevealInTerminal?(path: string): void;
  onOpenInSourceControl?(path: string): void;
  onOpenGitHistory?(path: string): void;
  onServeLive?(path: string): void;
  onPathRenamed?(
    from: string,
    to: string,
    workspace: WorkspaceEnv | null,
  ): void;
  onPathsDeleted?(paths: string[], workspace: WorkspaceEnv | null): void;
  canReplacePath?(
    path: string,
    workspace: WorkspaceEnv | null,
  ): boolean | Promise<boolean>;
  pathDropTarget?: ExplorerPathDropTarget;
  register?(handle: FileExplorerHandle | undefined): void;
  onError?(error: unknown): void;
  onPickFolder?(): void;
  /** The shown folder holds a `.git`: at the first look, or since `git init`. */
  onRepository?(): void;
  /** The Space's folder, shown when `rootPath` below it cannot be opened. */
  spaceRoot?: string | null;
  /** Row 112: I's scoped transfer bridge (browser/SSH). Unset = unavailable. */
  transfer?: {
    upload(files: File[], destDir: string): Promise<{ failed: string[] }>;
    downloadFile(path: string): Promise<void>;
    downloadZip(paths: string[]): Promise<void>;
    cancel(): void;
  } | null;
};

export type Target = { path: string; directory: boolean };

export type Context = {
  anchor: MenuAnchor;
  target: Target | null;
  paths: string[];
  search: boolean;
};

export type Scope = {
  rootPath: string;
  spaceId: string;
  workspace: WorkspaceEnv | null;
};

export const sameScope = (a: Scope, b: Scope) =>
  a.rootPath === b.rootPath && samePlace(a, b);

export const samePlace = (a: Scope, b: Scope) =>
  a.spaceId === b.spaceId && envKey(a.workspace) === envKey(b.workspace);

export const envKey = (env: WorkspaceEnv | null) =>
  env?.kind === "wsl"
    ? `wsl:${env.distro}`
    : env?.kind === "ssh"
      ? `ssh:${env.host}`
      : "local";

export const ROW_HEIGHT = 24;

// A shorter wait shows nothing: a text that only flashes looks like a fault.
export const SLOW_MS = 500;
