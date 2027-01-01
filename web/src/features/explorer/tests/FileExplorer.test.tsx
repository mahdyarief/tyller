import type { Meta, Node_Serialize } from "@/core/commands";
import { toast } from "@/ui/toast";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { FileExplorer, type FileExplorerHandle } from "../FileExplorer";
import { keepExplorerSpaces, places } from "../lib/places";

const ipc = vi.hoisted(() => ({
  explorerOpen: vi.fn(),
  explorerSetExpanded: vi.fn(),
  explorerSetPreferences: vi.fn(),
  explorerCreate: vi.fn(),
  explorerRename: vi.fn(),
  explorerPlanMove: vi.fn(),
  explorerMove: vi.fn(),
  explorerCopy: vi.fn(),
  explorerDelete: vi.fn(),
  explorerClipboardSet: vi.fn(),
  explorerPaste: vi.fn(),
  fsSearch: vi.fn(),
}));
const native = vi.hoisted(() => ({
  isTauri: true,
  listen: vi.fn(),
  detach: vi.fn(),
  reveal: vi.fn(),
  writeText: vi.fn(),
  retainTopic: vi.fn(),
  releaseTopic: vi.fn(),
}));
vi.mock("@/core/commands", () => ({ commands: ipc }));
vi.mock("@/core/state", async () => {
  const { onCleanup } = await import("solid-js");
  return {
    useStateStreamToken: () => () => session(),
    useTopic(name: string) {
      native.retainTopic(name);
      onCleanup(() => native.releaseTopic(name));
      return {
        get value() {
          const other = others()[name];
          if (other !== undefined) return other;
          return name.endsWith(":meta") ? meta() : nodes();
        },
      };
    },
  };
});
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  isTauri: () => native.isTauri,
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: native.listen }),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: native.writeText,
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: native.reveal,
}));

const root = "/workspace";
const folder = `${root}/src`;
const file = `${root}/index.ts`;
const hidden = `${root}/.hidden`;
const empty: Node_Serialize = {
  entry: null,
  children: null,
  error: null,
  gitStatus: null,
};
function node(
  name: string,
  kind: "dir" | "file",
  data: Partial<Node_Serialize> = {},
): Node_Serialize {
  return {
    ...empty,
    entry: { name, kind, gitignored: false, size: 0, mtime: 0 },
    ...data,
  };
}

const [nodes, setNodes] = createSignal<Record<string, Node_Serialize>>({});
const [meta, setMeta] = createSignal<Meta>();
const [session, setSession] = createSignal<string | undefined>("session");
// Topics of a second folder; null while the host has not answered.
const [others, setOthers] = createSignal<Record<string, unknown>>({});
const preferences = { showHidden: false, gitDecorations: true };

type NativeDrop = (event: {
  payload: {
    type: "drop" | "over" | "leave";
    position: { x: number; y: number };
    paths?: string[];
  };
}) => void;
let drop: NativeDrop;

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(72);
  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: vi.fn(),
  });
  ipc.explorerOpen.mockResolvedValue("root-id");
  ipc.explorerSetExpanded.mockResolvedValue(null);
  ipc.explorerSetPreferences.mockResolvedValue(null);
  ipc.explorerCreate.mockResolvedValue(null);
  ipc.explorerRename.mockResolvedValue(null);
  ipc.explorerPlanMove.mockResolvedValue([]);
  ipc.explorerMove.mockResolvedValue({ status: "moved" });
  ipc.explorerCopy.mockResolvedValue({ created: [], failed: [] });
  ipc.explorerDelete.mockResolvedValue({ deleted: [], failed: 0 });
  ipc.explorerClipboardSet.mockResolvedValue(null);
  ipc.explorerPaste.mockResolvedValue({ created: [], failed: [] });
  ipc.fsSearch.mockResolvedValue({
    hits: [],
    cancelled: false,
    truncated: false,
  });
  native.listen.mockImplementation((callback: NativeDrop) => {
    drop = callback;
    return Promise.resolve(native.detach);
  });
  native.reveal.mockResolvedValue(undefined);
  native.writeText.mockResolvedValue(undefined);
  places.clear();
  keepExplorerSpaces(new Set(["space", "other"]));
  setSession("session");
  setOthers({});
  setMeta({ root, expanded: [], preferences, repository: false });
  setNodes({
    [root]: { ...empty, children: [folder, file] },
    [folder]: node("src", "dir"),
    [file]: node("index.ts", "file"),
  });
  flush();
});

