// One lazy chunk for the native Git views. They share SCM chrome and load
// together when the sidebar Git view or a diff opens.
export { SourceControlPanel } from "@/features/source-control";
export { GitHistoryPane } from "@/features/git-history";
export { GitDiffPane } from "@/features/git-diff";
export { ReviewPane } from "@/features/review";
