import { commands } from "@/core/commands";
import { previewRegistry } from "@/features/preview/PreviewRegistry";
import { pendingSplitTabs } from "@/features/preview/splitIntent";
import { fireEvent, render } from "@solidjs/testing-library";
import { createRoot } from "solid-js";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("@/features/markdown", () => ({
  MarkdownPreviewPane: (props: any) => (
    <div>
      <button type="button" onClick={() => props.onSetView("rendered")}>
        Rendered
      </button>
      <button type="button" onClick={() => props.onSetView("split")}>
        Split
      </button>
      <button type="button" onClick={() => props.onSetView("raw")}>
        Raw
      </button>
    </div>
  ),
  renderMarkdown: () => ({ fragment: document.createDocumentFragment(), localImages: [] }),
  LiveMarkdownPreview: () => <div data-testid="live-preview" />,
}));
vi.mock("@/features/editor/CodeEditor", () => ({
  CodeEditor: () => <div data-testid="code-editor" />,
  SYNTAX_MAX_BYTES: 999999,
}));
vi.mock("@/features/lsp", () => ({ createEditorLsp: () => ({}) }));
vi.mock("@/features/editor/editorPreferences", () => ({
  useEditorPreferences: () => ({ editor: () => ({}) }),
}));
vi.mock("@/core/state", () => ({ useTopic: () => ({}) }));
vi.mock("@/features/markdown/MarkdownSourcePreview", () => ({
  LiveMarkdownPreview: () => <div data-testid="live-preview" />,
}));

beforeEach(() => {
  pendingSplitTabs.clear();
});

it("clicking Split from rendered view opens Split and Raw opens Raw", async () => {
  const open = vi.spyOn(commands, "workspaceCommand").mockResolvedValue(17);
  const { reg, dispose } = createRoot((dispose) => {
    const { registry } = previewRegistry({
      spaceId: () => "work",
      workspace: () => ({ kind: "local" }) as any,
      root: () => "/work",
    });
    return { reg: registry, dispose };
  });
  try {
    const view = render(() =>
      reg.markdown({
        kind: "markdown",
        tab: { id: 42, path: "/work/README.md" } as any,
        visible: true,
      }),
    );
    const splitBtn = await view.findByRole("button", { name: "Split" });
    fireEvent.click(splitBtn);
    expect(open).toHaveBeenLastCalledWith({
      kind: "setMarkdownView",
      tabId: 42,
      rendered: false,
    });
    expect(pendingSplitTabs.has(42)).toBe(true);

    const rawBtn = view.getByRole("button", { name: "Raw" });
    fireEvent.click(rawBtn);
    expect(open).toHaveBeenLastCalledWith({
      kind: "setMarkdownView",
      tabId: 42,
      rendered: false,
    });
    expect(pendingSplitTabs.has(42)).toBe(false);
  } finally {
    dispose();
    open.mockRestore();
  }
});

it("clears pendingSplitTabs when server command fails", async () => {
  const open = vi
    .spyOn(commands, "workspaceCommand")
    .mockRejectedValue(new Error("boom"));
  const { reg, dispose } = createRoot((dispose) => {
    const { registry } = previewRegistry({
      spaceId: () => "work",
      workspace: () => ({ kind: "local" }) as any,
      root: () => "/work",
    });
    return { reg: registry, dispose };
  });
  try {
    const view = render(() =>
      reg.markdown({
        kind: "markdown",
        tab: { id: 7, path: "/work/README.md" } as any,
        visible: true,
      }),
    );
    const splitBtn = await view.findByRole("button", { name: "Split" });
    fireEvent.click(splitBtn);
    await Promise.resolve();
    await Promise.resolve();
    await new Promise((r) => setTimeout(r, 0));
    expect(pendingSplitTabs.has(7)).toBe(false);
  } finally {
    dispose();
    open.mockRestore();
  }
});

it("TextFilePane shows split mode when pendingSplitTabs is set and Raw clears it", async () => {
  const { TextFilePane } = await import("@/features/editor/TextFilePane");
  pendingSplitTabs.add(55);
  const view = render(() => (
    <TextFilePane
      {...({
        tab: { id: 55, path: "/work/README.md" },
        visible: true,
        workspace: undefined,
        surface: "main",
        text: { kind: "text", content: "# hi", path: "/work/README.md", size: 4, truncated: false },
        dirty: false,
        conflict: null,
        document: () => undefined,
        bindTextRuntime: () => () => {},
        onDirtyChange: () => {},
        runtime: {},
        onSaved: () => {},
        onReload: () => {},
        onOpen: () => {},
        onConflict: () => {},
      } as any)}
    />
  ));
  // Split mode renders editor + preview side by side.
  await view.findByTestId("code-editor");
  expect(view.getByTestId("live-preview")).toBeTruthy();
  // Mount consumed the pending split intent.
  expect(pendingSplitTabs.has(55)).toBe(false);

  // Clicking Raw clears pendingSplitTabs.
  pendingSplitTabs.add(55);
  const raw = view.getByRole("button", { name: "Raw" });
  fireEvent.click(raw);
  expect(pendingSplitTabs.has(55)).toBe(false);
});