afterEach(() => {
  cleanup();
  flush();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function mount(extra: Partial<Parameters<typeof FileExplorer>[0]> = {}) {
  const open = vi.fn();
  let handle: FileExplorerHandle | undefined;
  const view = render(() => (
    <FileExplorer
      rootPath={root}
      spaceId="space"
      preferences={preferences}
      onOpenFile={open}
      register={(next) => {
        handle = next;
      }}
      {...extra}
    />
  ));
  flush();
  return { ...view, open, handle: () => handle };
}

function expectKeysLeftToIme(input: HTMLElement, keys: string[]) {
  for (const composition of [{ isComposing: true }, { keyCode: 229 }]) {
    for (const key of keys) {
      expect(fireEvent.keyDown(input, { key, ...composition })).toBe(true);
    }
  }
  flush();
  expect(document.activeElement).toBe(input);
}

it("windows a native-order tree and navigates across non-mounted rows", async () => {
  const paths = Array.from(
    { length: 100 },
    (_, index) => `${root}/file-${index}.txt`,
  );
  setNodes({
    ...Object.fromEntries(
      paths.map((path, index) => [path, node(`file-${index}.txt`, "file")]),
    ),
    [root]: { ...empty, children: paths },
  });
  const view = mount();
  await view.findByRole("treeitem", { name: "file-0.txt" });
  expect(view.queryByRole("treeitem", { name: "file-90.txt" })).toBeNull();
  const tree = view.getByRole("tree");
  fireEvent.keyDown(tree, { key: "End" });
  flush();
  fireEvent.keyDown(tree, { key: "Enter" });
  expect(view.open).toHaveBeenCalledWith(paths[99]);
  const row = await view.findByRole("treeitem", { name: "file-99.txt" });
  expect(row.getAttribute("aria-selected")).toBe("true");
  fireEvent.keyDown(tree, { key: "ArrowUp" });
  flush();
  fireEvent.keyDown(tree, { key: "Enter" });
  expect(view.open).toHaveBeenLastCalledWith(paths[98]);
  expect(view.queryByRole("treeitem", { name: "file-0.txt" })).toBeNull();
});

it("expands from the topic, reveals a descendant, and uses typed create and rename commands", async () => {
  const nested = `${folder}/readme.md`;
  const renamed = `${folder}/guide.md`;
  ipc.explorerRename.mockResolvedValue(renamed);
  const onPathRenamed = vi.fn();
  const view = mount({ onPathRenamed });
  await view.findByRole("treeitem", { name: "src" });
  view.handle()?.reveal(nested);
  flush();
  expect(ipc.explorerSetExpanded).toHaveBeenCalledWith("root-id", folder, true);
  setMeta({ root, expanded: [folder], preferences, repository: false });
  setNodes({
    ...nodes(),
    [folder]: node("src", "dir", { children: [nested] }),
    [nested]: node("readme.md", "file"),
  });
  flush();
  const nestedItem = view.getByRole("treeitem", { name: "readme.md" });
  expect(nestedItem.getAttribute("aria-selected")).toBe("true");
  fireEvent.keyDown(view.getByRole("tree"), { key: "F2" });
  flush();
  const rename = view.getByRole("textbox", { name: "Rename" });
  fireEvent.input(rename, { target: { value: "gui.md" } });
  expectKeysLeftToIme(rename, ["Enter", "Escape"]);
  expect(ipc.explorerRename).not.toHaveBeenCalled();
  fireEvent.input(rename, { target: { value: "guide.md" } });
  fireEvent.keyDown(rename, { key: "Enter" });
  flush();
  await waitFor(() =>
    expect(onPathRenamed).toHaveBeenCalledWith(nested, renamed, null),
  );
  expect(ipc.explorerRename).toHaveBeenCalledExactlyOnceWith(
    "root-id",
    nested,
    "guide.md",
  );

  fireEvent.click(view.getByRole("button", { name: "New file" }));
  flush();
  const create = view.getByRole("textbox", { name: "New file" });
  fireEvent.input(create, { target: { value: "new.txt" } });
  expectKeysLeftToIme(create, ["Enter", "Escape"]);
  expect(ipc.explorerCreate).not.toHaveBeenCalled();
  fireEvent.keyDown(create, { key: "Escape" });
  flush();
  expect(ipc.explorerCreate).not.toHaveBeenCalled();

  fireEvent.click(view.getByRole("button", { name: "New file" }));
  flush();
  const accepted = view.getByRole("textbox", { name: "New file" });
  fireEvent.input(accepted, { target: { value: "new.txt" } });
  fireEvent.keyDown(accepted, { key: "Enter" });
  flush();
  expect(ipc.explorerCreate).toHaveBeenCalledExactlyOnceWith(
    "root-id",
    root,
    "new.txt",
    false,
  );
});

it("retries a pending reveal when the native explorer root reopens", async () => {
  const [visible, setVisible] = createSignal(true);
  const view = mount({
    get visible() {
      return visible();
    },
  });
  await view.findByRole("treeitem", { name: "src" });
  view.handle()?.reveal(`${folder}/readme.md`);
  flush();
  expect(ipc.explorerSetExpanded).toHaveBeenCalledExactlyOnceWith(
    "root-id",
    folder,
    true,
  );

  setVisible(false);
  flush();
  ipc.explorerOpen.mockResolvedValueOnce("replacement-root");
  setVisible(true);
  flush();
  await waitFor(() =>
    expect(ipc.explorerSetExpanded).toHaveBeenLastCalledWith(
      "replacement-root",
      folder,
      true,
    ),
  );
});

it("reacts to Git decoration frames and releases native work while collapsed", async () => {
  const [visible, setVisible] = createSignal(true);
  const [showHidden, setShowHidden] = createSignal(false);
  const view = mount({
    get visible() {
      return visible();
    },
    get preferences() {
      return { showHidden: showHidden(), gitDecorations: true };
    },
  });
  await view.findByRole("treeitem", { name: "index.ts" });
  expect(
    view.getByText("index.ts").classList.contains("text-[#7a5200]"),
  ).toBe(false);
  setNodes({
    ...nodes(),
    [file]: node("index.ts", "file", { gitStatus: "M" }),
  });
  flush();
  expect(
    view.getByText("index.ts").classList.contains("text-[#7a5200]"),
  ).toBe(true);
  setShowHidden(true);
  flush();
  await waitFor(() =>
    expect(ipc.explorerSetPreferences).toHaveBeenCalledWith("root-id", {
      showHidden: true,
      gitDecorations: true,
    }),
  );
  setNodes({
    ...nodes(),
    [root]: { ...empty, children: [folder, hidden, file] },
    [hidden]: node(".hidden", "file"),
  });
  flush();
  expect(view.getByText(".hidden")).toBeTruthy();

  setVisible(false);
  flush();
  expect(native.releaseTopic).toHaveBeenCalledWith("explorer:root-id");
  expect(native.releaseTopic).toHaveBeenCalledWith("explorer:root-id:meta");
  expect(native.detach).toHaveBeenCalledTimes(1);
  expect(view.handle()).toBeUndefined();
  fireEvent.keyDown(view.getByRole("tree"), {
    key: "v",
    ctrlKey: true,
    metaKey: false,
  });
  expect(ipc.explorerPaste).not.toHaveBeenCalled();
  setVisible(true);
  flush();
  await view.findByRole("treeitem", { name: "index.ts" });
  expect(ipc.explorerOpen).toHaveBeenCalledTimes(2);
});

it("plans pointer moves and routes Alt-drag and native drops through copy", async () => {
  const moved = `${folder}/index.ts`;
  ipc.explorerPlanMove.mockResolvedValue([
    { from: file, to: moved, name: "index.ts" },
  ]);
  const onPathRenamed = vi.fn();
  const view = mount({ onPathRenamed });
  const source = await view.findByRole("treeitem", { name: "index.ts" });
  const destination = view.getByRole("treeitem", { name: "src" });
  vi.mocked(document.elementFromPoint).mockReturnValue(destination);
  fireEvent.pointerDown(source, {
    pointerId: 1,
    button: 0,
    clientX: 1,
    clientY: 1,
  });
  fireEvent.pointerMove(window, { pointerId: 1, clientX: 10, clientY: 30 });
  flush();
  expect(destination.classList.contains("ring-1")).toBe(true);
  fireEvent.pointerUp(window, { pointerId: 1, clientX: 10, clientY: 30 });
  await waitFor(() =>
    expect(onPathRenamed).toHaveBeenCalledWith(file, moved, null),
  );
  expect(ipc.explorerPlanMove).toHaveBeenCalledWith(
    "root-id",
    [file],
    folder,
    true,
  );
  expect(ipc.explorerMove).toHaveBeenCalledWith("root-id", file, moved, null);

  fireEvent.pointerDown(source, {
    pointerId: 2,
    button: 0,
    clientX: 1,
    clientY: 1,
  });
  fireEvent.pointerMove(window, {
    pointerId: 2,
    clientX: 10,
    clientY: 30,
    altKey: true,
  });
  fireEvent.pointerUp(window, {
    pointerId: 2,
    clientX: 10,
    clientY: 30,
    altKey: true,
  });
  expect(ipc.explorerCopy).toHaveBeenCalledWith(
    "root-id",
    [file],
    folder,
    true,
  );

  drop({
    payload: {
      type: "drop",
      position: { x: 10, y: 30 },
      paths: ["/outside/picture.png"],
    },
  });
  expect(ipc.explorerCopy).toHaveBeenCalledWith(
    "root-id",
    ["/outside/picture.png"],
    folder,
    false,
  );
});

it("requires a second delete action and uses the native file clipboard", async () => {
  const view = mount();
  const row = await view.findByRole("treeitem", { name: "index.ts" });
  fireEvent.contextMenu(row);
  flush();
  const paste = await screen.findByRole("menuitem", { name: "Paste" });
  expect(paste.textContent).toMatch(/(?:Ctrl\+|⌘)V/);
  fireEvent.click(paste);
  flush();
  await waitFor(() =>
    expect(ipc.explorerPaste).toHaveBeenCalledWith("root-id", root),
  );

  fireEvent.contextMenu(row);
  flush();
  const remove = await screen.findByRole("menuitem", { name: "Delete" });
  expect(remove.dataset.variant).toBe("destructive");
  expect(remove.previousElementSibling?.tagName).toBe("HR");
  fireEvent.click(remove);
  flush();
  expect(ipc.explorerDelete).not.toHaveBeenCalled();
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Click again to confirm" }),
  );
  flush();
  expect(ipc.explorerDelete).toHaveBeenCalledWith("root-id", [file]);
});

it("copies one file from the menu and pastes afterwards", async () => {
  const view = mount();
  const row = await view.findByRole("treeitem", { name: "index.ts" });
  fireEvent.contextMenu(row);
  flush();
  const copy = await screen.findByRole("menuitem", { name: "Copy" });
  expect(copy.textContent).toMatch(/(?:Ctrl\+|⌘)C/);
  fireEvent.click(copy);
  flush();
  await waitFor(() =>
    expect(ipc.explorerClipboardSet).toHaveBeenCalledWith("root-id", [file]),
  );

  fireEvent.contextMenu(row);
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Paste" }));
  flush();
  await waitFor(() =>
    expect(ipc.explorerPaste).toHaveBeenCalledWith("root-id", root),
  );
});

it("copies a folder from the context menu", async () => {
  const view = mount();
  const row = await view.findByRole("treeitem", { name: "src" });
  fireEvent.contextMenu(row);
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Copy" }));
  flush();
  await waitFor(() =>
    expect(ipc.explorerClipboardSet).toHaveBeenCalledWith("root-id", [folder]),
  );
});

it("copies several selected items from their context menu", async () => {
  const view = mount();
  const fileRow = await view.findByRole("treeitem", { name: "index.ts" });
  fireEvent.click(fileRow);
  flush();
  const folderRow = view.getByRole("treeitem", { name: "src" });
  fireEvent.click(folderRow, { ctrlKey: true });
  flush();
  expect(fileRow.getAttribute("aria-selected")).toBe("true");
  expect(folderRow.getAttribute("aria-selected")).toBe("true");

  fireEvent.contextMenu(fileRow);
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Copy" }));
  flush();
  await waitFor(() =>
    expect(ipc.explorerClipboardSet).toHaveBeenCalledWith("root-id", [
      file,
      folder,
    ]),
  );
});

function delayFileCopy() {
  let finish!: (error?: string) => void;
  ipc.explorerClipboardSet.mockReturnValueOnce(
    new Promise<void>((resolve, reject) => {
      finish = (error) => (error ? reject(error) : resolve());
    }),
  );
  return finish;
}

it("orders copies before paste and snapshots the target", async () => {
  const first = delayFileCopy();
  const second = delayFileCopy();
  const view = mount();
  await view.findByRole("treeitem", { name: "index.ts" });
  const tree = view.getByRole("tree");
  fireEvent.keyDown(tree, { key: "End" });
  flush();
  fireEvent.keyDown(tree, { key: "c", ctrlKey: true });
  fireEvent.keyDown(tree, { key: "Home" });
  flush();
  fireEvent.keyDown(tree, { key: "c", ctrlKey: true });
  fireEvent.keyDown(tree, { key: "End" });
  flush();
  fireEvent.keyDown(tree, { key: "v", ctrlKey: true });
  fireEvent.keyDown(tree, { key: "v", ctrlKey: true });
  fireEvent.keyDown(tree, { key: "Home" });
  flush();
  expect(ipc.explorerClipboardSet.mock.calls).toEqual([["root-id", [file]]]);
  expect(ipc.explorerPaste).not.toHaveBeenCalled();
  first();
  await waitFor(() =>
    expect(ipc.explorerClipboardSet).toHaveBeenNthCalledWith(2, "root-id", [
      folder,
    ]),
  );
  expect(ipc.explorerPaste).not.toHaveBeenCalled();
  second();
  await waitFor(() =>
    expect(ipc.explorerPaste.mock.calls).toEqual([["root-id", root]]),
  );
});

it("skips a paste after copy fails and lets the next copy through", async () => {
  const onError = vi.fn();
  ipc.explorerClipboardSet.mockRejectedValueOnce("source missing");
  const view = mount({ onError });
  await view.findByRole("treeitem", { name: "index.ts" });
  const tree = view.getByRole("tree");
  fireEvent.keyDown(tree, { key: "End" });
  flush();
  const copyPaste = () => {
    fireEvent.keyDown(tree, { key: "c", ctrlKey: true });
    fireEvent.keyDown(tree, { key: "v", ctrlKey: true });
  };
  copyPaste();
  await waitFor(() =>
    expect(onError).toHaveBeenCalledWith(
      "Could not copy files: source missing",
    ),
  );
  expect(onError).toHaveBeenCalledTimes(1);
  expect(ipc.explorerPaste).not.toHaveBeenCalled();
  copyPaste();
  await waitFor(() => expect(ipc.explorerPaste).toHaveBeenCalledTimes(1));
});

it.each([true, false])(
  "drops a closed workspace's paste and shares its copy result with the next workspace (success: %s)",
  async (success) => {
    const finish = delayFileCopy();
    const onError = vi.fn();
    const view = mount({ onError });
    const row = await view.findByRole("treeitem", { name: "index.ts" });
    const tree = view.getByRole("tree");
    fireEvent.keyDown(tree, { key: "End" });
    flush();
    fireEvent.keyDown(tree, { key: "c", ctrlKey: true });
    fireEvent.contextMenu(row);
    flush();
    fireEvent.click(await screen.findByRole("menuitem", { name: "Paste" }));
    view.unmount();
    ipc.explorerOpen.mockResolvedValueOnce("next-id");
    const next = mount({ spaceId: "other", onError });
    await next.findByRole("treeitem", { name: "index.ts" });
    fireEvent.keyDown(next.getByRole("tree"), { key: "v", ctrlKey: true });
    expect(ipc.explorerPaste).not.toHaveBeenCalled();
    finish(success ? undefined : "source removed");
    if (success) {
      await waitFor(() =>
        expect(ipc.explorerPaste.mock.calls).toEqual([["next-id", null]]),
      );
      expect(onError).not.toHaveBeenCalled();
    } else {
      await waitFor(() =>
        expect(onError).toHaveBeenCalledExactlyOnceWith(
          "Could not copy files: source removed",
        ),
      );
      expect(ipc.explorerPaste).not.toHaveBeenCalled();
    }
  },
);

it.each(["removed", "replaced with a file", "unchanged"])(
  "keeps the queued folder destination when it is %s",
  async (change) => {
    const finish = delayFileCopy();
    const onError = vi.fn();
    const view = mount({ onError });
    await view.findByRole("treeitem", { name: "index.ts" });
    const tree = view.getByRole("tree");
    fireEvent.keyDown(tree, { key: "End" });
    flush();
    fireEvent.keyDown(tree, { key: "c", ctrlKey: true });
    fireEvent.keyDown(tree, { key: "Home" });
    flush();
    fireEvent.keyDown(tree, { key: "v", ctrlKey: true });
    if (change === "replaced with a file")
      setNodes({ ...nodes(), [folder]: node("src", "file") });
    else if (change === "removed")
      setNodes({
        [root]: { ...empty, children: [file] },
        [file]: node("index.ts", "file"),
      });
    flush();
    finish();
    if (change === "unchanged") {
      await waitFor(() =>
        expect(ipc.explorerPaste).toHaveBeenCalledExactlyOnceWith(
          "root-id",
          folder,
        ),
      );
      expect(onError).not.toHaveBeenCalled();
    } else {
      await waitFor(() => expect(onError).toHaveBeenCalledOnce());
      expect(ipc.explorerPaste).not.toHaveBeenCalled();
    }
  },
);

it("does not apply a paste completion from a different workspace", async () => {
  const [distro, setDistro] = createSignal("Ubuntu");
  let finishPaste: (result: { created: string[]; failed: [] }) => void =
    () => {};
  ipc.explorerPaste.mockReturnValueOnce(
    new Promise((resolve) => {
      finishPaste = resolve;
    }),
  );
  ipc.explorerOpen.mockImplementation((_space, _root, workspace) =>
    Promise.resolve(workspace.distro),
  );
  const view = mount({
    get workspace() {
      return { kind: "wsl" as const, distro: distro() };
    },
  });
  const row = await view.findByRole("treeitem", { name: "index.ts" });
  fireEvent.contextMenu(row);
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: /^Paste/ }));
  expect(ipc.explorerPaste).toHaveBeenCalledWith("Ubuntu", root);

  setDistro("Debian");
  flush();
  await waitFor(() =>
    expect(native.retainTopic).toHaveBeenCalledWith("explorer:Debian"),
  );
  finishPaste({ created: [file], failed: [] });
  await Promise.resolve();
  flush();
  await waitFor(() =>
    expect(
      view
        .getByRole("treeitem", { name: "index.ts" })
        .getAttribute("aria-selected"),
    ).toBe("false"),
  );
});

