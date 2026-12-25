import { describe, expect, it } from "vitest";
import { focusedFolder } from "../lib/explorerFolder";

const dirs = new Set(["/home/ada/code", "/home/ada/code/app"]);
const isDir = (path: string) => dirs.has(path);

describe("focusedFolder", () => {
  it("is the one selected folder", () => {
    expect(focusedFolder("/home/ada/code", new Set(["/home/ada/code/app"]), isDir)).toBe(
      "/home/ada/code/app",
    );
  });

  it("is the open folder when a file, several entries or nothing is selected", () => {
    const root = "/home/ada/code";
    expect(focusedFolder(root, new Set(["/home/ada/code/a.txt"]), isDir)).toBe(root);
    expect(focusedFolder(root, new Set(["/home/ada/code/app", "/home/ada/code/b"]), isDir)).toBe(root);
    expect(focusedFolder(root, new Set(), isDir)).toBe(root);
  });

  it("is nothing without an open folder", () => {
    expect(focusedFolder(null, new Set(["/x"]), () => true)).toBeNull();
  });
});
