import { describe, expect, it } from "vitest";
import { explorerViewRoot, isWithinRoot } from "../../lib/cwdFollow";

// Ported from React useWorkspaceCwd.test.ts.
describe("a terminal folder inside the space's root", () => {
  it("is the root itself or any folder below it", () => {
    expect(isWithinRoot("/home/me/repo", "/home/me/repo")).toBe(true);
    expect(isWithinRoot("/home/me/repo/src/ui", "/home/me/repo")).toBe(true);
    expect(isWithinRoot("/home/me/repo/", "/home/me/repo")).toBe(true);
    expect(isWithinRoot("/srv/x", "/")).toBe(true);
  });

  it("is not a sibling that shares a prefix, nor a folder above", () => {
    expect(isWithinRoot("/home/me/repo-old", "/home/me/repo")).toBe(false);
    expect(isWithinRoot("/home/me", "/home/me/repo")).toBe(false);
    expect(isWithinRoot("/etc", "/home/me/repo")).toBe(false);
  });

  it("compares Windows paths without case or slash style", () => {
    expect(
      isWithinRoot(String.raw`c:\Users\Me\Repo\src`, "C:/Users/me/repo"),
    ).toBe(true);
    expect(isWithinRoot(String.raw`D:\Repo`, String.raw`C:\Repo`)).toBe(false);
  });
});

describe("the folder the explorer shows", () => {
  it.each([
    ["cd below the root", "/repo/src", "/repo", "/repo/src"],
    ["cd outside the root", "/etc", "/repo", "/repo"],
    ["a sibling with the same prefix", "/repo2", "/repo", "/repo"],
    ["above the root", "/", "/repo", "/repo"],
    ["back to the root", "/repo", "/repo", "/repo"],
    ["the root in another spelling", "/repo/", "/repo", "/repo"],
    ["no terminal yet", null, "/repo", "/repo"],
    ["a Space without a root", "/etc", null, "/etc"],
    ["nothing known", null, null, null],
    ["a WSL or SSH folder", "/home/me/p/a", "/home/me/p", "/home/me/p/a"],
  ])("%s", (_name, cwd, root, shown) => {
    expect(explorerViewRoot(cwd, root)).toBe(shown);
  });
});
