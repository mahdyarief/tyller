import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { beforeEach, expect, test } from "vitest";

const boot = readFileSync(
  resolve(import.meta.dirname, "../../../../public/theme-boot.js"),
  "utf8",
);

beforeEach(() => localStorage.clear());

test("what was saved before the rename moves to the new key once", () => {
  localStorage.setItem("terax.sidebar.width", "310");
  localStorage.setItem("terax:settings-tab", "agents");
  localStorage.setItem("terax-ui-theme-shadow", "light");
  localStorage.setItem("terax.monitor.zoom", "old");
  localStorage.setItem("tyller.monitor.zoom", "newer");
  localStorage.setItem("other", "kept");

  new Function(boot)();
  new Function(boot)();

  expect(Object.fromEntries(Object.entries(localStorage))).toEqual({
    "tyller.sidebar.width": "310",
    "tyller:settings-tab": "agents",
    "tyller-ui-theme-shadow": "light",
    "tyller.monitor.zoom": "newer",
    other: "kept",
  });
  expect(document.documentElement.classList.contains("light")).toBe(true);
});