it("uses native search after a debounce and opens its focused file", async () => {
  const view = mount();
  await view.findByRole("treeitem", { name: "index.ts" });
  ipc.fsSearch.mockResolvedValue({
    hits: [
      {
        path: file,
        rel: "index.ts",
        name: "index.ts",
        is_dir: false,
        score: 1,
      },
    ],
    cancelled: false,
    truncated: false,
  });
  fireEvent.click(view.getByRole("button", { name: "Search files" }));
  flush();
  const input = view.getByRole("textbox", { name: "Search files" });
  fireEvent.input(input, { target: { value: "index" } });
  flush();
  expect(ipc.fsSearch).not.toHaveBeenCalled();
  await waitFor(() => expect(ipc.fsSearch).toHaveBeenCalled());
  await view.findByTitle(file);
  expect(ipc.fsSearch).toHaveBeenCalledWith(
    root,
    "index",
    200,
    null,
    false,
    "explorer-search",
    false,
    false,
  );
  expectKeysLeftToIme(input, ["Enter", "Escape", "ArrowDown", "ArrowUp"]);
  expect(view.open).not.toHaveBeenCalled();
  fireEvent.keyDown(input, { key: "Enter" });
  expect(view.open).toHaveBeenCalledExactlyOnceWith(file);
  ipc.fsSearch.mockResolvedValueOnce({
    hits: [],
    cancelled: true,
    truncated: false,
  });
  fireEvent.input(input, { target: { value: "different" } });
  flush();
  expect(await view.findByText("No matches")).toBeTruthy();
  expect(view.queryByTitle(file)).toBeNull();

  fireEvent.keyDown(input, { key: "Escape" });
  flush();
  expect(view.queryByRole("textbox", { name: "Search files" })).toBeNull();
  await waitFor(() =>
    expect(document.activeElement).toBe(view.getByRole("tree")),
  );
});

