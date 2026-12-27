// @vitest-environment jsdom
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
  fireEvent.click(await screen.findByText("Claude Code"));
  const dialog = await screen.findByRole("dialog");
  expect(dialog.querySelector("details")?.open).toBe(false);
  fireEvent.click(screen.getByText("Show context"));
  await screen.findByText("just tasks");
  expect(request).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByLabelText("Include approved notes"));
  await screen.findByText("notes included");
  fireEvent.click(screen.getByLabelText("Start with empty context"));
  await screen.findByText("No previous context.");
  fireEvent.click(screen.getByText("Confirm switch to Claude Code"));
  await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
  expect(request).toHaveBeenLastCalledWith({
    kind: "confirmEngine",
    engine: "claude",
    generation: 2,
    review: "r",
    sharing: "empty",
  });
});
it("blocks selection while an approval is unresolved", () => {
  render(() => (
    <EngineSelector
      catalog={["codex", "claude"]}
      snapshot={reply({ state: "awaitingApproval" }).snapshot}
      disabled={false}
      request={vi.fn()}
      refresh={vi.fn()}
    />
  ));
  expect(
    screen.getByLabelText("Chat engine Codex").closest("button")?.disabled,
  ).toBe(true);
});
