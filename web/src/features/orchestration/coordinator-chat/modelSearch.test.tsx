// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { AgentPicker } from "./AgentPicker";
import { modelFilter } from "./ChoiceList";

afterEach(cleanup);

const models = [
  { label: "DeepSeek", id: "lab/flash-v4.1" },
  { label: "Glyph", id: "studio_glyph:free" },
  ...Array.from({ length: 7 }, (_, i) => ({ id: `model-${i}`, label: `Model ${i}` })),
];

it.each(["deepseek FLASH", "Flash DeepSeek", "v4.1", "v4 1", "lab/flash-v4"])(
  "matches name and id words for %s", query => {
    const options = models.map(m => ({ value: m.id, label: m.label }));
    expect(options.filter(modelFilter(query))).toEqual([options[0]]);
  },
);

async function open(count = models.length) {
  const list = models.slice(0, count);
  const agents = ["one", "two"].map(id => ({
    id, label: id, available: true, models: list, reason: null,
  }));
  const select = vi.fn();
  render(() => <AgentPicker agents={agents}
    active={{ agentId: "one", modelId: list.at(-1)?.id ?? null }}
    next={null} disabled={false} busy={false} select={select}
    discover={async engine => ({ kind: "models", engine, remembered: null, models: list, reason: null })}
  />);
  const trigger = screen.getByRole("button");
  fireEvent.click(trigger);
  await screen.findByLabelText("Model CLI default");
  return { trigger, select };
}

function search(text: string) {
  const input = screen.getByRole<HTMLInputElement>("searchbox");
  input.focus();
  fireEvent.input(input, { target: { value: text } });
  flush();
  return input;
}

function press(key: string) {
  const allowed = fireEvent.keyDown(document.activeElement as HTMLElement, { key });
  flush();
  fireEvent.keyUp(document.activeElement as HTMLElement, { key });
  return allowed;
}

it("omits search on a short list", async () => {
  await open(6);
  expect(screen.queryByRole("searchbox")).toBeNull();
});

it("keeps the draft and CLI default when there are no matches", async () => {
  const { select } = await open(7);
  search("glyph free");
  expect(screen.getByRole("status").textContent).toBe("1 model");
  expect(screen.getByLabelText("Model Glyph")).toBeTruthy();
  search("glyph missing");
  expect(screen.getByText("No models match")).toBeTruthy();
  expect(screen.getByLabelText("Model CLI default")).toBeTruthy();
  expect(press("Enter")).toBe(false);
  expect(select).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("Use for next message"));
  expect(select).toHaveBeenCalledWith({ agentId: "one", modelId: "model-4" });
});

it("clears on agent change, dismissal and reopening without focusing search", async () => {
  const { trigger } = await open();
  expect(document.activeElement).toBe(screen.getByLabelText("Agent one"));
  search("glyph");
  fireEvent.click(screen.getByLabelText("Agent two"));
  await waitFor(() => expect(screen.getByRole<HTMLInputElement>("searchbox").value).toBe(""));
  search("flash");
  fireEvent.click(screen.getByText("Cancel"));
  await waitFor(() => expect(screen.queryByRole("searchbox")).toBeNull());
  fireEvent.click(trigger);
  expect((await screen.findByRole<HTMLInputElement>("searchbox")).value).toBe("");
});

it("moves focus into results, preserves list navigation and clears before closing", async () => {
  await open();
  const field = search("model");
  press("ArrowDown");
  expect(document.activeElement).toBe(screen.getByLabelText("Model Model 0"));
  press("End");
  expect(document.activeElement).toBe(screen.getByLabelText("Model Model 6"));
  press("Home");
  expect(document.activeElement).toBe(screen.getByLabelText("Model CLI default"));
  field.focus();
  press("ArrowUp");
  expect(document.activeElement).toBe(screen.getByLabelText("Model Model 6"));
  press("Escape");
  expect(field.value).toBe("");
  expect(document.activeElement).toBe(field);
  press("Escape");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

it("keeps focus on the highlighted model and waits for confirmation", async () => {
  const { select } = await open();
  search("free");
  press("ArrowDown");
  const glyph = screen.getByLabelText("Model Glyph");
  expect(document.activeElement).toBe(glyph);
  // jsdom does not synthesize a button click on Enter.
  if (press("Enter")) fireEvent.click(glyph);
  flush();
  expect(document.activeElement).toBe(glyph);
  expect(glyph.getAttribute("aria-pressed")).toBe("true");
  expect(select).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("Use for next message"));
  expect(select).toHaveBeenCalledWith({ agentId: "one", modelId: "studio_glyph:free" });
});
