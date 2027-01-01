// Rows 205-206: remote SpaceSwitcher keeps create/rename/reorder, hides
// delete + "New tab", and scopes reorder/creation to the granted spaces.
import { commands, type SpaceMeta_Serialize } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { SpaceSwitcher } from "@/features/spaces/SpaceSwitcher";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const picker = vi.hoisted(() => ({ pickRemoteFolder: vi.fn() }));
vi.mock("@/features/web-remote/folderPickerStore", () => picker);

vi.mock("@/core/commands", () => ({
  commands: { workspaceCommand: vi.fn().mockResolvedValue(null) },
}));
// Topics the list holds, and what the host answered for each.
const host = vi.hoisted(() => ({
  held: [] as string[],
  read: (_topic: string): unknown => undefined,
}));
vi.mock("@/core/state", async () => {
  const { onCleanup } = await import("solid-js");
  return {
    useTopic(topic: string) {
      host.held.push(topic);
      onCleanup(() => host.held.splice(host.held.indexOf(topic), 1));
      return {
        get value() {
          return host.read(topic);
        },
      };
    },
  };
});
vi.mock("@/ui/toast", () => ({
  toast: { error: vi.fn() },
}));

function space(id: string, name: string): SpaceMeta_Serialize {
  return {
    id,
    name,
    root: "/work",
    env: { kind: "local" },
    createdAt: null,
    updatedAt: null,
  };
}

const sample = [space("a", "First"), space("b", "Second")];

function publishRemote() {
  setRemoteContext({
    session: { id: "s1", label: "remote-1" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
}

beforeEach(() => {
  picker.pickRemoteFolder.mockResolvedValue("/picked");
});

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  host.read = () => undefined;
  vi.clearAllMocks();
  picker.pickRemoteFolder.mockReset();
  sessionStorage.clear();
});

it("remote: creating a space creates Space N without folder picker", async () => {
  publishRemote();
  const onOpenChange = vi.fn();
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={onOpenChange}
      spaces={sample}
      activeId="a"
      onClose={vi.fn()}
      root="/work"
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  fireEvent.click(dialog.getByRole("button", { name: "New space" }));
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
      kind: "createSpace",
      name: "Space 3",
      root: "/work",
      env: { kind: "local" },
    }),
  );
});

it("remote: creating a space uses active root when root prop is outside root", async () => {
  publishRemote();
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={sample}
      activeId="a"
      onClose={vi.fn()}
      root="/home"
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  fireEvent.click(dialog.getByRole("button", { name: "New space" }));
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
      kind: "createSpace",
      name: "Space 3",
      root: "/home",
      env: { kind: "local" },
    }),
  );
});

it("remote: create, rename, reorder and delete stay available; New tab is available", async () => {
  publishRemote();
  const [spaces, setSpaces] = createSignal(sample);
  const onClose = vi.fn();
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={spaces()}
      activeId="a"
      onClose={onClose}
      root="/work"
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));

  expect(dialog.queryAllByLabelText("Delete space").length).toBeGreaterThan(0);
  expect(dialog.queryAllByLabelText("New tab").length).toBeGreaterThan(0);

  fireEvent.click(dialog.getByRole("button", { name: "New space" }));
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
      kind: "createSpace",
      name: "Space 3",
      root: "/work",
      env: { kind: "local" },
    }),
  );

  fireEvent.click(dialog.getAllByLabelText("Rename space")[0]);
  flush();
  const input = dialog.getByRole("textbox", {
    name: "Rename space",
  }) as HTMLInputElement;
  input.value = "Renamed";
  fireEvent.keyDown(input, { key: "Enter" });
  flush();
  expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
    kind: "renameSpace",
    spaceId: "a",
    name: "Renamed",
  });
  setSpaces([space("a", "Renamed"), sample[1]]);
  flush();
  expect(onClose).not.toHaveBeenCalled();
});

