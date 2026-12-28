// @vitest-environment jsdom

import { createExplorerDrag } from "@/features/explorer/drag";
import { createTerminalFileDrop } from "@/features/terminal/terminalFileDrop";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { reply } from "./fixtures";

const api = vi.hoisted(() => ({
  fsReadBinary: vi.fn(), coordinatorChat: vi.fn(), listen: vi.fn(), paste: vi.fn(), native: false, remote: false,
}));
const [token, connect] = createSignal("connected");
vi.mock("@/core/bindings", () => ({ commands: api }));
vi.mock("@/core/commands", () => ({ commands: { ptySessionShell: async () => "bash" } }));
vi.mock("@/core/state", () => ({ useTopic: () => ({}), useStateStreamToken: () => token }));
vi.mock("@/core/remoteWorkspace", async importOriginal => ({
  ...await importOriginal<typeof import("@/core/remoteWorkspace")>(),
  isRemoteWorkspace: () => api.remote,
}));
vi.mock("@tauri-apps/api/core", async importOriginal => ({
  ...await importOriginal<typeof import("@tauri-apps/api/core")>(),
  isTauri: () => api.native,
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: api.listen }),
}));
vi.mock("@/features/terminal/ghostty/ghosttySession", () => ({
  ghosttyPtyIdForLeaf: () => 1, pasteIntoGhosttySession: api.paste,
}));

const point = vi.fn();
const hint = () => screen.queryByText("Drop file path here");
const disposers: (() => void)[] = [];
beforeEach(() => {
  connect("connected");
  api.native = api.remote = false;
  api.coordinatorChat.mockResolvedValue(reply());
  api.listen.mockResolvedValue(vi.fn());
  Object.defineProperty(document, "elementFromPoint", { configurable: true, value: point });
});
afterEach(() => {
  cleanup();
  for (const dispose of disposers.splice(0)) dispose();
  Reflect.deleteProperty(document, "elementFromPoint");
  localStorage.clear();
  sessionStorage.clear();
  vi.resetAllMocks();
});
function mount() {
  return render(() => <CoordinatorChat spaceId="drop" activationEpoch={4} />);
}
async function editor(value = "") {
  mount();
  const field = await screen.findByRole<HTMLTextAreaElement>("textbox");
  point.mockReturnValue(field);
  fireEvent.input(field, { target: { value } });
  flush();
  return field;
}
function drag(paths: string[]) {
  const tree = document.createElement("div");
  const row = tree.appendChild(document.createElement("div"));
  row.dataset.fsPath = paths[0];
  const explorer = createRoot(dispose => {
    disposers.push(dispose);
    return createExplorerDrag({
      enabled: () => true, viewport: () => tree, selected: () => paths, target: () => "/",
      label: p => p, parent: () => "/", pathDropTarget: () => undefined,
      onInternalDrop: vi.fn(), onExternalDrop: vi.fn(), onError: vi.fn(),
    });
  });
  row.onpointerdown = e => explorer.pointerDown(e);
  const pos = { pointerId: 4, clientX: 20, clientY: 20 };
  fireEvent.pointerDown(row, { pointerId: 4, button: 0, clientX: 0, clientY: 0 });
  fireEvent.pointerMove(window, pos);
  flush();
  return () => {
    fireEvent.pointerUp(window, pos);
    flush();
  };
}
function noSend() {
  expect(api.coordinatorChat.mock.calls.some(([request]) => request.action.kind === "sendMessage")).toBe(false);
}

it.each([false, true])("routes selected explorer files and folders at the caret (remote=%s)", async remote => {
  api.remote = remote;
  const input = await editor("Checkhere");
  input.setSelectionRange(5, 5);
  input.blur();
  point.mockReturnValue(screen.getByText("Send"));
  const release = drag(["/space/folder", "/space/Alice's plan.md"]);
  expect(hint()).toBeTruthy();
  release();
  expect(hint()).toBeNull();
  const text = "Check /space/folder '/space/Alice'\\''s plan.md' here";
  expect(input.value).toBe(text);
  expect(input.selectionStart).toBe(text.indexOf("here"));
  expect(input.selectionEnd).toBe(input.selectionStart);
  expect(document.activeElement).toBe(input);
  const key = 'tyller.coordinator.draft:["drop",4]';
  expect((remote ? sessionStorage : localStorage).getItem(key)).toBe(text);
  expect((remote ? localStorage : sessionStorage).getItem(key)).toBeNull();
  noSend();
});

