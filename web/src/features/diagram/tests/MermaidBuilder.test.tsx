import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import MermaidBuilder from "../MermaidBuilder";

const destroy = vi.hoisted(() => vi.fn());
vi.mock("mermaid", () => ({ default: {} }));
vi.mock("@visimer/dom", () => ({
  MermaidCanvasView: class {
    destroy = destroy;
    on(key: string, fn: (x: unknown) => void) {
      if (key === "render") fn({ ok: true });
    }
  },
}));
afterEach(() => {
  cleanup();
  destroy.mockClear();
});
it("uses the current Mermaid source and preserves comments across visual edits", () => {
  const initial = "flowchart LR\n %% keep\n A --> B\n";
  const [source, setSource] = createSignal(initial);
  const change = vi.fn((_: string, next: string) => setSource(next));
  render(() => (
    <MermaidBuilder
      source={source()}
      change={change}
      dirty={false}
      save={vi.fn()}
      undo={vi.fn()}
      redo={vi.fn()}
    />
  ));
  flush();
  fireEvent.click(screen.getByRole("button", { name: "Add node" }));
  flush();
  expect(change).toHaveBeenCalledWith(initial, expect.stringContaining("Step"));
  expect(source()).toContain("%% keep");
  expect(destroy).not.toHaveBeenCalled();
  setSource("sequenceDiagram\n A->>B: ping");
  flush();
  expect(destroy).toHaveBeenCalledOnce();
  expect(screen.getByRole("alert").textContent).toContain("Split");
  expect(change).toHaveBeenCalledOnce();
  setSource(initial);
  flush();
  cleanup();
  expect(destroy).toHaveBeenCalledTimes(2);
});
