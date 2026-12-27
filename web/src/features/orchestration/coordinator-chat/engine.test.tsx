// @vitest-environment jsdom
import {
  coordinatorReply,
  pendingReply,
  viewOnlyReply,
} from "../tests/fixtures/coordinator";
import { createSignal } from "solid-js";

import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { EngineSelector, engines, historyLabel } from "./Engine";
import { record, reply } from "./fixtures";

afterEach(cleanup);
it("only offers catalog entries with adapters", () => {
  expect(
    engines(
      ["freebuff", "claude", "openclaude", "codex", "custom"].map((id) => ({
        id,
      })),
    ),
  ).toEqual(["claude", "codex"]);
});
it("labels history and explains recovery without raw engine diagnostics", () => {
  const r = {
    ...record(1, "hello"),
    engine: "claude" as const,
    model: "model-a",
  };
  expect(historyLabel(r)).toEqual(["Claude Code · model-a", "hello"]);
  for (const [reason, action] of [
    ["quota_exhausted", "Wait"],
    ["login_required", "Sign in"],
    ["engine_unavailable", "installation"],
    ["model_unavailable", "Model not available for this CLI"],
  ]) {
    expect(
      historyLabel({
        ...r,
        item: { kind: "turn", state: "failed", reason },
      })[1],
    ).toContain(action);
  }
});
it("requires confirmation of the selected preview and can omit all context", async () => {
  const request = vi
    .fn()
    .mockResolvedValueOnce({
      kind: "preview",
      review: "r",
      full: "notes included",
      without_notes: "just tasks",
    })
    .mockResolvedValueOnce({ kind: "changed" });
  const refresh = vi.fn();
  render(() => (
    <EngineSelector
      catalog={["codex", "claude"]}
      snapshot={reply().snapshot}
      disabled={false}
      request={request}
      refresh={refresh}
    />
  ));
  fireEvent.click(screen.getByLabelText("Chat engine Codex"));
  fireEvent.click(await screen.findByLabelText("Agent Codex"));
  fireEvent.click(await screen.findByText("Claude Code"));
  fireEvent.click(await screen.findByText("Review context"));
  const dialog = (await screen.findByText("Show context")).closest("details");
  expect(dialog?.open).toBe(false);
  fireEvent.click(screen.getByText("Show context"));
  await screen.findByText("just tasks");
  expect(request).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByLabelText("Also include approved notes"));
  await screen.findByText("notes included");
  fireEvent.click(screen.getByLabelText("Start without prior context"));
  await screen.findByText("No previous context.");
  fireEvent.click(screen.getByText("Confirm switch"));
  await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
  expect(request).toHaveBeenLastCalledWith({
    kind: "confirmEngine",
    engine: "claude",
    generation: 2,
    review: "r",
    sharing: "empty",
  });
});
const ready = coordinatorReply({
  agents: pendingReply.access.agents,
  active: { agentId: "claude", modelId: "sonnet" },
});
function mount(initial = ready, running = false) {
  const [data, setData] = createSignal(initial);
  const choose = vi.fn().mockResolvedValue({ kind: "changed" });
  const refresh = vi.fn();
  render(() => (
    <EngineSelector
      snapshot={{ ...data().snapshot, activeTurn: running ? "turn" : null }}
      access={data().access}
      catalog={[]}
      request={vi.fn()}
      choose={choose}
      refresh={refresh}
      disabled={false}
    />
  ));
  return { choose, setData, refresh };
}
it("shows unavailable agents with the reason", async () => {
  mount(coordinatorReply());
  fireEvent.click(screen.getByText("Codex · CLI default"));
  await screen.findByText("Claude Code · Launcher unavailable");
});
it("shows the active model without editing for view only", () => {
  mount(viewOnlyReply);
  expect(screen.getByText("Codex · CLI default · View only")).toBeTruthy();
  expect(screen.queryByRole("button")).toBeNull();
});
it.each([false, true])(
  "uses null for CLI default, running=%s",
  async (running) => {
    const { choose, refresh } = mount(ready, running);
    fireEvent.click(screen.getByText("Claude Code · Sonnet"));
    fireEvent.click(await screen.findByLabelText("Model Sonnet"));
    fireEvent.click(await screen.findByText("CLI default"));
    fireEvent.click(await screen.findByText("Use for next message"));
    await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
    expect(choose).toHaveBeenCalledWith(
      { agentId: "claude", modelId: null },
      ready.snapshot.change,
    );
  },
);
it("labels pending choices and invalidates the picker when access is revoked", async () => {
  const { setData } = mount(pendingReply, true);
  fireEvent.click(screen.getByText("Next message · Claude Code · Sonnet"));
  await screen.findByLabelText("Model Sonnet");
  setData(viewOnlyReply);
  await screen.findByText(
    "The agent changed on another device. Review before sending.",
  );
  expect(screen.queryByLabelText("Model Sonnet")).toBeNull();
});

