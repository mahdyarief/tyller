import { createRoot, createSignal, flush } from "solid-js";
import { beforeEach, expect, it, vi } from "vitest";
import { publishDiagnostics } from "@/features/editor/lib/diagnosticsStore";
import { installControlBridge } from "../bridge";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
  controlFrontendReady: vi.fn(),
  controlRespond: vi.fn(),
  workspaceCommand: vi.fn(),
  getCurrentWindow: vi.fn(),
}));
vi.mock("@/core/commands", () => ({ commands: mocks }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: mocks.getCurrentWindow,
}));

const request = (id: string, method: string, params: unknown) => ({
  id,
  method,
  params,
  context: {
    window_id: "remote-dev-0000000a",
    space_id: "s",
    tab_id: 1,
    pane_id: 2,
    source: "caller",
  },
});

function page() {
  const [requests, setRequests] = createSignal<unknown>(undefined);
  const dispose = createRoot((stop) => {
    installControlBridge({
      requests,
      ready: () => true,
      navigate: vi.fn(),
      editor: (space, path) =>
        space === "s" && path === "/s/a.ts" ? 9 : undefined,
    });
    return stop;
  });
  return {
    dispose,
    show(value: unknown) {
      setRequests(() => value);
      flush();
    },
  };
}

const answered = (id: string, response: unknown) =>
  vi.waitFor(() =>
    expect(mocks.invoke).toHaveBeenCalledWith("control_page_turn", {
      requestId: id,
      response,
    }),
  );

beforeEach(() => {
  vi.clearAllMocks();
  mocks.invoke.mockResolvedValue(true);
  mocks.workspaceCommand.mockResolvedValue(17);
});

it("starts a request with the host, opens it without focus, then answers", async () => {
  const { show, dispose } = page();
  show([request("open", "open_file", { path: "/s/a.ts", focus: false })]);
  await answered("open", {
    ok: true,
    result: expect.objectContaining({ tabId: 17, focusRequested: false }),
  });
  expect(mocks.invoke.mock.calls[0]).toEqual([
    "control_page_turn",
    { requestId: "open", response: undefined },
  ]);
  expect(mocks.workspaceCommand).toHaveBeenCalledOnce();
  expect(mocks.workspaceCommand).toHaveBeenCalledWith(
    expect.objectContaining({ spaceId: "s", activate: false }),
  );
  // The desktop channel stays out of it.
  expect(mocks.listen).not.toHaveBeenCalled();
  expect(mocks.controlFrontendReady).not.toHaveBeenCalled();
  expect(mocks.controlRespond).not.toHaveBeenCalled();
  dispose();
});

it("does nothing when the host refuses the start", async () => {
  mocks.invoke.mockResolvedValue(false);
  const { show, dispose } = page();
  show([request("late", "show_preview", { path: "/s/a.mmd", focus: false })]);
  await vi.waitFor(() => expect(mocks.invoke).toHaveBeenCalledOnce());
  await Promise.resolve();
  expect(mocks.workspaceCommand).not.toHaveBeenCalled();
  expect(mocks.invoke).toHaveBeenCalledOnce();
  dispose();
});

it("reads diagnostics from this page's own editor", async () => {
  const item = { severity: "error", message: "bad", line: 1, column: 1 } as const;
  publishDiagnostics("/s/a.ts", [item], { spaceId: "s", tabId: 9, host: "local" });
  const { show, dispose } = page();
  show([
    request("known", "get_diagnostics", { path: "/s/a.ts" }),
    request("closed", "get_diagnostics", { path: "/s/b.ts" }),
  ]);
  await answered("known", {
    ok: true,
    result: expect.objectContaining({ status: "ok", items: [item] }),
  });
  await answered("closed", {
    ok: true,
    result: { status: "not_analyzed", items: [] },
  });
  dispose();
});

it("answers with the reason when the page may not open the file", async () => {
  mocks.workspaceCommand.mockRejectedValue({ code: "denied", message: "outside" });
  const { show, dispose } = page();
  show([request("no", "open_file", { path: "/x", focus: false })]);
  await answered("no", {
    ok: false,
    error: { code: "frontend_error", message: "outside" },
  });
  dispose();
});
