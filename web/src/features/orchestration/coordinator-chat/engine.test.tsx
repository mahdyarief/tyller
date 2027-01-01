// @vitest-environment jsdom
import type { ChatAction } from "@/core/bindings";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import {
  coordinatorReply,
  pendingReply,
  viewOnlyReply,
} from "../tests/fixtures/coordinator";
import { EngineSelector, historyLabel } from "./Engine";
import { record, reply } from "./fixtures";

afterEach(() => {cleanup(); vi.unstubAllGlobals();});

function models(engine: string) {
  return {
    kind: "models" as const, engine, remembered: null, reason: null,
    models: pendingReply.access.agents.find(a => a.id === engine)?.models ?? [],
  };
}
it("retains retired agent IDs in history", () => {
  expect(historyLabel({ ...record(1, "hello"), engine: "retired" }, ready.access.agents)[0])
    .toBe("retired · CLI default");
});
it("labels history and explains recovery without raw engine diagnostics", () => {
  const r = {
    ...record(1, "hello"),
    engine: "claude" as const,
    model: "model-a",
  };
  expect(historyLabel(r, ready.access.agents)).toEqual(["Claude Code · model-a", "hello"]);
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
it.each(["full", "withoutNotes", "empty", "emptyWithoutMemory"])(
  "confirms the selected preview with %s",
  async (sharing) => {
    vi.stubGlobal("matchMedia", () => ({ matches: true }));
    const request = vi
      .fn()
      .mockResolvedValueOnce(models("codex"))
      .mockResolvedValueOnce(models("claude"))
      .mockResolvedValueOnce({
        kind: "preview",
        model: null,
        review: "r",
        full: "notes included",
        without_notes: "just tasks",
        empty: "memory only",
        empty_without_memory: "",
      })
      .mockResolvedValueOnce({ kind: "changed" });
    const refresh = vi.fn();
    render(() => (
      <EngineSelector
        access={coordinatorReply({ agents: ready.access.agents }).access}
        snapshot={reply().snapshot}
        disabled={false}
        request={request}
        refresh={refresh}
      />
    ));
    fireEvent.click(screen.getByText("Codex · CLI default"));
    fireEvent.click(await screen.findByLabelText("Agent Codex"));
    fireEvent.click(await screen.findByText("Claude Code"));
    fireEvent.click(await screen.findByText("Review context"));
    const dialog = (await screen.findByText("Show context")).closest("details");
    expect(dialog?.open).toBe(false);
    const review = dialog?.closest(".context-review");
    expect(review?.contains(screen.getByText("Confirm switch"))).toBe(true);
    fireEvent.click(screen.getByText("Show context"));
    await screen.findByText("notes included");
    expect(request).toHaveBeenCalledTimes(3);
    const tick = screen.getByLabelText("Include memory") as HTMLInputElement;
    expect(tick.checked).toBe(true);
    if (sharing === "empty" || sharing === "emptyWithoutMemory") {
      fireEvent.click(screen.getByLabelText("Start without prior context"));
      await screen.findByText("memory only");
    }
    if (sharing === "withoutNotes" || sharing === "emptyWithoutMemory") {
      fireEvent.click(tick);
      await screen.findByText(
        sharing === "withoutNotes" ? "just tasks" : "No previous context.",
      );
    }
    fireEvent.click(screen.getByText("Confirm switch"));
    await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
    expect(request).toHaveBeenLastCalledWith({
      kind: "confirmEngine",
      engine: "claude",
      generation: 2,
      review: "r",
      sharing,
    });
  },
);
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
      request={(action) => action.kind === "listModels" ? Promise.resolve(models(action.engine)) : choose(action)}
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
it.each([false, true])("shows the OpenCode sandbox requirement or public model scope, ready=%s", async (available) => {
  const initial = coordinatorReply();
  mount(coordinatorReply({ agents: [...initial.access.agents, {
    id: "opencode", label: "OpenCode", available,
    reason: available ? null : "launcherUnavailable", models: [],
  }] }));
  fireEvent.click(screen.getByText("Codex · CLI default"));
  const row = await screen.findByRole("button", { name: /^Agent OpenCode/ }) as HTMLButtonElement;
  expect(row.disabled).toBe(!available);
  if (available) {
    fireEvent.click(row);
    await screen.findByText(/public models without your local profile/);
    await screen.findByText("Review context");
  } else {
    expect(row.textContent).toContain("private procfs");
  }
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
      { kind: "setChoice", engine: "claude", model: null, generation: 1, revision: 0 },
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
it("ignores a late catalog and remembers a permitted model for another agent", async () => {
  let resolve!: (value: ReturnType<typeof models>) => void;
  const late = new Promise<ReturnType<typeof models>>(done => { resolve = done; });
  const request = vi.fn(async (action: ChatAction) => {
    if (action.kind !== "listModels") throw Error();
    return action.engine === "codex" ? late : { ...models(action.engine), remembered: "sonnet" };
  });
  render(() => (
    <EngineSelector snapshot={reply().snapshot}
      access={coordinatorReply({ agents: ready.access.agents }).access}
      disabled={false} request={request} refresh={vi.fn()} />
  ));
  fireEvent.click(screen.getByText("Codex · CLI default"));
  fireEvent.click(await screen.findByLabelText("Agent Codex"));
  fireEvent.click(await screen.findByText("Claude Code"));
  await screen.findByLabelText("Model Sonnet");
  resolve(models("codex"));
  await late;
  expect(screen.getByLabelText("Model Sonnet")).toBeTruthy();
});
it("invalidates an open picker even if another device restores the same pair", async () => {
  const { setData } = mount();
  fireEvent.click(screen.getByText("Claude Code · Sonnet"));
  await screen.findByLabelText("Model Sonnet");
  setData(coordinatorReply({ ...ready.access, choiceRevision: 4 }));
  await screen.findByRole("alert");
  expect(screen.queryByLabelText("Model Sonnet")).toBeNull();
});
it("holds the draft until the new choice arrives in a snapshot", async () => {
  const hold = vi.fn();
  const choose = vi.fn().mockResolvedValue({ kind: "changed" });
  const [data, setData] = createSignal(ready);
  render(() => (
    <EngineSelector
      snapshot={data().snapshot}
      access={data().access}
      disabled={false}
      request={(action) => action.kind === "listModels" ? Promise.resolve(models(action.engine)) : choose(action)}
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

it("accepts a queued model becoming active without reporting a remote change", async () => {
  const { setData } = mount(coordinatorReply({
    ...ready.access,
    active: { agentId: "claude", modelId: null },
    pending: ready.access.active,
  }));
  expect(screen.getByText("Next message · Claude Code · Sonnet")).toBeTruthy();
  setData(ready);
  await screen.findByText("Claude Code · Sonnet");
  expect(screen.queryByRole("alert")).toBeNull();
});

it.each(["installChanged", "loginRequired"] as const)("explains OpenClaude %s", async reason => {
  const initial = coordinatorReply();
  mount(coordinatorReply({ agents: [...initial.access.agents, {
    id: "openclaude", label: "OpenClaude", available: false, reason, models: [],
  }] }));
  fireEvent.click(screen.getByText("Codex · CLI default"));
  const row = await screen.findByRole("button", { name: /^Agent OpenClaude/ }) as HTMLButtonElement;
  expect(row.disabled).toBe(true);
  expect(row.textContent).toContain(reason === "installChanged" ? "verified Node and CLI package" : "Sign in");
});

it.each([
  ["openclaude", "OpenClaude · Example", "active CLI provider"],
  ["kilo", "Kilo Code", "may train on your prompts"],
  ["antigravity", "Antigravity (agy)", "No shared server"],
  ["commandcode", "CommandCode", "api.commandcode.ai only"],
])("shows %s confinement before selecting its model", async (id,label,note) => {
  const initial = coordinatorReply();
  mount(coordinatorReply({ agents: [...initial.access.agents, {
    id, label, available: true, reason: null, models: [],
  }] }));
  fireEvent.click(screen.getByText("Codex · CLI default"));
  fireEvent.click(await screen.findByRole("button", { name: name => name.startsWith(`Agent ${label}`) }));
  expect(await screen.findByText(new RegExp(note))).toBeTruthy();
});

it("blocks Kilo selection if its anonymous catalogue is empty", async () => {
  const initial = coordinatorReply();
  mount(coordinatorReply({ agents: [...initial.access.agents, {
    id: "kilo", label: "Kilo Code", available: true, reason: null, models: [],
  }] }));
  fireEvent.click(screen.getByText("Codex · CLI default"));
  fireEvent.click(await screen.findByLabelText("Agent Kilo Code"));
  await screen.findByText("No anonymous Kilo model available. Refresh models.");
  expect((screen.getByText("Review context").closest("button"))?.disabled).toBe(true);
  expect(screen.queryByLabelText("Model CLI default")).toBeNull();
});

it.each(["opencode", "kilo", "commandcode", "antigravity"])("explains 429 limits for %s", engine => {
  const [, text] = historyLabel({
    ...record(1, "hello"), engine,
    item: { kind: "turn", state: "failed", reason: "quota_exhausted" },
  });
  expect(text).toContain("(429). Try later or choose another agent.");
  expect(text?.includes("free public")).toBe(["opencode", "kilo"].includes(engine));
});

it("offers another model after a Kilo provider failure", () => {
  const [, text] = historyLabel({
    ...record(1, "hello"), engine: "kilo",
    item: { kind: "turn", state: "failed", reason: "model_unavailable" },
  });
  expect(text).toContain("unavailable right now. Choose another model");
});

it("returns focus to the agent picker after dismissing a switch", async () => {
  vi.stubGlobal("matchMedia", () => ({ matches: true }));
  const request = vi
    .fn()
    .mockResolvedValueOnce(models("codex"))
    .mockResolvedValueOnce(models("claude"))
    .mockResolvedValueOnce({ kind: "preview", model: null, review: "r" });
  render(() => (
    <EngineSelector
      access={coordinatorReply({ agents: ready.access.agents }).access}
      snapshot={reply().snapshot}
      disabled={false}
      request={request}
      refresh={vi.fn()}
    />
  ));
  const trigger = screen.getByTitle("Codex · CLI default");
  trigger.focus();
  fireEvent.click(trigger);
  fireEvent.click(await screen.findByLabelText("Agent Codex"));
  fireEvent.click(await screen.findByText("Claude Code"));
  const review = await screen.findByText("Review context");
  review.focus();
  fireEvent.click(review);
  await screen.findByText("Confirm switch");
  const cancel = screen.getByText("Cancel");
  cancel.focus();
  fireEvent.keyDown(cancel, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(document.activeElement === trigger).toBe(true));
  expect(request).toHaveBeenCalledTimes(3);
});
