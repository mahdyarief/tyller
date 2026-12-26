import type { WorktreeCard_Serialize as Card } from "@/core/commands";
import { lossOf } from "../source-control/RemoveWorktree";

export function treeState(row: Card) {
  const held = (state: string, why: string) => ({ state, why, remove: false });
  if (!row.checkout && !row.id && row.reason === "unclaimed")
    return held(
      "Orphan folder",
      "No assignment or Git registration. Inspect this folder manually.",
    );
  if (row.pinned) return held("Pinned", "Unpin before removal.");
  if (row.inUse)
    return held("In use", "Close the terminal, process or Space first.");
  switch (row.reason) {
    case "exactMatch":
      return held("In use", "Worker terminal open.");
    case "missingFolder":
      return held("Orphaned", "Folder missing. Check the drive or location.");
    case "interruptedCreation":
      return held("Orphaned", "Setup interrupted.");
    case "mismatchedBranch":
      return held("Blocked", "Branch differs from the record.");
    case "unverifiedCheckout":
      return held("Blocked", "Unverified checkout.");
  }
  const report = row.review;
  if (row.checkout?.locked)
    return held(
      "Blocked",
      row.checkout.lockReason || "Git locked this checkout.",
    );
  if (!row.checkout?.branch || !row.checkout.head)
    return held("Blocked", "No local branch.");
  if (!report || !row.canOpen) return held("Blocked", "Check failed. Reload.");
  const manual = row.taskId == null;
  const needsBranch =
    manual &&
    report.inconclusive.length === 1 &&
    report.inconclusive[0] === "integration-ref" &&
    report.blockers.every((b) => b === "inconclusive");
  if (report.blockers.includes("unmerged"))
    return held(
      "Blocked",
      `${report.unmergedCommits} ${report.unmergedCommits === 1 ? "commit" : "commits"} not merged into ${row.destination ?? "the integration branch"}.`,
    );
  if (report.blockers.includes("unpublished"))
    return held("Blocked", "The remote branch does not contain these commits.");
  if (!needsBranch && (report.blockers.length || report.inconclusive.length))
    return held("Blocked", lossOf(report));
  if (!manual && (!row.revision || !row.destination))
    return held("Blocked", "Unverified closure or worker exit.");
  return {
    state: manual ? "Idle" : "Settled",
    why: manual ? "Choose a branch to check integration." : "",
    remove: true,
  };
}