it("remote: reorder sends every granted id (there is no remote moveTab)", async () => {
  publishRemote();
  const [spaces, setSpaces] = createSignal(sample);
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={spaces()}
      activeId="a"
      onClose={vi.fn()}
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  const source = dialog.getByRole("button", { name: "First" });
  const target = dialog.getByRole("button", { name: "Second" });
  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: () => target,
  });
  try {
    vi.spyOn(
      target.closest("[data-drop]") as HTMLElement,
      "getBoundingClientRect",
    ).mockReturnValue(new DOMRect(0, 30, 200, 30));
    fireEvent.pointerDown(source, {
      pointerId: 1,
      button: 0,
      clientX: 20,
      clientY: 15,
    });
    fireEvent.pointerMove(source, { pointerId: 1, clientX: 20, clientY: 57 });
    fireEvent.pointerUp(source, { pointerId: 1 });
    flush();
  } finally {
    Reflect.deleteProperty(document, "elementFromPoint");
  }
  expect(commands.workspaceCommand).toHaveBeenCalledExactlyOnceWith({
    kind: "reorderSpaces",
    orderedIds: ["b", "a"],
  });
  setSpaces([sample[1], sample[0]]);
  flush();
});

it("remote: change folder failure shows toast", async () => {
  publishRemote();
  const { toast } = await import("@/ui/toast");
  picker.pickRemoteFolder.mockResolvedValueOnce("/outside");
  vi.mocked(commands.workspaceCommand).mockRejectedValueOnce(new Error("denied"));
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={sample}
      activeId="a"
      onClose={vi.fn()}
      root="/work"
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  fireEvent.click(dialog.getAllByLabelText("Change workspace folder")[0]);
  await vi.waitFor(() => expect(toast.error).toHaveBeenCalled());
  expect(commands.workspaceCommand).toHaveBeenCalledWith({
    kind: "setSpaceRoot",
    spaceId: "a",
    root: "/outside",
  });
});

it("remote: a created space switches without reloading", async () => {
  publishRemote();
  // The host shows the new space to this page itself.
  vi.mocked(commands.workspaceCommand).mockResolvedValueOnce({
    spaceId: "c",
  } as never);
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={sample}
      activeId="a"
      onClose={vi.fn()}
      root="/work"
    />
  ));
  flush();
  const dialog = within(
    await screen.findByRole("dialog", { name: "Spaces" }),
  );
  fireEvent.click(dialog.getByRole("button", { name: "New space" }));
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenCalledOnce(),
  );
  expect(commands.workspaceCommand).toHaveBeenCalledWith({
    kind: "createSpace",
    name: "Space 3",
    root: "/work",
    env: { kind: "local" },
  });
  const { toast } = await import("@/ui/toast");
  expect(toast.error).not.toHaveBeenCalled();
});

it("remote: change folder success sends setSpaceRoot and renames Space N", async () => {
  publishRemote();
  const renamed = [space("a", "Space 1")];
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={renamed}
      activeId="a"
      onClose={vi.fn()}
      root="/work"
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  fireEvent.click(dialog.getAllByLabelText("Change workspace folder")[0]);
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenNthCalledWith(1, {
      kind: "setSpaceRoot",
      spaceId: "a",
      root: "/picked",
    }),
  );
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenNthCalledWith(2, {
      kind: "renameSpace",
      spaceId: "a",
      name: "picked",
    }),
  );
});

it("remote: change folder keeps name for custom space name", async () => {
  publishRemote();
  render(() => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={sample}
      activeId="a"
      onClose={vi.fn()}
      root="/work"
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  fireEvent.click(dialog.getAllByLabelText("Change workspace folder")[0]);
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenCalledWith({
      kind: "setSpaceRoot",
      spaceId: "a",
      root: "/picked",
    }),
  );
  await new Promise((r) => setTimeout(r, 20));
  expect(commands.workspaceCommand).toHaveBeenCalledTimes(1);
});

