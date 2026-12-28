import { toast } from "@/ui/toast";
import { expect, it, vi } from "vitest";
import {
  selectionReader,
  type ToolView,
  workspaceTool,
} from "../workspaceTools";

vi.mock("@/ui/toast", () => ({ toast: vi.fn() }));
function fixture() {
  const v: ToolView = {
    space: "a",
    active: 1,
    secondary: null,
    ratio: 0.5,
    tabs: [1, 2, 3].map((id) => ({
      id,
      title: "term" + id,
      cold: false,
      private: id === 3,
      kind: "terminal",
      activeLeafId: id,
      cwd:null,blocks:false,customTitle:null,tree:{kind:"leaf",id,slotId:null,cwd:null},
    })) as ToolView["tabs"],
    split: (id) => {
      v.secondary = id;
    },
    resize: (n) => {
      v.ratio = n;
    },
    focus: vi.fn(),
  };
  return v;
}
it("only arranges existing public terminals in the calling workspace", async () => {
  const v = fixture();
  const layout = (action: string, tabId?: number, percent?: number) =>
    workspaceTool(() => v, "a", 1, "manage_layout", { action, tabId, percent });
  expect(
    JSON.stringify(await workspaceTool(() => v, "a", 1, "list_terminals", {})),
  ).not.toContain("term3");
  expect((await workspaceTool(() => v, "b", 1, "list_terminals", {})).ok).toBe(
    false,
  );
  expect((await layout("split", 3)).ok).toBe(false);
  await layout("split", 2);
  await layout("split", 2);
  expect(v.secondary).toBe(2);
  await layout("resize", undefined, 70);
  expect(v.ratio).toBe(0.7);
  await layout("restore");
  expect(v.secondary).toBeNull();
  expect(v.tabs).toHaveLength(3);
  expect(v.focus).not.toHaveBeenCalled();
});
it("requires fresh consent for the same selection, expires and rejects replay", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const v = fixture();
  v.tabs = [
    ...v.tabs,
    { kind: "editor", id: 4, title: "file" } as ToolView["tabs"][number],
  ];
  v.active = 4;
  let version = {};
  const cleanup = selectionReader(4, () => ({ text: "selected", version }));
  const ask = () => workspaceTool(() => v, "a", 1, "get_selection", {});
  const allow = () =>
    vi
      .mocked(toast)
      .mock.calls.at(-1)?.[1]
      ?.action?.onClick?.(new MouseEvent("click"));
  try {
    const first = ask();
    version = {};
    allow();
    expect((await first).ok).toBe(false);
    const expired = ask();
    vi.advanceTimersByTime(4500);
    allow();
    expect((await expired).ok).toBe(false);
    const last = ask();
    expect((await ask()).ok).toBe(false);
    allow();
    expect(await last).toEqual({ ok: true, result: { text: "selected" } });
  } finally {
    cleanup();
    vi.restoreAllMocks();
    vi.useRealTimers();
  }
});
it("refuses layout targeting nothing and keeps repeated split and resize idempotent", async () => {
  const v = fixture();
  const layout = (action: string, tabId?: number, percent?: number) =>
    workspaceTool(() => v, "a", 1, "manage_layout", { action, tabId, percent });
  expect((await layout("focus", 99)).ok).toBe(false);
  expect(v.focus).not.toHaveBeenCalled();
  expect((await layout("split", 1)).ok).toBe(false);
  expect((await layout("resize", undefined, 70)).ok).toBe(false);
  await layout("split", 2);
  await layout("split", 2);
  await layout("split", 2);
  expect(v.secondary).toBe(2);
  await layout("resize", undefined, 35);
  expect(v.ratio).toBe(0.35);
  await layout("resize", undefined, 35);
  expect(v.ratio).toBe(0.35);
  expect((await layout("resize", undefined, 90)).ok).toBe(false);
});

it("denies a pending selection and layout once the caller terminal closes", async () => {
  vi.useFakeTimers();
  vi.mocked(toast).mockClear();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const v = fixture();
  v.tabs = [
    ...v.tabs,
    { kind: "editor", id: 4, title: "file" } as ToolView["tabs"][number],
  ];
  v.active = 4;
  const cleanup = selectionReader(4, () => ({ text: "selected", version: {} }));
  try {
    const pending = workspaceTool(() => v, "a", 1, "get_selection", {});
    expect(vi.mocked(toast)).toHaveBeenCalledTimes(1);
    v.tabs = v.tabs.filter((tab) => tab.id !== 1);
    vi.mocked(toast).mock.calls.at(-1)?.[1]?.action?.onClick?.(
      new MouseEvent("click"),
    );
    expect((await pending).ok).toBe(false);
    expect(
      (await workspaceTool(() => v, "a", 1, "manage_layout", { action: "restore" }))
        .ok,
    ).toBe(false);
  } finally {
    cleanup();
    vi.restoreAllMocks();
    vi.useRealTimers();
  }
});

it("focuses only a public terminal and reports the action once", async () => {
  const v = fixture();
  expect(
    await workspaceTool(() => v, "a", 1, "manage_layout", {
      action: "focus",
      tabId: 2,
    }),
  ).toEqual({ ok: true, result: { action: "focus" } });
  expect(v.focus).toHaveBeenCalledWith(2);
  expect(v.focus).toHaveBeenCalledTimes(1);
  expect(
    (await workspaceTool(() => v, "a", 1, "manage_layout", {
      action: "focus",
      tabId: 3,
    })).ok,
  ).toBe(false);
  expect(v.focus).toHaveBeenCalledTimes(1);
});

it("coalesces rapid statuses", async () => {
  const v = fixture();
  await workspaceTool(() => v, "a", 1, "notify", { message: "ok" });
  expect(
    await workspaceTool(() => v, "a", 1, "notify", { message: "ok" }),
  ).toMatchObject({ result: { coalesced: true } });
});
