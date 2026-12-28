// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { coordinatorReply } from "../tests/fixtures/coordinator";
import { AgentPicker } from "./AgentPicker";
import { EngineSelector } from "./Engine";
import { carry } from "./Thinking";

afterEach(cleanup);
const model = { id: "a", label: "Alpha", efforts: ["low", "medium", "high"], defaultEffort: "medium" };

it("carries only supported levels and keeps CLI default implicit", () => {
  expect(carry(model, "high")).toBe("high");
  expect(carry(model, "other")).toBe("medium");
  expect(carry(model)).toBeUndefined();
  expect(carry({ id: "b", label: "Beta" }, "high")).toBeUndefined();
});

it("edits the thinking draft with keys, resets and hides it on unsupported models", async () => {
  const models = [model, { id: "b", label: "Beta" }];
  const select = vi.fn();
  render(() => <AgentPicker active={{ agentId: "codex", modelId: "a", effort: "high" }}
    next={null} busy={false} disabled={false} select={select}
    agents={[{ id: "codex", label: "Codex", available: true, reason: null, models }]}
    discover={async engine => ({ kind: "models", engine, models, remembered: null, reason: null })} />);
  fireEvent.click(screen.getByText("Codex · Alpha High"));
  const slider = await screen.findByRole("slider", { name: "Thinking level" });
  for (const [key, label] of [["Home", "Low"], ["ArrowRight", "Medium"], ["End", "High"], ["ArrowLeft", "Medium"]]) {
    fireEvent.keyDown(slider, { key });
    flush();
    expect(slider.getAttribute("aria-valuetext")).toBe(label);
  }
  fireEvent.click(screen.getByLabelText("Reset thinking to Default"));
  flush();
  expect(slider.getAttribute("aria-valuetext")).toBe("Default");
  expect(select).not.toHaveBeenCalled();
  fireEvent.click(screen.getByLabelText("Model Beta"));
  flush();
  expect(screen.queryByRole("slider")).toBeNull();
  fireEvent.click(screen.getByText("Use for next message"));
  expect(select).toHaveBeenCalledWith({ agentId: "codex", modelId: "b", effort: undefined });
});

it("sends a level-only change with the Space revision during a running turn", async () => {
  const models = [{ ...model, defaultModel: true }];
  const data = coordinatorReply({ choiceRevision: 7 });
  const request = vi.fn().mockResolvedValueOnce({
    kind: "models", engine: "codex", models, remembered: null, reason: null,
  }).mockResolvedValueOnce({ kind: "changed" });
  render(() => <EngineSelector access={data.access} disabled={false}
    snapshot={{ ...data.snapshot, activeTurn: "running" }} request={request} refresh={vi.fn()} />);
  fireEvent.click(screen.getByText("Codex · CLI default"));
  const slider = await screen.findByRole("slider");
  fireEvent.keyDown(slider, { key: "End" });
  flush();
  fireEvent.click(screen.getByText("Use for next message"));
  expect(request).toHaveBeenLastCalledWith({
    kind: "setChoice", engine: "codex", model: null, effort: "high",
    generation: 1, revision: 0, choiceRevision: 7,
  });
});