it("replaces selection without extra spaces and does not send an overlong draft", async () => {
  const input = await editor("use this now");
  input.setSelectionRange(4, 8);
  drag(["/folder"])();
  expect(input.value).toBe("use /folder now");
  // The caret waits after the space, ready for the next word.
  expect(input.selectionStart).toBe(12);
  fireEvent.input(input, { target: { value: "a".repeat(32767) } });
  flush();
  drag(["/file"])();
  expect(screen.getByText("Message exceeds 32 KiB.")).toBeTruthy();
  fireEvent.keyDown(input, { key: "Enter" });
  noSend();
});

it("routes one native drop to the composer only and ignores the rest of the chat", async () => {
  api.native = true;
  const input = await editor();
  createRoot(dispose => { disposers.push(dispose); createTerminalFileDrop(); });
  flush();
  expect(api.listen).toHaveBeenCalledOnce();
  const send = (type: string) => {
    api.listen.mock.calls[0][0]({ payload: { type, paths: ["/outside/new folder"], position: { x: 20, y: 10 } } });
    flush();
  };
  send("over");
  expect(hint()).toBeTruthy();
  send("drop");
  expect(input.value).toBe("'/outside/new folder' ");
  point.mockReturnValue(screen.getByRole("log"));
  send("drop");
  expect(input.value).toBe("'/outside/new folder' ");
  expect(api.paste).not.toHaveBeenCalled();
  noSend();
});

it("disables a drag in flight on disconnect", async () => {
  const field = await editor("keep");
  const release = drag(["/a"]);
  connect("");
  flush();
  expect(hint()).toBeNull();
  release();
  expect(field.value).toBe("keep");
  noSend();
});

it("does not accept a path on a read-only chat", async () => {
  api.coordinatorChat.mockResolvedValue(reply({ readOnly: true }));
  mount();
  await screen.findByRole("log");
  point.mockReturnValue(document.querySelector(".coordinator-composer"));
  const release = drag(["/a"]);
  expect(hint()).toBeNull();
  release();
  expect(screen.queryByRole("textbox")).toBeNull();
  noSend();
});

it("blocks visitor file navigation without fabricating a host path or uploading", async () => {
  api.remote = true;
  const input = await editor("keep");
  for (const element of [input, screen.getByRole("log")]) {
    const transfer = { types: ["Files"], files: [new File(["data"], "local.txt")] };
    expect(fireEvent.dragOver(element, { dataTransfer: transfer })).toBe(false);
    expect(fireEvent.drop(element, { dataTransfer: transfer })).toBe(false);
  }
  expect(input.value).toBe("keep");
  expect(hint()).toBeNull();
  noSend();
});

it("reads a native image only on Add image and keeps Explorer paths as text", async () => {
  api.native = true;
  api.fsReadBinary.mockResolvedValue({ kind: "toolarge" });
  const input = await editor("keep");
  point.mockReturnValue(screen.getByRole("button", { name: "Add image" }));
  const paths = ["/fixture/chart.png"];
  const native = (type: string) => {
    api.listen.mock.calls[0][0]({ payload: { type, paths, position: { x: 20, y: 10 } } });
    flush();
  };
  native("enter");
  expect(screen.getByText("Drop image here")).toBeTruthy();
  native("drop");
  await screen.findByText("Image is too large.");
  expect(input.value).toBe("keep");
  expect(api.fsReadBinary).toHaveBeenCalledWith(paths[0], { kind: "local" });
  drag(paths)();
  expect(input.value).toContain(paths[0]);
  expect(api.fsReadBinary).toHaveBeenCalledOnce();
});
