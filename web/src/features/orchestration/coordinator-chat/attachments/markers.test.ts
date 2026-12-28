// @vitest-environment jsdom

import { flush } from "solid-js";
import { afterEach, expect, it } from "vitest";
import { composerDraft } from "../draft";
import { recalledDraft } from "../recall";
import { insert, parts, without } from "./markers";

afterEach(() => localStorage.clear());

it("only recognizes valid, one-based numbers in this row", () => {
  const text = "[Image #1] [Image #0] [Image #2] [Image #12]";
  expect(parts(text, 0).join("")).toBe(text);
  expect(parts(text, 1).filter((part) => typeof part === "number")).toEqual([
    1,
  ]);
  expect(without(text, 1, 1)).toBe("[Image #0] [Image #2] [Image #12]");
});

it("adds one space where needed and leaves the next edit at the caret", () => {
  const input = document.createElement("textarea");
  input.value = "AB";
  input.setSelectionRange(1, 1);
  insert(input, 1, 2);
  expect(input.value).toBe("A [Image #1] [Image #2] B");
  expect(input.selectionStart).toBe(input.value.indexOf("B"));
  expect(input.selectionEnd).toBe(input.selectionStart);
});

it("always leaves the caret after exactly one space", () => {
  const input = document.createElement("textarea");
  for (const [value, at, result] of [
    ["", 0, "[Image #1] "],
    ["see", 3, "see [Image #1] "],
    ["see now", 3, "see [Image #1] now"],
    ["see\nnow", 3, "see [Image #1] \nnow"],
  ] as const) {
    input.value = value;
    input.setSelectionRange(at, at);
    insert(input, 1, 1);
    expect(input.value).toBe(result);
    expect(input.value.slice(0, input.selectionStart)).toMatch(/\] $/);
    expect(input.selectionEnd).toBe(input.selectionStart);
  }
});

it("restores plain words when attachments are not retained", () => {
  const draft = composerDraft("images", 4, false, () => 2);
  draft.edit("use [Image #2] with [Image #1] here");
  flush();
  expect(draft.draft()).toContain("[Image #2]");
  expect(composerDraft("images", 4, false).draft()).toBe("use with here");
});

it("recalls a marker as ordinary text without bringing back the image", () => {
  const draft = recalledDraft(
    { spaceId: "recall-images", activationEpoch: 4 },
    false,
  );
  draft.accepted({ text: "see [Image #1]", images: ["one"] });
  draft.recall("ArrowUp");
  flush();
  expect(draft.draft()).toBe("see [Image #1]");
  expect(draft.media.items()).toHaveLength(0);
});
