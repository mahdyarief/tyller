import { expect, it } from "vitest";
import { folderSpaceName } from "../../lib/folderSpaceName";

const named = (...names: string[]) => names.map((name) => ({ name }));

it.each([
  ["the last part", "/home/me/project", [], "project"],
  ["a slash at the end", "/home/me/project/", [], "project"],
  ["the file system root", "/", [], "/"],
  ["a second Space", "/home/me/project", ["project"], "project 2"],
  ["a third Space", "/x/project", ["project", "project 2"], "project 3"],
  ["a free number between", "/x/project", ["project", "project 3"], "project 2"],
])("%s", (_name, path, taken, name) => {
  expect(folderSpaceName(path, named(...taken))).toBe(name);
});

it("stays within the 64 characters that the host takes from a browser", () => {
  const long = "é".repeat(100);
  const first = folderSpaceName(`/x/${long}`, []);
  expect([...first]).toHaveLength(64);
  const second = folderSpaceName(`/x/${long}`, named(first));
  expect([...second]).toHaveLength(64);
  expect(second.endsWith("é 2")).toBe(true);
});
