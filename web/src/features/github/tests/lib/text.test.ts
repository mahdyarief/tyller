import { expect, it } from "vitest";
import { readable } from "../../lib/body";
import { ago, checksText, mergeText } from "../../lib/words";
import { check, pull } from "../data";

it("takes the HTML out of a description and leaves code alone", () => {
  expect(
    readable(
      '<!-- say why -->\r\nOne<br>two\n\n\n\n<details><summary>More</summary>\n<b>bold</b></details>\n<img alt="A [cat]" src="https://x.dev/c.png">',
    ),
  ).toBe("One\ntwo\n\nMore\n\nbold\n\n[A cat](https://x.dev/c.png)");
  const code = "Use `<b>` here\n```html\n<!-- kept -->\n<p>\n```";
  expect(readable(code)).toBe(code);
  expect(readable('<img src="javascript:alert(1)">')).toBe("");
  expect(readable("a < b and c > d")).toBe("a < b and c > d");
});

it("sums the checks up in a few words", () => {
  const list = [
    check("a", "failed"),
    check("b", "running"),
    check("c", "passed"),
    check("d", "skipped"),
  ];
  const text = (from: number, state: "failed" | "running" | "passed") =>
    checksText({ state, list: list.slice(from), cut: false });
  expect(text(0, "failed")).toBe("1 of 3 checks failed");
  expect(text(1, "running")).toBe("1 of 2 checks running");
  expect(text(2, "passed")).toBe("1 check passed");
  expect(text(3, "passed")).toBe("Checks skipped");
  expect(checksText({ state: "failed", list, cut: true })).toContain("3+");
  expect(checksText({ state: "running", list: [], cut: false })).toBe(
    "Waiting for checks",
  );
});

it("says it is ready only when it can be merged and checks are green", () => {
  expect(mergeText(pull())?.text).toBe("Ready to merge");
  expect(mergeText(pull({ allowed: false }))?.text).toBe("No conflicts");
  const checks = {
    state: "failed" as const,
    list: [check("a", "failed")],
    cut: false,
  };
  expect(mergeText(pull({ checks }))?.text).toBe("No conflicts");
  expect(mergeText(pull({ mergeable: "conflicts" }))).toEqual({
    text: "Conflicts with main",
    tone: "bad",
  });
  expect(mergeText(pull({ mergeable: "no" }))).toBeUndefined();
});

it("tells how long ago something was", () => {
  const now = Date.parse("2026-03-10T12:00:00Z");
  expect(ago("2026-03-10T11:59:40Z", now)).toBe("just now");
  expect(ago("2026-03-10T09:00:00Z", now)).toBe("3 hours ago");
  expect(ago("2026-03-09T09:00:00Z", now)).toBe("yesterday");
  expect(ago("nonsense", now)).toBe("");
});
