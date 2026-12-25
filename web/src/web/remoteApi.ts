import type { WorkspaceEnv } from "@/core/bindings";
import type { GitDiffContentResult } from "@/core/commands";
import { invoke } from "@tauri-apps/api/core";

/**
 * Scoped remote commands are plain string names on the POST /api/app/invoke
 * table (not Tauri commands), so they are invoked directly rather than through
 * the generated `commands` map.
 */

export type ScopedResourceSnapshot = {
  sampledAt: number;
  cpuPercent: number;
  cpuCount: number;
  memUsedBytes: number;
  memTotalBytes: number;
  disk: { usedBytes: number; totalBytes: number } | null;
  folderBytes: number | null;
  folderTruncated: boolean;
};

export const sysResourceSnapshot = (spaceId: string) =>
  invoke<ScopedResourceSnapshot>("sys_resource_snapshot", { spaceId });

export type ScopedFile =
  | {
      kind: "text";
      path: string;
      size: number;
      content: string;
      language: string | null;
    }
  | { kind: "binary"; path: string; size: number; mime: string }
  | { kind: "tooLarge"; path: string; size: number; limit: number };

export const fsReadFileScoped = (spaceId: string, path: string) =>
  invoke<ScopedFile>("fs_read_file_scoped", { spaceId, path });

export type ScmOpenScoped =
  | { repoId: string; summaryTopic: string; filesTopic: string }
  | { unavailable: string }
  | null;

export const scmOpenScoped = (token: string, spaceId: string) =>
  invoke<ScmOpenScoped>("scm_open_scoped", { token, spaceId });

export const gitDiffScoped = (input: {
  spaceId: string;
  repoId: string;
  path: string;
  staged: boolean;
}) =>
  invoke<GitDiffContentResult>("git_diff_scoped", {
    spaceId: input.spaceId,
    repoId: input.repoId,
    path: input.path,
    staged: input.staged,
  });

export type ScopedDirListing = {
  path: string;
  parent: string | null;
  dirs: readonly { name: string; path: string }[];
};

export const fsListDirsScoped = (spaceId: string, path?: string) =>
  invoke<ScopedDirListing>("fs_list_dirs_scoped", { spaceId, path });

/** Gives this page's spaces back to main; a count means that many tabs must stay. */
export const leavePage = () => invoke<number>("workspace_leave_page");

export type PathOpenAnswer = { open: boolean; anotherSpace: boolean };

/** Whether the host has an editor or markdown tab for `path` in `env`. Only
 *  booleans come back: no titles, paths or Space names. */
export const workspacePathOpen = (env: WorkspaceEnv | null, path: string) =>
  invoke<PathOpenAnswer>("workspace_path_open", {
    env: env ?? { kind: "local" },
    path,
  });
