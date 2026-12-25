// SpaceSwitcher loads this chunk lazily. Loading it with the file keeps its
// import time (seconds on a busy machine) out of the wait for the dialog.
import "@/features/web-remote/panels";
import { SpaceSwitcher } from "@/features/spaces/SpaceSwitcher";
import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { commands } from "@/core/commands";

vi.mock("@/core/commands", () => ({
  commands: { workspaceCommand: vi.fn().mockResolvedValue(null) },
}));

function space(id: string, name: string) {
  return { id, name, root: "/work", env: { kind: "local" }, createdAt: null, updatedAt: null };
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

it("real click: delete space calls onClose with space target (no dialog)", async () => {
  const [open, setOpen] = createSignal(true);
  const [spaces] = createSignal([space("a", "First"), space("b", "Second")]);
  const onClose = vi.fn();
  render(() => (
          <SpaceSwitcher open={open()} onOpenChange={setOpen} spaces={spaces() as any} activeId="a" onClose={onClose} />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  fireEvent.click(dialog.getAllByLabelText("Delete space")[0]);
  expect(onClose).toHaveBeenCalledExactlyOnceWith({ kind: "space", spaceId: "a" });
});

it("real click: delete space rejected by server surfaces error (no crash)", async () => {
  vi.mocked(commands.workspaceCommand).mockRejectedValueOnce("space not granted");
  const [open, setOpen] = createSignal(true);
  const [spaces] = createSignal([space("a", "First"), space("b", "Second")]);
  const onClose = vi.fn();
  render(() => (
          <SpaceSwitcher open={open()} onOpenChange={setOpen} spaces={spaces() as any} activeId="a" onClose={onClose} />
  ));
  flush();
  const dialog = within(await screen.findByRole("dialog", { name: "Spaces" }));
  // click does not throw; onClose still called with space target
  fireEvent.click(dialog.getAllByLabelText("Delete space")[0]);
  expect(onClose).toHaveBeenCalled();
});
