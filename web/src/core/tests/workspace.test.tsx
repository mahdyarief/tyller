import { useTopic } from "@/core/state";
import { workspaceTopics } from "@/core/workspace";
import { render } from "@solidjs/testing-library";
import { createSignal, flush, onCleanup } from "solid-js";
import { expect, it, vi } from "vitest";

vi.mock("@/core/state", () => ({ useTopic: vi.fn() }));
vi.mock("@/core/commands", () => ({
  commands: { workspaceFlush: vi.fn(async () => {}) },
  setRenderedWorkspaceStamp: vi.fn(),
}));

it("keeps a single space subscription across focus changes and disposes it on unmount", () => {
  const [active, setActive] = createSignal("first");
  const subscribed = new Set<string>();
  vi.mocked(useTopic).mockImplementation((topic) => {
    subscribed.add(topic);
    onCleanup(() => {
      subscribed.delete(topic);
    });
    return topic === "workspace"
      ? {
          get value() {
            return { activeId: active() };
          },
        }
      : {};
  });
  const { unmount } = render(() => {
    const topics = workspaceTopics(true);
    return <output>{topics.space()?.activeTabId}</output>;
  });
  flush();
  expect([...subscribed]).toEqual(["workspace", "space:first"]);
  setActive("second");
  flush();
  expect([...subscribed]).toEqual(["workspace", "space:second"]);
  unmount();
  expect(subscribed.size).toBe(0);
});

it("never subscribes to retired diff content for a legacy tab", () => {
  const [activeTabId, setActiveTabId] = createSignal(1);
  const subscribed = new Set<string>();
  vi.mocked(useTopic).mockImplementation((topic) => {
    subscribed.add(topic);
    onCleanup(() => subscribed.delete(topic));
    if (topic === "workspace") return { value: { activeId: "first" } };
    if (topic === "space:first") {
      return {
        get value() {
          return {
            activeTabId: activeTabId(),
            tabs: [
              { id: 1, kind: "editor" },
              { id: 2, kind: "ai-diff" },
            ],
          };
        },
      };
    }
    return {};
  });
  const { unmount } = render(() => {
    const model = workspaceTopics(true);
    return <output>{model.space()?.activeTabId}</output>;
  });
  flush();
  expect([...subscribed]).toEqual(["workspace", "space:first"]);
  setActiveTabId(2);
  flush();
  expect([...subscribed]).toEqual(["workspace", "space:first"]);
  setActiveTabId(1);
  flush();
  expect([...subscribed]).toEqual(["workspace", "space:first"]);
  unmount();
  expect(subscribed.size).toBe(0);
});

it("keeps a focus window on its own tabs and isolates its warm editors and PTYs", () => {
  const [active, setActive] = createSignal("a");
  const [focusTab, setFocusTab] = createSignal(2);
  vi.mocked(useTopic).mockImplementation((topic) => {
    if (topic === "workspace")
      return {
        get value() {
          return {
            activeId: active(),
            spaces: [
              { id: "a", view: "main" },
              { id: "b", view: "space-b" },
              { id: "c", view: "main" },
            ],
            panes: [
              { leafId: 1, pane: { spaceId: "a" } },
              { leafId: 2, pane: { spaceId: "b" } },
            ],
            openEditors: [{ spaceId: "a" }, { spaceId: "b" }],
          };
        },
      };
    return {
      get value() {
        return {
          activeTabId:
            topic === "space:b" ? focusTab() : topic === "space:c" ? 3 : 1,
          tabs: [],
        };
      },
    };
  });
  let main!: ReturnType<typeof workspaceTopics>;
  let focus!: ReturnType<typeof workspaceTopics>;
  const { unmount } = render(() => {
    main = workspaceTopics(true);
    focus = workspaceTopics(true, "b");
    return null;
  });
  flush();
  expect(main.space()?.activeTabId).toBe(1);
  expect(focus.space()?.activeTabId).toBe(2);
  expect(main.workspace()?.openEditors?.map((e) => e.spaceId)).toEqual(["a"]);
  expect(focus.workspace()?.openEditors?.map((e) => e.spaceId)).toEqual(["b"]);
  expect(main.workspace()?.panes?.map((p) => p.leafId)).toEqual([1]);
  expect(focus.workspace()?.panes?.map((p) => p.leafId)).toEqual([2]);
  setActive("c");
  flush();
  expect(main.space()?.activeTabId).toBe(3);
  expect(focus.space()?.activeTabId).toBe(2);
  setFocusTab(4);
  flush();
  expect(focus.space()?.activeTabId).toBe(4);
  expect(main.space()?.activeTabId).toBe(3);
  unmount();
});
