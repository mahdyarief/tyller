// One lazy chunk for the native Git views. They share SCM chrome and load
// together when the sidebar Git view or a diff opens.

export { GitDiffPane } from "@/features/git-diff";
export { GitHistoryPane } from "@/features/git-history";
export { ReviewPane } from "@/features/review";
export { SourceControlPanel } from "@/features/source-control";
