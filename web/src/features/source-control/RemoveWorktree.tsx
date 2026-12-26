import type {
  GitBranchEntry_Serialize,
  WorktreeEntry_Serialize,
  WorktreeRemoveReport_Serialize,
} from "@/core/commands";
import { Select } from "@/ui/select";
import { createSignal } from "solid-js";

const count = (n: number, one: string, many = `${one}s`) =>
  n ? `${n} ${n === 1 ? one : many}` : "";

export function lossOf(report: WorktreeRemoveReport_Serialize) {
  const { blockers, inconclusive } = report;
  if (blockers.includes("locked")) return "Locked";
  if (blockers.includes("liveProcess"))
    return "Kept: stop the process using this folder first";
  if (blockers.includes("openTab"))
    return "Kept: close the tab or Space using this folder first";
  if (blockers.includes("changedTip"))
    return "Kept: branch changed. Reopen the picker and review it";
  if (blockers.includes("submodule"))
    return "Kept: inspect submodules before removal";
  const losses = [
    count(report.dirtyTotal + report.untrackedCount, "changed file"),
    count(report.unmergedCommits, "commit", "commits"),
    count(
      report.ignoredTotal + report.ignoredIdentical + report.ignoredRegenerable,
      "ignored file",
    ),
  ].filter(Boolean);
  if (losses.length) return `Kept: ${losses.join(", ")}`;
  if (
    inconclusive.includes("integration-ref") ||
    inconclusive.includes("unmerged-commits")
  )
    return "Kept: refresh and choose a local integration branch";
  if (
    inconclusive.includes("publication") ||
    blockers.includes("staleTrackingRef")
  )
    return "Kept: publication could not be verified. Review the remote branch";
  if (inconclusive.includes("usage"))
    return "Kept: could not verify terminal exit. Close sessions and retry";
  if (inconclusive.includes("missing-worktree"))
    return "Kept: reconnect the folder and retry";
  return "Kept: could not check everything";
}

export function RemoveWorktree(props: {
  tree: WorktreeEntry_Serialize;
  branches: GitBranchEntry_Serialize[];
  cancel(): void;
  confirm(ref: string): void;
}) {
  const [destination, setDestination] = createSignal("");
  const options = () =>
    props.branches.filter(
      (b) =>
        (b.kind === "local" || b.kind === "worktree") &&
        !b.isDetached &&
        b.name !== props.tree.branch,
    );
  return (
    <div class="space-y-2 rounded-md bg-muted p-2 text-xs">
      <p class="break-all">
        Remove {props.tree.path} and keep branch {props.tree.branch}?
      </p>
      <p>Check integration into</p>
      <Select
        label="Integration branch"
        class="w-full min-w-0"
        value={destination()}
        onChange={(ref) => setDestination(ref)}
        options={[
          { value: "", label: "Choose a local branch", disabled: true },
          ...options().map((branch) => ({
            value: `refs/heads/${branch.name}`,
            label: branch.name,
          })),
        ]}
      />
      <div class="flex justify-end gap-2">
        <button type="button" onClick={props.cancel}>
          Cancel
        </button>
        <button
          type="button"
          class="text-destructive disabled:opacity-50"
          disabled={!destination()}
          onClick={() => props.confirm(destination())}
        >
          Confirm removal
        </button>
      </div>
    </div>
  );
}
