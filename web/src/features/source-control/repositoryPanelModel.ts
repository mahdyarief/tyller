import type { OpenTab_Deserialize, ScmTopics, WorkspaceEnv } from "@/core/commands";

export type Props = {
  visible?: boolean;
  topics: ScmTopics | null | undefined;
  workspace: WorkspaceEnv | null;
  openError?: string;
  fixed?: boolean;
  onRetry?(): void;
  onPinRepository?(repoRoot: string): void;
  onFollowRepositoryContext?(): void;
  onNavigateToPath?(path: string): void;
  onOpenFile?(path: string): void;
  onOpenDiff(
    tab: Extract<OpenTab_Deserialize, { kind: "gitDiff" | "gitCommitFile" }>,
  ): void | Promise<void>;
  onOpenHistory?(): void | Promise<void>;
  onOpenReview?(): void | Promise<void>;
};

export type Draft = {
  repoId: string;
  message: string;
  amend: boolean;
  selected?: string;
  edit: symbol;
};

export const emptyDraft = (repoId: string): Draft => ({
  repoId,
  message: "",
  amend: false,
  edit: Symbol(),
});

export type Feedback = { kind: "success" | "error"; text: string };

export type RepoAction = { busy?: string; feedback?: Feedback };