it("rechecks an overwrite after confirmation and passes only the native conflict token", async () => {
  const moved = `${folder}/index.ts`;
  ipc.explorerPlanMove.mockResolvedValue([
    { from: file, to: moved, name: "index.ts" },
  ]);
  ipc.explorerMove.mockResolvedValueOnce({
    status: "conflict",
    replaceable: true,
    token: "conflict-token",
  });
  const canReplacePath = vi.fn().mockResolvedValue(true);
  const warning = vi.spyOn(toast, "warning").mockReturnValue("move-conflict");
  const view = mount({ canReplacePath });
  const source = await view.findByRole("treeitem", { name: "index.ts" });
  const destination = view.getByRole("treeitem", { name: "src" });
  vi.mocked(document.elementFromPoint).mockReturnValue(destination);
  fireEvent.pointerDown(source, {
    pointerId: 1,
    button: 0,
    clientX: 0,
    clientY: 0,
  });
  fireEvent.pointerMove(window, { pointerId: 1, clientX: 20, clientY: 20 });
  fireEvent.pointerUp(window, { pointerId: 1, clientX: 20, clientY: 20 });
  await waitFor(() => expect(warning).toHaveBeenCalledTimes(1));
  expect(ipc.explorerMove).toHaveBeenCalledTimes(1);
  expect(canReplacePath).toHaveBeenCalledWith(moved, null);
  warning.mock.calls[0]?.[1]?.action?.onClick?.(new MouseEvent("click"));
  await waitFor(() =>
    expect(ipc.explorerMove).toHaveBeenLastCalledWith(
      "root-id",
      file,
      moved,
      "conflict-token",
    ),
  );
  expect(canReplacePath).toHaveBeenCalledTimes(2);
});

