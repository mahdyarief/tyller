import { describe, expect, it } from "vitest";
import { gitBranchTitle, gitBranchView, newBranchName, switchableBranches } from "../../lib/gitBranch";

const base = {
  repoId: "r1", repoRoot: "/repo", branch: "main", upstream: "origin/main",
  ahead: 0, behind: 0, isDetached: false, isLoading: false, changedCount: 0,
} as any;

describe("gitBranchView (row 149)", () => {
  it("loading zeros are unknown, not zero", () => {
    const v = gitBranchView({ ...base, isLoading: true })!;
    expect(v.ahead).toBeNull();
    expect(v.behind).toBeNull();
    expect(v.changed).toBeNull();
    expect(gitBranchTitle(v)).toContain("sync unknown");
  });
  it("zero ahead/behind after load is up to date", () => {
    const v = gitBranchView(base)!;
    expect(v.ahead).toBe(0);
    expect(gitBranchTitle(v)).toContain("up to date with origin/main");
  });
  it("detached + dirty + sync counts", () => {
    const v = gitBranchView({ ...base, branch: "abc1234def", isDetached: true, ahead: 2, behind: 1, changedCount: 3 })!;
    expect(v.label).toBe("abc1234");
    expect(v.detached).toBe(true);
    expect(gitBranchTitle(v)).toContain("2 to push");
    expect(gitBranchTitle(v)).toContain("3 changed files");
  });
  it("not published when no upstream", () => {
    expect(gitBranchTitle(gitBranchView({ ...base, upstream: null })!)).toContain("not published");
  });
});

describe("switchableBranches / newBranchName", () => {
  it("only local, head first", () => {
    const list = switchableBranches([
      { name: "dev", kind: "local", isHead: false },
      { name: "main", kind: "local", isHead: true },
      { name: "origin/dev", kind: "remote", isHead: false },
    ] as any);
    expect(list.map((b) => b.name)).toEqual(["main", "dev"]);
  });
  it("rejects empty/duplicate new names", () => {
    expect(newBranchName("  ", [])).toBeNull();
    expect(newBranchName("dev", [{ name: "dev" } as any])).toBeNull();
    expect(newBranchName("my branch", [])).toBe("my-branch");
  });
});
