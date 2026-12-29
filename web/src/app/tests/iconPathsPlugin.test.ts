// @vitest-environment node
import { expect, it } from "vitest";
import { iconPathsPlugin } from "../../../iconPathsPlugin.ts";

const icon = "/deps/@hugeicons/core-free-icons/dist/esm/TestIcon.js";

it("rounds absolute icon paths and drops the unused list keys", () => {
  const { transform } = iconPathsPlugin();
  const source = (path: string) =>
    `["path", { d: "${path}", strokeWidth: "1.5", key: "0" }]`;
  const output = (path: string) =>
    `["path", { d: "${path}", strokeWidth: "1.5" }]`;

  expect(transform(source("M8.84776 4.5L1.99999 0.00195Z"), icon)?.code).toBe(
    output("M8.85 4.5L2 0Z"),
  );
  const relative = "m8.84776 4.5a1 1 0 011.23456 2";
  expect(transform(source(relative), icon)?.code).toBe(output(relative));
  expect(transform(source("M8.84776 4"), "/src/other.js")).toBeUndefined();
});