it("reveals WSL paths through the host and writes relative paths through the native clipboard", async () => {
  const view = mount({ workspace: { kind: "wsl", distro: "Ubuntu" } });
  const row = await view.findByRole("treeitem", { name: "index.ts" });
  fireEvent.contextMenu(row);
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: /^Reveal in / }));
  expect(native.reveal).toHaveBeenCalledWith(
    "//wsl.localhost/Ubuntu/workspace/index.ts",
  );

  fireEvent.contextMenu(row);
  flush();
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Copy Relative Path" }),
  );
  await waitFor(() =>
    expect(native.writeText).toHaveBeenCalledWith("index.ts"),
  );
});
it.each([
  ["Copy Path", file],
  ["Copy Relative Path", "index.ts"],
])("copies inside the click over plain HTTP: %s", async (name, text) => {
  native.isTauri = false;
  const setData = vi.fn();
  let allowed = true;
  Object.defineProperty(document, "execCommand", {
    configurable: true,
    value: () => {
      if (!allowed) return false;
      const event = new Event("copy", { cancelable: true });
      Object.assign(event, { clipboardData: { setData } });
      document.dispatchEvent(event);
      return true;
    },
  });
  const failed = vi.spyOn(toast, "error");
  try {
    const view = mount();
    const row = await view.findByRole("treeitem", { name: "index.ts" });
    const choose = async () => {
      fireEvent.contextMenu(row);
      flush();
      fireEvent.click(await screen.findByRole("menuitem", { name }));
    };
    await choose();
    // No await before this line: a browser refuses a copy after the click.
    expect(setData).toHaveBeenCalledExactlyOnceWith("text/plain", text);
    expect(native.writeText).not.toHaveBeenCalled();
    expect(failed).not.toHaveBeenCalled();
    allowed = false;
    await choose();
    await waitFor(() =>
      expect(failed).toHaveBeenCalledWith(
        "Could not copy path: Clipboard is unavailable",
      ),
    );
  } finally {
    native.isTauri = true;
    Reflect.deleteProperty(document, "execCommand");
  }
});

