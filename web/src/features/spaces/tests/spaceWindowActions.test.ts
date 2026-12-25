import { flush } from "solid-js";
import { beforeEach, expect, it, vi } from "vitest";
import { commands } from "@/core/commands";
import { toast } from "@/ui/toast";
import {
  bringBackSpace,
  openSpaceInWindow,
  transfer,
} from "../lib/spaceWindowActions";

vi.mock("@/core/commands", () => ({
  renderedWorkspaceStamp: () => ({ bootId: "boot", rev: "1" }),
  commands: { workspaceSetSpaceView: vi.fn(), openSpaceWindow: vi.fn() },
}));
vi.mock("@/ui/toast", () => ({
  toast: Object.assign(vi.fn(), {
    error: vi.fn(),
    loading: vi.fn(),
    success: vi.fn(),
    dismiss: vi.fn(),
  }),
}));
const space = { id: "a", name: "First" };
const args = {
  space,
  spaces: [space, { id: "b", name: "Second" }],
  windowLabel: "main",
};
beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(commands.workspaceSetSpaceView).mockResolvedValue(0);
  vi.mocked(commands.openSpaceWindow).mockResolvedValue(null);
});

it("opens after assigning the space and reports tabs left in the fallback", async () => {
  vi.mocked(commands.workspaceSetSpaceView).mockResolvedValue(3);
  const opening = openSpaceInWindow(args);
  flush();
  expect(transfer("a")).toBe("opening");
  expect(toast.loading).toHaveBeenCalledWith(
    "Opening First in a new window…",
    expect.anything(),
  );
  await opening;
  expect(commands.workspaceSetSpaceView).toHaveBeenCalledWith(
    "a",
    "space-a",
    expect.anything(),
  );
  expect(commands.workspaceSetSpaceView).toHaveBeenCalledBefore(
    vi.mocked(commands.openSpaceWindow),
  );
  expect(toast).toHaveBeenCalledWith(
    "3 tab(s) stayed in Second",
    expect.anything(),
  );
  flush();
  expect(transfer("a")).toBeUndefined();
});
it("returns the space on a failed open without a second switch against a stale stamp", async () => {
  vi.mocked(commands.openSpaceWindow).mockRejectedValue(new Error("failed"));
  await openSpaceInWindow(args);
  expect(
    vi.mocked(commands.workspaceSetSpaceView).mock.calls.map((c) => c[1]),
  ).toEqual(["space-a", "main"]);
  expect(toast.error).toHaveBeenCalledWith(
    "Could not open the space in a new window",
    expect.objectContaining({ description: "failed" }),
  );
});
it("does not move the last hosted space or focus a browser window", async () => {
  await openSpaceInWindow({ ...args, spaces: [space] });
  expect(toast).toHaveBeenCalledWith(
    "First is this window's only space",
    expect.anything(),
  );
  await openSpaceInWindow({ ...args, space: { ...space, view: "remote-d-t" } });
  expect(toast).toHaveBeenCalledWith(
    "First is shown on another device",
    expect.anything(),
  );
  expect(commands.workspaceSetSpaceView).not.toHaveBeenCalled();
  expect(commands.openSpaceWindow).not.toHaveBeenCalled();
});
it("retries a failed return and clears the progress marker", async () => {
  vi.mocked(commands.workspaceSetSpaceView).mockRejectedValueOnce(
    new Error("busy"),
  );
  await bringBackSpace(space, "main");
  const action = vi.mocked(toast.error).mock.calls[0][1]?.action;
  expect(action?.label).toBe("Retry");
  action?.onClick?.(new MouseEvent("click"));
  flush();
  expect(transfer("a")).toBe("returning");
  await vi.waitFor(() =>
    expect(toast.dismiss).toHaveBeenCalledWith("space-transfer-a"),
  );
  expect(commands.workspaceSetSpaceView).toHaveBeenLastCalledWith(
    "a",
    "main",
    expect.anything(),
  );
});
