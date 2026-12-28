// @vitest-environment jsdom

import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { commandRows, localCommand } from "./commands";
import { mention, routeKey } from "./keyRouter";
import { pasteWarning } from "./PasteWarning";
import { insertPath, searchPaths } from "./pathCompletion";
import { recalledDraft } from "./recall";

const api = vi.hoisted(() => ({
  fsSearch: vi.fn(),
  fsWarmIndex: vi.fn(),
  fsListFiles: vi.fn(),
}));
vi.mock("@/core/commands", () => ({ commands: api }));
afterEach(() => {
  vi.useRealTimers();
  vi.resetAllMocks();
  localStorage.clear();
});

it("recalls only this Space's last 50 accepted text messages without persisting previews", () => {
  const draft = recalledDraft(
    { spaceId: "history", activationEpoch: 4 },
    false,
  );
  for (let n = 0; n <= 50; n++) draft.accepted({ text: String(n) });
  draft.accepted({ text: "password: xyz" });
  draft.accepted({ text: "see image", images: ["id"] });
  expect(
    recalledDraft({ spaceId: "other", activationEpoch: 4 }, false).recall(
      "ArrowUp",
    ),
  ).toBe(false);
  const next = recalledDraft({ spaceId: "history", activationEpoch: 4 }, false);
  expect(next.recall("ArrowDown")).toBe(false);
  next.recall("ArrowUp");
  flush();
  expect(next.draft()).toBe("50");
  expect(localStorage.length).toBe(0);
  next.recall("ArrowDown");
  flush();
  expect(next.draft()).toBe("");
  for (let n = 0; n < 55; n++) next.recall("ArrowUp");
  flush();
  expect(next.draft()).toBe("1");
  next.recall("Escape");
  flush();
  expect(next.draft()).toBe("");
  next.edit("mine");
  flush();
  expect(next.recall("ArrowUp")).toBe(false);
});

it("counts excess UTF-8 bytes and only controls refused by the host", () => {
  const limit = "é".repeat(16384);
  expect(pasteWarning(limit)).toBeUndefined();
  expect(pasteWarning("a\t\n\rb")).toBeUndefined();
  expect(pasteWarning(`${limit}x`)?.detail).toBe("1 byte over");
  expect(pasteWarning(`${limit}\0\u007f\u0085`)?.detail).toBe(
    "4 bytes over · 3 unsupported control characters",
  );
});

it("keeps unmatched slash text ordinary and hides inaccessible actions", () => {
  const context = {
    manage: false,
    model: vi.fn(),
    search: vi.fn(),
    settings: vi.fn(),
    recall: vi.fn(),
  };
  expect(commandRows("/", context).map((row) => row.name)).toEqual(["search"]);
  expect(
    commandRows("/s", { ...context, manage: true }).map((row) => row.name),
  ).toEqual(["search", "settings"]);
  expect(commandRows(" /", context)).toEqual([]);
  expect(localCommand("/MODEL ")).toBe(true);
  expect(localCommand("/models")).toBe(false);
});

it("routes IME, selection, modifiers, line boundaries, popup, recall and phone Enter safely", () => {
  const input = document.createElement("textarea");
  const recall = vi.fn(() => true);
  const submit = vi.fn();
  const list = vi.fn(() => false);
  const key = (key: string, init: KeyboardEventInit = {}, phone = false) =>
    routeKey(
      new KeyboardEvent("keydown", { key, ...init }),
      input,
      list,
      recall,
      phone,
      submit,
    );
  key("Enter", { isComposing: true });
  key("Enter", { keyCode: 229 });
  key("ArrowUp", { ctrlKey: true });
  input.value = "a\nb\nc";
  input.setSelectionRange(0, 1);
  key("ArrowUp");
  expect(list).not.toHaveBeenCalled();
  input.setSelectionRange(2, 2);
  key("ArrowUp");
  key("ArrowDown");
  input.setSelectionRange(0, 0);
  list.mockReturnValueOnce(true);
  key("ArrowUp");
  expect(recall).not.toHaveBeenCalled();
  key("ArrowUp");
  expect(recall).toHaveBeenCalledOnce();
  key("Enter", {}, true);
  key("Enter", { shiftKey: true });
  list.mockReturnValueOnce(true);
  key("Enter");
  expect(submit).not.toHaveBeenCalled();
  key("Enter");
  expect(submit).toHaveBeenCalledOnce();
});

it("replaces only the @token with a quoted dropped path", () => {
  expect(mention("me@here", 7)).toBeUndefined();
  expect(mention("@abc", 4)?.start).toBe(0);
  const input = document.createElement("textarea");
  input.value = "read @readme now";
  const token = mention(input.value, 8);
  if (!token) throw Error("Missing mention");
  expect(token.query).toBe("re");
  expect(insertPath(input, token.start, token.end, "/project/a b")).toBe(
    "read '/project/a b' now",
  );
});

it("caps results and supersedes stale work without publishing it", async () => {
  vi.useFakeTimers();
  const scope = {
    root: "/space",
    env: { kind: "local" as const },
    canWrite: false,
  };
  const publish = vi.fn();
  api.fsWarmIndex.mockResolvedValue(null);
  let finish!: (value: unknown) => void;
  api.fsSearch.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  searchPaths({ ...scope, blocked: "offline" }, "a", "k", publish);
  const cancel = searchPaths(scope, "a", "k", publish);
  await vi.advanceTimersByTimeAsync(121);
  cancel?.();
  expect(api.fsWarmIndex).toHaveBeenCalledWith(
    "/space",
    scope.env,
    false,
    "k",
    true,
  );
  api.fsSearch.mockResolvedValueOnce({
    hits: Array(30).fill({ name: "current" }),
  });
  searchPaths(scope, "ab", "k", publish);
  await vi.advanceTimersByTimeAsync(121);
  finish({ hits: [{ name: "old" }] });
  await Promise.resolve();
  expect(api.fsSearch).toHaveBeenCalledTimes(2);
  expect(publish).toHaveBeenCalledOnce();
  expect(publish.mock.calls[0][0]).toHaveLength(12);
});