it("keeps the inline rename mounted while scrolling", async () => {
  const paths = Array.from(
    { length: 100 },
    (_, index) => `${root}/file-${index}.txt`,
  );
  setNodes({
    ...Object.fromEntries(
      paths.map((path, index) => [path, node(`file-${index}.txt`, "file")]),
    ),
    [root]: { ...empty, children: paths },
  });
  const view = mount();
  const first = await view.findByRole("treeitem", { name: "file-0.txt" });
  fireEvent.click(first);
  flush();
  const tree = view.getByRole("tree");
  fireEvent.keyDown(tree, { key: "F2" });
  flush();
  expect(view.getByRole("textbox", { name: "Rename" })).toBeTruthy();
  tree.scrollTop = 1000;
  fireEvent.scroll(tree);
  flush();
  expect(view.getByRole("textbox", { name: "Rename" })).toBeTruthy();
});

it("requires a fresh Space press to confirm trash", async () => {
  const view = mount();
  const row = await view.findByRole("treeitem", { name: "index.ts" });
  fireEvent.contextMenu(row);
  flush();
  const remove = await screen.findByRole("menuitem", { name: "Delete" });
  remove.focus();
  fireEvent.keyDown(remove, { key: " ", code: "Space", repeat: false });
  flush();
  const confirm = screen.getByRole("menuitem", {
    name: "Click again to confirm",
  });
  expect(confirm).toBe(remove);
  fireEvent.keyDown(confirm, { key: " ", code: "Space", repeat: true });
  flush();
  expect(ipc.explorerDelete).not.toHaveBeenCalled();
  fireEvent.keyDown(confirm, { key: " ", code: "Space" });
  expect(ipc.explorerDelete).toHaveBeenCalledWith("root-id", [file]);
});

it("shows the same context menu order for search results as React", async () => {
  const view = mount();
  await view.findByRole("treeitem", { name: "index.ts" });
  ipc.fsSearch.mockResolvedValue({
    hits: [
      {
        path: file,
        rel: "index.ts",
        name: "index.ts",
        is_dir: false,
        score: 1,
      },
    ],
    cancelled: false,
    truncated: false,
  });
  fireEvent.click(view.getByRole("button", { name: "Search files" }));
  flush();
  const input = view.getByRole("textbox", { name: "Search files" });
  fireEvent.input(input, { target: { value: "index" } });
  flush();
  await waitFor(() => expect(ipc.fsSearch).toHaveBeenCalled());
  const hit = await view.findByTitle(file);
  fireEvent.contextMenu(hit);
  flush();
  const items = screen
    .getAllByRole("menuitem")
    .map((el) => el.textContent?.trim());
  expect(items).toEqual([
    "Open",
    "Reveal in File Manager",
    "Copy Path",
  ]);
});

it("shows the IPC rejection message, not [object Object], when the explorer fails to open", async () => {
  ipc.explorerOpen.mockRejectedValueOnce({
    code: "forbidden",
    message: "path outside space root",
  });
  const view = mount();
  expect(await view.findByText("path outside space root")).toBeTruthy();
  expect(view.queryByText("[object Object]")).toBeNull();
});


it("does not show a hover card on folder rows", async () => {
  const view = mount();
  const folderRow = await view.findByRole("treeitem", { name: "src" });
  fireEvent.pointerEnter(folderRow, { pointerType: "mouse" });
  await new Promise((resolve) => setTimeout(resolve, 400));
  flush();
  expect(screen.queryByRole("button", { name: "Open" })).toBeNull();
});

it("opens the context menu on right-click of a file row", async () => {
  const view = mount();
  const row = await view.findByRole("treeitem", { name: "index.ts" });
  fireEvent.contextMenu(row);
  flush();
  expect(await screen.findByRole("menuitem", { name: "Open" })).toBeTruthy();
});

const inner = `${folder}/app.ts`;
const srcTopics = {
  "explorer:src-id": {
    [folder]: { ...empty, children: [inner] },
    [inner]: node("app.ts", "file"),
  },
  "explorer:src-id:meta": { root: folder, expanded: [], preferences },
};
function follow(extra: Partial<Parameters<typeof FileExplorer>[0]> = {}) {
  const [path, setPath] = createSignal(root);
  setOthers({ "explorer:src-id": null, "explorer:src-id:meta": null });
  ipc.explorerOpen.mockImplementation(async (_space, opened) =>
    opened === root ? "root-id" : "src-id",
  );
  const view = mount({
    spaceRoot: root,
    get rootPath() {
      return path();
    },
    ...extra,
  });
  return {
    ...view,
    cd(next: string) {
      setPath(next);
      flush();
    },
  };
}
const srcOpened = () =>
  waitFor(() => expect(native.retainTopic).toHaveBeenCalledWith("explorer:src-id"));

it("keeps the old rows on screen until the terminal's folder has its own", async () => {
  const view = follow();
  await view.findByRole("treeitem", { name: "index.ts" });
  await new Promise(requestAnimationFrame);
  flush();
  view.cd(folder);
  await srcOpened();
  expect(view.getByRole("treeitem", { name: "index.ts" })).toBeTruthy();
  expect(view.getAllByRole("tree")).toHaveLength(1);
  setOthers(srcTopics);
  flush();
  await view.findByRole("treeitem", { name: "app.ts" });
  await waitFor(() => expect(view.queryByText("index.ts")).toBeNull());
  // Only the folder on screen stays subscribed.
  expect(native.releaseTopic).toHaveBeenCalledWith("explorer:root-id");
});

