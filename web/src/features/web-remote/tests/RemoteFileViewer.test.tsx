// Rows 206: /app/ file open is a scoped read-only viewer.
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ fsReadFileScoped: vi.fn(), gitDiffScoped: vi.fn() }));
vi.mock("@/web/remoteApi", () => api);

import { RemoteFileViewer } from "../RemoteFileViewer";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

it("reads through fs_read_file_scoped and renders numbered text", async () => {
  api.fsReadFileScoped.mockResolvedValue({
    kind: "text",
    path: "/work/a.ts",
    size: 12,
    content: "let a = 1;\nlet b = 2;",
    language: null,
  });
  const onClose = vi.fn();
  const view = render(() => (
    <RemoteFileViewer spaceId="s-1" path="/work/a.ts" onClose={onClose} />
  ));
  expect(await view.findByText(/let a = 1;/)).toBeTruthy();
  expect(api.fsReadFileScoped).toHaveBeenCalledExactlyOnceWith("s-1", "/work/a.ts");
  expect(view.getByRole("dialog", { name: "a.ts (read-only)" })).toBeTruthy();
  expect(view.getByText("Read-only")).toBeTruthy();
  expect(view.getByText("2")).toBeTruthy();
  const close = view.getByRole("button", { name: "Close file viewer" });
  fireEvent.click(close);
  expect(onClose).toHaveBeenCalledTimes(1);
});

it("shows cards for binary and too-large files", async () => {
  api.fsReadFileScoped.mockResolvedValueOnce({
    kind: "binary",
    path: "/work/x.png",
    size: 2048,
    mime: "image/png",
  });
  const first = render(() => (
    <RemoteFileViewer spaceId="s-1" path="/work/x.png" onClose={vi.fn()} />
  ));
  expect(
    await first.findByText("Binary file (image/png, 2 KB): open it in the app view"),
  ).toBeTruthy();
  cleanup();

  api.fsReadFileScoped.mockResolvedValueOnce({
    kind: "tooLarge",
    path: "/work/big.log",
    size: 20 * 1024 * 1024,
    limit: 8 * 1024 * 1024,
  });
  const second = render(() => (
    <RemoteFileViewer spaceId="s-1" path="/work/big.log" onClose={vi.fn()} />
  ));
  expect(
    await second.findByText("File is larger than 8 MB (20 MB): open it in the app view"),
  ).toBeTruthy();
});

it("points binary diffs at the app view", async () => {
  api.gitDiffScoped.mockResolvedValueOnce({
    originalContent: "",
    modifiedContent: "",
    isBinary: true,
    fallbackPatch: "",
    truncated: false,
  });
  const view = render(() => (
    <RemoteFileViewer
      spaceId="s-1"
      path="/work/x.png"
      mode="diff"
      repoId="repo-1"
      onClose={vi.fn()}
    />
  ));
  expect(
    await view.findByText("Binary file: open the diff in the app view"),
  ).toBeTruthy();
});

it("surfaces the message of an object-shaped IPC diff error", async () => {
  api.gitDiffScoped.mockRejectedValueOnce({
    code: "git_diff_failed",
    message: "path is outside the space root",
  });
  const view = render(() => (
    <RemoteFileViewer
      spaceId="s-1"
      path="/work/a.ts"
      mode="diff"
      repoId="repo-1"
      onClose={vi.fn()}
    />
  ));
  expect((await view.findByRole("alert")).textContent).toBe(
    "path is outside the space root",
  );
});

it("closes on Escape and reports read errors", async () => {
  api.fsReadFileScoped.mockRejectedValueOnce(new Error("not_found"));
  const onClose = vi.fn();
  const view = render(() => (
    <RemoteFileViewer spaceId="s-1" path="/work/missing.ts" onClose={onClose} />
  ));
  expect((await view.findByRole("alert")).textContent).toBe("not_found");
  fireEvent.keyDown(window, { key: "Escape" });
  expect(onClose).toHaveBeenCalledTimes(1);
});