const terminal = (id: number, title: string) => ({
  id,
  kind: "terminal",
  title,
  cwd: null,
  activeLeafId: id,
  tree: { kind: "leaf", id, cwd: null },
});
/** Three Spaces, "a" active; answers for "b" and "c" arrive later. */
async function openList(spaces = [...sample, space("c", "Third")]) {
  publishRemote();
  const [views, setViews] = createSignal<Record<string, unknown>>({});
  const [list, setList] = createSignal(spaces);
  const [open, setOpen] = createSignal(true);
  const onClose = vi.fn();
  host.read = (topic) => views()[topic];
  render(() => (
    <SpaceSwitcher
      open={open()}
      onOpenChange={setOpen}
      spaces={list()}
      windowLabel="main"
      activeId="a"
      activeView={{ tabs: [terminal(1, "one")], activeTabId: 1 } as never}
      onClose={onClose}
      root="/work"
    />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  const row = (id: string) =>
    document.querySelector<HTMLElement>(`.group[data-space-id="${id}"]`)!;
  const answer = (value: Record<string, unknown>) => {
    setViews(value);
    flush();
  };
  const expand = (id: string) => {
    fireEvent.click(within(row(id)).getByRole("button", { name: "Expand" }));
    flush();
  };
  return { dialog, row, answer, expand, setList, setOpen, onClose };
}

it("remote: every Space shows its own tabs and count, live", async () => {
  const { dialog, row, answer, expand, setOpen } = await openList();
  expect([...host.held].sort()).toEqual(["space:a", "space:b", "space:c"]);
  expand("b");
  expect(dialog.queryByText("No tabs")).toBeNull();
  expect(dialog.getByText("Loading tabs…")).toBeTruthy();
  expect(row("b").textContent).not.toContain("0");

  answer({
    "space:b": { tabs: [terminal(2, "two"), terminal(3, "three")] },
    "space:c": { tabs: [] },
  });
  expect(within(row("b")).getByText("2")).toBeTruthy();
  expect(within(row("c")).getByText("0")).toBeTruthy();
  expect(dialog.getByText("three")).toBeTruthy();
  expect(dialog.queryByText("Loading tabs…")).toBeNull();
  expand("c");
  expect(dialog.getByText("No tabs")).toBeTruthy();

  answer({ "space:b": { tabs: [terminal(3, "three")] }, "space:c": { tabs: [] } });
  expect(within(row("b")).getByText("1")).toBeTruthy();
  expect(dialog.queryByText("two")).toBeNull();

  setOpen(false);
  flush();
  expect(host.held).toEqual([]);
});

it("remote: a tab of an inactive Space opens that Space, then the tab", async () => {
  const { dialog, answer, expand } = await openList();
  answer({ "space:b": { tabs: [terminal(2, "two"), terminal(3, "three")] } });
  expand("b");
  const tab = dialog.getByText("three").closest("button")!;
  // A press without a drag opens the tab.
  fireEvent.pointerDown(tab, {
    pointerId: 1,
    button: 0,
    clientX: 20,
    clientY: 15,
  });
  fireEvent.pointerUp(tab, { pointerId: 1 });
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenCalledTimes(2),
  );
  expect(vi.mocked(commands.workspaceCommand).mock.calls).toEqual([
    [{ kind: "switchSpace", spaceId: "b" }],
    [{ kind: "focusTab", tabId: 3 }],
  ]);
});

it("remote: dragging a tab into another Space sends moveTab", async () => {
  const { dialog, row, answer, expand } = await openList();
  answer({
    "space:b": { tabs: [terminal(2, "two")] },
    "space:c": { tabs: [] },
  });
  expand("b");
  const source = dialog.getByText("two").closest("button")!;
  const target = row("c");
  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: () => target,
  });
  try {
    vi.spyOn(target, "getBoundingClientRect").mockReturnValue(
      new DOMRect(0, 30, 200, 30),
    );
    fireEvent.pointerDown(source, {
      pointerId: 1,
      button: 0,
      clientX: 20,
      clientY: 15,
    });
    fireEvent.pointerMove(source, { pointerId: 1, clientX: 20, clientY: 57 });
    fireEvent.pointerUp(source, { pointerId: 1 });
    flush();
  } finally {
    Reflect.deleteProperty(document, "elementFromPoint");
  }
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenCalledExactlyOnceWith({
      kind: "moveTab",
      tabId: 2,
      targetSpaceId: "c",
    }),
  );
});