it("goes up to the Space folder and back, and follows the next cd", async () => {
  const view = follow();
  setOthers(srcTopics);
  await view.findByRole("treeitem", { name: "index.ts" });
  expect(view.queryByRole("button", { name: "Go to Space folder" })).toBeNull();
  view.cd(folder);
  await view.findByRole("treeitem", { name: "app.ts" });
  fireEvent.click(view.getByRole("button", { name: "Go to Space folder" }));
  flush();
  await view.findByRole("treeitem", { name: "index.ts" });
  fireEvent.click(view.getByRole("button", { name: "Go to terminal folder" }));
  flush();
  await view.findByRole("treeitem", { name: "app.ts" });
  view.cd(root);
  await view.findByRole("treeitem", { name: "index.ts" });
});

it("shows the Space folder when the terminal's folder cannot be opened", async () => {
  const view = follow();
  await view.findByRole("treeitem", { name: "index.ts" });
  await new Promise(requestAnimationFrame);
  flush();
  ipc.explorerOpen.mockImplementation(async (_space, opened) => {
    if (opened !== root) throw new Error("path escapes explorer root");
    return "root-id";
  });
  view.cd(folder);
  await view.findByRole("button", { name: "Go to terminal folder" });
  expect(view.getByRole("treeitem", { name: "index.ts" })).toBeTruthy();
  expect(view.queryByText(/escapes explorer root/)).toBeNull();
});

it("returns to the scroll position of a folder shown before", async () => {
  const paths = Array.from({ length: 100 }, (_, i) => `${root}/file-${i}.txt`);
  setNodes({
    ...Object.fromEntries(
      paths.map((path, i) => [path, node(`file-${i}.txt`, "file")]),
    ),
    [root]: { ...empty, children: paths },
  });
  const view = follow();
  setOthers(srcTopics);
  await view.findByRole("treeitem", { name: "file-0.txt" });
  await new Promise(requestAnimationFrame);
  flush();
  const tree = view.getByRole("tree");
  tree.scrollTop = 40 * 24;
  fireEvent.scroll(tree);
  flush();
  view.cd(folder);
  await view.findByRole("treeitem", { name: "app.ts" });
  view.cd(root);
  await view.findByRole("treeitem", { name: "file-40.txt" });
  expect(view.getByRole("tree").scrollTop).toBe(40 * 24);
});

it("keeps an open search across a cd without taking the focus", async () => {
  const outside = document.body.appendChild(document.createElement("input"));
  const view = follow();
  setOthers(srcTopics);
  await view.findByRole("treeitem", { name: "index.ts" });
  fireEvent.click(view.getByRole("button", { name: "Search files" }));
  flush();
  outside.focus();
  view.cd(folder);
  await view.findByRole("treeitem", { name: "app.ts" });
  expect(view.getByRole("textbox", { name: "Search files" })).toBeTruthy();
  expect(document.activeElement).toBe(outside);
  outside.remove();
});

const settle = async () => {
  await new Promise(requestAnimationFrame);
  await new Promise(requestAnimationFrame);
  flush();
};
/** Shows the folder, leaves it, and comes back while the host stays silent. */
async function comeBack(
  leave: (view: ReturnType<typeof mount>) => void = () => {},
  extra: Partial<Parameters<typeof FileExplorer>[0]> = {},
) {
  const first = mount();
  await first.findByRole("treeitem", { name: "index.ts" });
  await settle();
  leave(first);
  flush();
  first.unmount();
  flush();
  vi.clearAllMocks();
  let answer: (id: string) => void = () => {};
  ipc.explorerOpen.mockReturnValue(
    new Promise<string>((resolve) => {
      answer = resolve;
    }),
  );
  const view = mount(extra);
  return {
    ...view,
    async answer(id = "root-id") {
      answer(id);
      await waitFor(() =>
        expect(native.retainTopic).toHaveBeenCalledWith(`explorer:${id}`),
      );
      flush();
    },
  };
}
const list = () => screen.getByRole("tree", { hidden: true });

it("shows the last tree of a folder at once and hands over without a jump", async () => {
  const paths = Array.from({ length: 100 }, (_, i) => `${root}/file-${i}.txt`);
  setNodes({
    ...Object.fromEntries(
      paths.map((path, i) => [path, node(`file-${i}.txt`, "file")]),
    ),
    [root]: { ...empty, children: [...paths, file] },
    [file]: node("index.ts", "file"),
  });
  const first = mount();
  await first.findByRole("treeitem", { name: "file-0.txt" });
  await settle();
  const before = first.getByRole("tree");
  before.scrollTop = 40 * 24;
  fireEvent.scroll(before);
  flush();
  fireEvent.click(first.getByRole("treeitem", { name: "file-41.txt" }));
  flush();
  first.unmount();
  let answer: (id: string) => void = () => {};
  ipc.explorerOpen.mockReturnValue(
    new Promise<string>((resolve) => {
      answer = resolve;
    }),
  );
  const pending = { "explorer:again": null, "explorer:again:meta": null };
  setOthers(pending);
  const view = mount();
  await settle();
  const row = view.getByText("file-41.txt").closest("button");
  expect(row?.getAttribute("aria-selected")).toBe("true");
  expect(list().scrollTop).toBe(40 * 24);
  expect(list().hasAttribute("inert")).toBe(true);
  // Half an answer is not enough.
  answer("again");
  await settle();
  setOthers({ ...pending, "explorer:again:meta": meta() });
  flush();
  expect(view.getByText("file-41.txt").closest("button")).toBe(row);
  expect(list().hasAttribute("inert")).toBe(true);
  setOthers({ "explorer:again:meta": meta(), "explorer:again": nodes() });
  await settle();
  expect(list().hasAttribute("inert")).toBe(false);
  expect(view.getByText("file-41.txt").closest("button")).toBe(row);
  expect(row?.getAttribute("aria-selected")).toBe("true");
  expect(list().scrollTop).toBe(40 * 24);
  expect(ipc.explorerOpen).toHaveBeenCalledTimes(2);
});