it("dismisses an open picker on a change from another device", async () => {
  const { setData, choose } = mount();
  fireEvent.click(screen.getByText("Claude Code · Sonnet"));
  await screen.findByLabelText("Model Sonnet");
  setData(coordinatorReply());
  await screen.findByText(
    "The agent changed on another device. Review before sending.",
  );
  expect(screen.queryByLabelText("Model Sonnet")).toBeNull();
  expect(choose).not.toHaveBeenCalled();
});
it("defers review during approval on an older host without interrupting work", async () => {
  const request = vi.fn();
  const hold = vi.fn();
  render(() => (
    <EngineSelector
      snapshot={reply({ state: "awaitingApproval" }).snapshot}
      catalog={["codex", "claude"]}
      disabled={false}
      request={request}
      refresh={vi.fn()}
      onHold={hold}
    />
  ));
  fireEvent.click(screen.getByText("Codex · CLI default"));
  fireEvent.click(await screen.findByLabelText("Agent Codex"));
  fireEvent.click(await screen.findByText("Claude Code"));
  fireEvent.click(await screen.findByText("Review after this reply"));
  await screen.findByText("Next message · Claude Code · CLI default");
  expect(request).not.toHaveBeenCalled();
  await waitFor(() => expect(hold).toHaveBeenLastCalledWith(true));
});

it("reads the old provider-specific setting without writing terminal settings", async () => {
  const request = vi.fn();
  render(() => (
    <EngineSelector
      snapshot={reply().snapshot}
      legacyCoordinator={{ model: "saved" }}
      catalog={["codex", "claude"]}
      disabled={false}
      request={request}
      refresh={vi.fn()}
    />
  ));
  fireEvent.click(screen.getByText("Codex · saved"));
  await screen.findByLabelText("Model saved");
  fireEvent.click(screen.getByLabelText("Agent Codex"));
  fireEvent.click(await screen.findByText("Claude Code"));
  await screen.findByLabelText("Model CLI default");
  expect(request).not.toHaveBeenCalled();
});
it("holds the draft until the new choice arrives in a snapshot", async () => {
  const hold = vi.fn();
  const choose = vi.fn().mockResolvedValue({ kind: "changed" });
  const [data, setData] = createSignal(ready);
  render(() => (
    <EngineSelector
      snapshot={data().snapshot}
      access={data().access}
      catalog={[]}
      disabled={false}
      request={vi.fn()}
      choose={choose}
      refresh={vi.fn()}
      onHold={hold}
    />
  ));
  fireEvent.click(screen.getByText("Claude Code · Sonnet"));
  fireEvent.click(await screen.findByLabelText("Model Sonnet"));
  fireEvent.click(await screen.findByText("CLI default"));
  fireEvent.click(await screen.findByText("Use for next message"));
  await waitFor(() => expect(hold).toHaveBeenLastCalledWith(true));
  setData(
    coordinatorReply({
      agents: ready.access.agents,
      active: { agentId: "claude", modelId: null },
    }),
  );
  await waitFor(() => expect(hold).toHaveBeenLastCalledWith(false));
  expect(screen.queryByRole("alert")).toBeNull();
});
