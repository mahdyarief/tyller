// Row 149: branch pill view model. ahead/behind stay `number | null`:
// null = unknown (still loading / no upstream reply yet), distinct from 0.
import type {
  GitBranchEntry_Serialize,
  ScmSummary_Serialize,
  WorkspaceEnv,
} from "@/core/commands";

export type GitBranchView = {
  label: string;
  detached: boolean;
  ahead: number | null;
  behind: number | null;
  changed: number | null;
  upstream: string | null;
  repoRoot: string | null;
  loading: boolean;
  error: string | null;
};

export function gitBranchView(
  summary: ScmSummary_Serialize | undefined | null,
): GitBranchView | null {
  if (!summary) return null;
  const detached = !!summary.isDetached;
  return {
    label: detached ? summary.branch.slice(0, 7) : summary.branch,
    detached,
    // Loading with zeroed counts is unknown, not zero (backend zeroes on open).
    ahead: summary.isLoading ? null : Math.max(0, summary.ahead),
    behind: summary.isLoading ? null : Math.max(0, summary.behind),
    changed: summary.isLoading ? null : Math.max(0, summary.changedCount),
    upstream: summary.upstream ?? null,
    repoRoot: summary.repoRoot,
    loading: !!summary.isLoading,
    error: summary.localError ?? summary.lastRemoteError ?? null,
  };
}

export function gitBranchTitle(view: GitBranchView): string {
  const parts = [
    view.detached ? `Detached at ${view.label}` : `Branch ${view.label}`,
  ];
  if (view.error) parts.push(`error: ${view.error}`);
  if (view.upstream) {
    if (view.ahead === null || view.behind === null)
      parts.push(`sync unknown (${view.upstream})`);
    else if (view.ahead === 0 && view.behind === 0)
      parts.push(`up to date with ${view.upstream}`);
    else {
      const sync: string[] = [];
      if (view.ahead > 0) sync.push(`${view.ahead} to push`);
      if (view.behind > 0) sync.push(`${view.behind} to pull`);
      if (sync.length) parts.push(`${sync.join(", ")} (${view.upstream})`);
    }
  } else if (!view.detached) parts.push("not published");
  if (view.changed !== null && view.changed > 0)
    parts.push(`${view.changed} changed file${view.changed === 1 ? "" : "s"}`);
  return parts.join(" · ");
}

export function switchableBranches(
  branches: readonly GitBranchEntry_Serialize[],
): GitBranchEntry_Serialize[] {
  return branches
    .filter((b) => b.kind === "local")
    .slice()
    .sort((a, b) => Number(b.isHead) - Number(a.isHead));
}

export function newBranchName(
  query: string,
  branches: readonly GitBranchEntry_Serialize[],
): string | null {
  const name = query.trim().replace(/\s+/g, "-");
  if (!name || name.startsWith("-")) return null;
  if (branches.some((b) => b.name === name)) return null;
  return name;
}

export function gitWorkspaceKey(env: WorkspaceEnv | null | undefined) {
  if (env?.kind === "ssh") return `ssh:${env.host}`;
  if (env?.kind === "wsl") return `wsl:${env.distro}`;
  return "local";
}