it("waits for the files of open folders before the live tree takes over", async () => {
  const nested = `${folder}/readme.md`;
  setMeta({ root, expanded: [folder], preferences, repository: false });
  setNodes({
    ...nodes(),
    [folder]: node("src", "dir", { children: [nested] }),
    [nested]: node("readme.md", "file"),
  });
  flush();
  const full = nodes();
  const view = await comeBack();
  expect(view.getByText("readme.md")).toBeTruthy();
  setNodes({ ...full, [folder]: node("src", "dir") });
  await view.answer();
  expect(view.getByText("readme.md")).toBeTruthy();
  expect(view.queryByText("Loading…")).toBeNull();
  setNodes(full);
  flush();
  expect(view.getByText("readme.md")).toBeTruthy();
  expect(list().hasAttribute("inert")).toBe(false);
});

it("takes no action on the held tree", async () => {
  const view = await comeBack(undefined, { onPathRenamed: vi.fn() });
  const row = view.getByText("index.ts").closest("button")!;
  expect(view.handle()).toBeUndefined();
  fireEvent.click(row);
  fireEvent.dblClick(row);
  fireEvent.contextMenu(row);
  fireEvent.click(view.getByText("src").closest("button")!);
  for (const key of ["End", "Enter", "F2"])
    fireEvent.keyDown(list(), { key });
  fireEvent.keyDown(list(), { key: "v", ctrlKey: true });
  flush();
  expect(view.open).not.toHaveBeenCalled();
  expect(screen.queryByRole("menuitem")).toBeNull();
  expect(view.queryByRole("textbox")).toBeNull();
  expect(ipc.explorerSetExpanded).not.toHaveBeenCalled();
  expect(ipc.explorerPaste).not.toHaveBeenCalled();
  expect(native.listen).not.toHaveBeenCalled();
  await view.answer();
  expect(view.handle()).toBeDefined();
  fireEvent.click(view.getByText("index.ts").closest("button")!);
  expect(view.open).toHaveBeenCalledWith(file);
});

it("never shows the held tree under another Space, session or hidden-files setting", async () => {
  const other = await comeBack(undefined, { spaceId: "other" });
  expect(other.queryByText("index.ts")).toBeNull();
  other.unmount();
  const later = await comeBack(() => setSession("next"));
  expect(later.queryByText("index.ts")).toBeNull();
  later.unmount();
  setSession("session");
  flush();
  ipc.explorerOpen.mockResolvedValue("root-id");
  const settings = await comeBack(undefined, {
    preferences: { showHidden: true, gitDecorations: true },
  });
  expect(settings.queryByText("index.ts")).toBeNull();
});

it("forgets the tree when the Space is deleted or its access ended", async () => {
  // The explorer unmounts after the Space left the list.
  const gone = await comeBack(() => keepExplorerSpaces(new Set(["other"])));
  expect(gone.queryByText("index.ts")).toBeNull();
  gone.unmount();
  keepExplorerSpaces(new Set(["space", "other"]));
  ipc.explorerOpen.mockResolvedValue("root-id");
  const view = await comeBack();
  expect(view.getByText("index.ts")).toBeTruthy();
  view.unmount();
  keepExplorerSpaces(new Set(["other"]));
  keepExplorerSpaces(new Set(["space", "other"]));
  const again = mount();
  expect(again.queryByText("index.ts")).toBeNull();
});

it("replaces the held tree by the host's refusal, for good", async () => {
  const first = mount();
  await first.findByRole("treeitem", { name: "index.ts" });
  await settle();
  first.unmount();
  ipc.explorerOpen.mockRejectedValueOnce(new Error("access ended"));
  const view = mount();
  expect(view.getByText("index.ts")).toBeTruthy();
  await view.findByText("access ended");
  expect(view.queryByText("index.ts")).toBeNull();
  view.unmount();
  ipc.explorerOpen.mockReturnValue(new Promise(() => {}));
  expect(mount().queryByText("index.ts")).toBeNull();
});

it("says Loading only after half a second", async () => {
  vi.useFakeTimers();
  ipc.explorerOpen.mockReturnValue(new Promise(() => {}));
  const view = mount();
  vi.advanceTimersByTime(499);
  flush();
  expect(view.queryByText("Loading…")).toBeNull();
  vi.advanceTimersByTime(1);
  flush();
  expect(view.getByText("Loading…")).toBeTruthy();
});

it("tells that the shown folder has become a repository, once", async () => {
  const onRepository = vi.fn();
  const view = mount({ onRepository });
  await view.findByRole("treeitem", { name: "src" });
  expect(onRepository).not.toHaveBeenCalled();
  setMeta({ root, expanded: [], preferences, repository: true });
  flush();
  expect(onRepository).toHaveBeenCalledTimes(1);
  setMeta({ root, expanded: [folder], preferences, repository: true });
  flush();
  expect(onRepository).toHaveBeenCalledTimes(1);
});

it("opens a file on a double click and never starts a rename", async () => {
  const onOpenFile = vi.fn();
  const view = mount({ onOpenFile });
  const row = await view.findByRole("treeitem", { name: "index.ts" });
  const button = row.matches("button") ? row : row.querySelector("button")!;
  fireEvent.click(button);
  fireEvent.click(button);
  fireEvent.dblClick(button);
  flush();
  expect(onOpenFile).toHaveBeenCalledWith(file);
  expect(view.queryByRole("textbox", { name: "Rename" })).toBeNull();
});
