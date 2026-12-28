// Row 149: unknown (loading) distinct from zero; branch list/checkout calls.
import { render } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  gitListBranches: vi.fn(async () => ({ branches: [{ name: "main", kind: "local", isHead: true }] })),
  gitCheckoutBranch: vi.fn(async () => ({ ok: true })),
}));
vi.mock("@/core/gitChanges", () => ({ notifyRepositoryChanged: vi.fn() }));
vi.mock("@/core/commands", () => ({ commands: native }));

import { GitBranchPill } from "../GitBranchPill";

const summary: any = {
  repoId: "r1", repoRoot: "/repo", branch: "main", upstream: "origin/main",
  ahead: 0, behind: 0, isDetached: false, isLoading: true, changedCount: 0,
};

describe("GitBranchPill", () => {
  it("loading shows sync unknown, not up-to-date", async () => {
    const { findByRole } = render(() => <GitBranchPill summary={summary} workspace={null} />);
    // The loading fallback has the same label while BranchPicker imports.
    const btn = await findByRole("button", { name: "Git branch" });
    expect(btn.getAttribute("title")).toContain("sync unknown");
    expect(btn.textContent).toContain("sync ?");
  });
  it("loaded zero shows no sync-unknown marker", async () => {
    const { findByRole } = render(() => <GitBranchPill summary={{ ...summary, isLoading: false }} workspace={null} />);
    expect((await findByRole("button", { name: "Git branch" })).getAttribute("title")).toContain("up to date with origin/main");
  });
  it("readOnly renders a label with no popover and never lists branches", () => {
    const { getByLabelText, queryByRole } = render(() => (
      <GitBranchPill summary={{ ...summary, isLoading: false }} workspace={null} readOnly />
    ));
    const label = getByLabelText("Git branch");
    expect(label.tagName).toBe("SPAN");
    expect(label.getAttribute("aria-haspopup")).toBeNull();
    expect(label.textContent).toContain("main");
    expect(queryByRole("button", { name: "Git branch" })).toBeNull();
    expect(native.gitListBranches).not.toHaveBeenCalled();
  });
});