it("remote: dragging a tab next to a tab sends placeTab", async () => {
  const { dialog, answer, expand } = await openList();
  answer({
    "space:b": { tabs: [terminal(2, "two"), terminal(3, "three")] },
    "space:c": { tabs: [] },
  });
  expand("b");
  const source = dialog.getByText("two").closest("button")!;
  const target = dialog
    .getByText("three")
    .closest<HTMLElement>("[data-drop='tab']")!;
  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: () => target,
  });
  try {
    vi.spyOn(target, "getBoundingClientRect").mockReturnValue(
      new DOMRect(0, 30, 200, 30),
    );
    fireEvent.pointerDown(source, {
      pointerId: 1,
      button: 0,
      clientX: 20,
      clientY: 15,
    });
    fireEvent.pointerMove(source, { pointerId: 1, clientX: 20, clientY: 57 });
    fireEvent.pointerUp(source, { pointerId: 1 });
    flush();
  } finally {
    Reflect.deleteProperty(document, "elementFromPoint");
  }
  await vi.waitFor(() =>
    expect(commands.workspaceCommand).toHaveBeenCalledExactlyOnceWith({
      kind: "placeTab",
      tabId: 2,
      targetTabId: 3,
      edge: "after",
    }),
  );
});

it("remote: closing a tab of an inactive Space names that tab", async () => {
  const { dialog, answer, expand, onClose } = await openList();
  answer({ "space:b": { tabs: [terminal(2, "two"), terminal(3, "three")] } });
  expand("b");
  const tab = dialog.getByText("three").closest<HTMLElement>("[data-tab-id]")!;
  fireEvent.click(within(tab).getByRole("button", { name: "Close tab" }));
  expect(onClose).toHaveBeenCalledExactlyOnceWith({ kind: "tab", tabId: 3 });
});

it("remote: a Space shown elsewhere keeps its text, a lost one just goes", async () => {
  const elsewhere = { ...space("b", "Second"), view: "space-b" };
  const { dialog, row, answer, expand, setList } = await openList([
    space("a", "First"),
    elsewhere,
    space("c", "Third"),
  ]);
  answer({ "space:b": { tabs: [terminal(2, "two")] }, "space:c": { tabs: [] } });
  expand("b");
  expect(dialog.getByText("Opened in a focus window")).toBeTruthy();
  expect(dialog.queryByText("two")).toBeNull();
  answer({ "space:b": { tabs: [terminal(2, "two")] }, "space:c": null });
  setList([space("a", "First"), elsewhere]);
  flush();
  expect(row("c")).toBeNull();
  expect([...host.held].sort()).toEqual(["space:a", "space:b"]);
});

it("remote: Open folder as space names it after the folder, with a number for a second one", async () => {
  publishRemote();
  const [spaces, setSpaces] = createSignal(sample);
  const view = () => (
    <SpaceSwitcher
      open
      onOpenChange={vi.fn()}
      spaces={spaces()}
      activeId="a"
      onClose={vi.fn()}
      root="/work"
    />
  );
  render(view);
  flush();
  const pick = async (name: string) => {
    const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
    fireEvent.click(dialog.getByRole("button", { name: /Open folder as space/ }));
    await vi.waitFor(() =>
      expect(commands.workspaceCommand).toHaveBeenLastCalledWith({
        kind: "createSpace",
        name,
        root: "/picked",
        env: { kind: "local" },
      }),
    );
  };
  await pick("picked");
  setSpaces([...sample, space("c", "picked")]);
  flush();
  await pick("picked 2");
});

it("touch: each Space has one menu, with Delete apart from the rest", async () => {
  publishRemote();
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(pointer: coarse)",
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
  const onClose = vi.fn();
  const onOpenChange = vi.fn();
  try {
    render(() => (
      <SpaceSwitcher
        open
        onOpenChange={onOpenChange}
        spaces={sample}
        activeId="a"
        onClose={onClose}
        root="/work"
      />
    ));
    flush();
    const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
    expect(dialog.queryByLabelText("Delete space")).toBeNull();
    fireEvent.click(dialog.getByRole("button", { name: "Actions for Second" }));
    flush();
    const remove = await screen.findByRole("menuitem", { name: "Delete space" });
    expect(remove.previousElementSibling?.getAttribute("data-slot")).toBe(
      "menu-separator",
    );
    fireEvent.pointerDown(remove);
    expect(onOpenChange).not.toHaveBeenCalled();
    fireEvent.click(remove);
    expect(onClose).toHaveBeenCalledWith({ kind: "space", spaceId: "b" });
  } finally {
    vi.unstubAllGlobals();
  }
});
