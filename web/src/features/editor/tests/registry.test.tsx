import { editorRegistry } from "@/features/editor/EditorRegistry";
import type { FilePane } from "@/features/editor/FilePane";
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import type { ComponentProps } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("@/features/editor/FilePane", () => ({
  FilePane(props: ComponentProps<typeof FilePane>) {
    return (
      <button
        data-root={props.workspaceRoot}
        type="button"
        onClick={() => {
          props.onClose?.();
          void props.onOpenFile?.("/work/other.ts", 2, 3);
        }}
      >
        Open
      </button>
    );
  },
}));

afterEach(cleanup);

it("passes the editor's owning workspace and callbacks to the file pane", async () => {
  const env = { kind: "wsl", distro: "Debian" } as const;
  const spaceFor = vi.fn((_id: number) => ({
    id: "space-a",
    name: "Work",
    root: "/work",
    createdAt: null,
    updatedAt: null,
    env,
  }));
  const close = vi.fn();
  const open = vi.fn(async () => {});
  const Editor = editorRegistry({ spaceFor, isActive: () => true, open, close }).editor!;
  const view = render(() => (
    <Editor
      kind="editor"
      tab={{
        kind: "editor",
        id: 8,
        path: "/work/file.ts",
        title: "file.ts",
        preview: false,
        cold: false,
        dirty: false,
        overrideLanguage: null,
      }}
      visible
      registerCapabilities={() => () => {}}
    />
  ));
  const button = await view.findByRole("button", { name: "Open" });
  expect(button.dataset.root).toBe("/work");
  expect(spaceFor).toHaveBeenCalledWith(8);
  fireEvent.click(button);
  expect(close).toHaveBeenCalledExactlyOnceWith(8);
  expect(open).toHaveBeenCalledExactlyOnceWith("/work/other.ts", 2, 3);
});

it("does not register a built-in AI diff pane", () => {
  const registry = editorRegistry({
    spaceFor: vi.fn(),
    isActive: vi.fn(),
    open: vi.fn(),
    close: vi.fn(),
  });
  expect(Object.keys(registry)).toEqual(["editor"]);
});
