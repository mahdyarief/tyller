// §9.3: the remote picker navigates, Up is disabled at the root, Use resolves.
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flush } from "solid-js";

const api = vi.hoisted(() => ({ fsListDirsScoped: vi.fn() }));
vi.mock("@/web/remoteApi", () => api);

import { BrowserFolderPicker } from "../BrowserFolderPicker";
import {
  folderPickerRequest,
  pickRemoteFolder,
  settleFolderPicker,
} from "../folderPickerStore";
import { workspacePickFolder } from "../nativeAdmin";

const root = {
  path: "/space/root",
  parent: null,
  dirs: [
    { name: "src", path: "/space/root/src" },
    { name: "docs", path: "/space/root/docs" },
  ],
};
const nested = {
  path: "/space/root/src",
  parent: "/space/root",
  dirs: [],
};

beforeEach(() => {
  settleFolderPicker(null);
  api.fsListDirsScoped.mockReset();
});

afterEach(cleanup);

async function openPicker() {
  api.fsListDirsScoped.mockResolvedValueOnce(root);
  const promise = pickRemoteFolder("s1");
  render(() => <BrowserFolderPicker />);
  flush();
  return { promise };
}

it("navigates into a folder, shows .. below root, and resolves the path", async () => {
  const { promise } = await openPicker();
  expect(api.fsListDirsScoped).toHaveBeenCalledWith("s1", undefined);
  await screen.findByRole("button", { name: "src" });
  expect(screen.queryByRole("button", { name: "Parent folder" })).toBeNull();
  expect(screen.getByText("Open Folder")).toBeTruthy();
  expect(screen.getByText(/Pick a folder on the machine Tyller runs on/)).toBeTruthy();

  api.fsListDirsScoped.mockResolvedValueOnce(nested);
  fireEvent.click(await screen.findByRole("button", { name: "src" }));
  flush();
  expect(api.fsListDirsScoped).toHaveBeenLastCalledWith("s1", "/space/root/src");
  await screen.findByRole("button", { name: "Parent folder" });

  fireEvent.click(screen.getByRole("button", { name: "Open" }));
  flush();
  await expect(promise).resolves.toBe("/space/root/src");
  expect(folderPickerRequest()).toBeNull();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it(".. is hidden at the root and Cancel resolves null", async () => {
  const { promise } = await openPicker();
  await screen.findByRole("button", { name: "src" });
  expect(screen.queryByRole("button", { name: "Parent folder" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  flush();
  await expect(promise).resolves.toBeNull();
});

it("Escape closes the picker with null", async () => {
  const { promise } = await openPicker();
  fireEvent.keyDown(window, { key: "Escape" });
  flush();
  await expect(promise).resolves.toBeNull();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("surfaces a listing error and retries the same path", async () => {
  api.fsListDirsScoped.mockRejectedValueOnce(new Error("outside the space"));
  pickRemoteFolder("s1");
  render(() => <BrowserFolderPicker />);
  flush();
  expect(await screen.findByText("outside the space")).toBeTruthy();
  api.fsListDirsScoped.mockResolvedValueOnce(root);
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  flush();
  await screen.findByRole("button", { name: "src" });
  expect(api.fsListDirsScoped).toHaveBeenLastCalledWith("s1", undefined);
});

it("typed path can be navigated with Go", async () => {
  await openPicker();
  await screen.findByRole("button", { name: "src" });
  api.fsListDirsScoped.mockResolvedValueOnce(nested);
  const input = screen.getByRole("textbox", { name: "Folder path" }) as HTMLInputElement;
  fireEvent.input(input, { target: { value: "/space/root/src" } });
  flush();
  fireEvent.click(screen.getByRole("button", { name: "Go" }));
  flush();
  expect(api.fsListDirsScoped).toHaveBeenLastCalledWith("s1", "/space/root/src");
  await screen.findByRole("button", { name: "Parent folder" });
});

it("a stale listing does not overwrite the newer one", async () => {
  let resolveFirst!: (v: typeof root) => void;
  const first = new Promise<typeof root>((res) => {
    resolveFirst = res;
  });
  api.fsListDirsScoped.mockReturnValueOnce(first);
  api.fsListDirsScoped.mockResolvedValueOnce(nested);
  const promise = pickRemoteFolder("s1");
  render(() => <BrowserFolderPicker />);
  flush();
  const input = screen.getByRole("textbox", { name: "Folder path" }) as HTMLInputElement;
  fireEvent.input(input, { target: { value: "/space/root/src" } });
  flush();
  fireEvent.click(screen.getByRole("button", { name: "Go" }));
  flush();
  await screen.findByRole("button", { name: "Parent folder" });
  resolveFirst(root);
  flush();
  await new Promise((r) => setTimeout(r, 0));
  flush();
  expect(screen.getAllByText("/space/root/src").length).toBeGreaterThan(0);
  fireEvent.click(screen.getByRole("button", { name: "Open" }));
  flush();
  await expect(promise).resolves.toBe("/space/root/src");
});

it("the native picker calls workspace_pick_folder with the default path", async () => {
  const invoke = vi.fn(async () => "/picked");
  vi.doMock("@tauri-apps/api/core", () => ({ invoke }));
  vi.resetModules();
  const { workspacePickFolder: pick } = await import("../nativeAdmin");
  vi.mocked(invoke).mockClear();
  // Re-import picks up the mocked Tauri core; assert the raw command shape.
  await pick("/space/root");
  expect(invoke).toHaveBeenCalledWith("workspace_pick_folder", {
    defaultPath: "/space/root",
  });
});

// Keep the direct import referenced so unused-import lint stays quiet when the
// dynamic import path above is skipped by the bundler.
void workspacePickFolder;
