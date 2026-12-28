import {
  markdownMindMap,
  rememberMarkdownView,
} from "@/features/markdown/lib/markmapView";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { parseMarkmap, updateMarkmap } from "../lib/markmap";
import { MarkdownPreviewPane } from "../MarkdownPreviewPane";
import { MarkmapPreview } from "../MarkmapPreview";
import { parseMarkdown } from "../markdownContent";
import { renderMarkdown } from "../renderMarkdown";

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("detects markmap files and top-level front matter, remembering a choice per tab and path", () => {
  const source = "---\nmarkmap:\n  maxWidth: 240\n---\n# Plan";
  expect(markdownMindMap(4, "Plan.MM.MD", "")).toBe(true);
  expect(markdownMindMap(4, "plan.md", source)).toBe(true);
  expect(markdownMindMap(4, "plan.md", "# Plan\nmarkmap:")).toBe(false);
  expect(markdownMindMap(4, "plan.md", "---\nx:\n  markmap: true\n---")).toBe(
    false,
  );
  rememberMarkdownView(4, "plan.md", false);
  expect(markdownMindMap(4, "plan.md", source)).toBe(false);
  rememberMarkdownView(4, "plan.md", true);
  expect(markdownMindMap(4, "plan.md", "# Plan")).toBe(true);
  expect(markdownMindMap(4, "new.md", "# Plan")).toBe(false);
});

it("derives view options and sanitizes every label before insertion", () => {
  const { root, options } = parseMarkmap(
    `---
markmap:
  colorFreezeLevel: 2
  initialExpandLevel: 3
  maxWidth: 240
  extraJs: https://example.org/script.js
---
# Plan
- <script>alert(1)</script> <img src="https://example.org/a" onerror="alert(1)" alt="alt">
- <a href="javascript:alert(1)">bad</a> [OK](notes.md)
`,
    "/w/plan.md",
  );
  expect(options).toMatchObject({ initialExpandLevel: 3, maxWidth: 240 });
  expect(options).not.toHaveProperty("extraJs");
  const labels = JSON.stringify(root);
  expect(labels).not.toMatch(/script|onerror|javascript:|https:|<img/i);
  expect(labels).toContain("notes.md");
  expect(labels).toContain("alt");
});

it("updates through setData on the same instance, preserving folded branches and fitting once", async () => {
  const map = {
    state: {
      data: undefined as ReturnType<typeof parseMarkmap>["root"] | undefined,
    },
    options: { initialExpandLevel: -1 },
    setData: vi.fn((data: ReturnType<typeof parseMarkmap>["root"]) => {
      map.state.data = data;
    }),
    fit: vi.fn(),
  };
  await updateMarkmap(map as never, "# Plan\n- Branch\n  - One", "/plan.md");
  const branch = map.state.data?.children[0];
  if (!branch) throw new Error("Missing branch");
  branch.payload = { fold: 1 };
  await updateMarkmap(map as never, "# Plan\n- Branch\n  - Two", "/plan.md");
  expect(map.state.data?.children[0].payload?.fold).toBe(1);
  expect(map.setData).toHaveBeenCalledTimes(2);
  expect(map.fit).toHaveBeenCalledTimes(1);
});

it("renders the source of an invalid markmap fence and disposes it on abort", async () => {
  const controller = new AbortController();
  const tree = parseMarkdown("```markmap\nNo headings\n```");
  const { fragment } = renderMarkdown(tree, {
    path: "/a.md",
    boundary: "/",
    signal: controller.signal,
  });
  const holder = document.body.appendChild(document.createElement("div"));
  holder.append(fragment);
  try {
    expect((await screen.findByRole("alert")).textContent).toContain(
      "Add a heading",
    );
    expect(screen.getByText("No headings")).toBeTruthy();
    controller.abort();
    expect(holder.querySelector("svg")).toBeNull();
  } finally {
    controller.abort();
    holder.remove();
  }
});

it("reports empty maps and rejects excessive node counts", async () => {
  render(() => <MarkmapPreview code="" path="/a.md" />);
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Add a heading",
  );
  expect(() =>
    parseMarkmap(`# Plan\n${"- node\n".repeat(500)}`, "/a.md"),
  ).toThrow("500 nodes");
});

it("switches between Preview and Mind map, remembering the selection after remount", async () => {
  const mount = () =>
    render(() => (
      <MarkdownPreviewPane
        tabId={60}
        path="/w/notes.md"
        visible
        source="# Notes"
        onSetView={vi.fn()}
      />
    ));
  const first = mount();
  fireEvent.click(first.getByRole("button", { name: "Mind map" }));
  await first.findByRole("button", { name: "Preview" });
  first.unmount();
  const second = mount();
  fireEvent.click(await second.findByRole("button", { name: "Preview" }));
  flush();
  expect(second.container.querySelector(".markdown-body")?.textContent).toContain("Notes");
  expect(second.queryByRole("button", { name: "Preview" })).toBeNull();
});
