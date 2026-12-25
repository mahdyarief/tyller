import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import DiagramPanel, { diagramName } from "../DiagramPanel";

const fs = vi.hoisted(() => ({
  fsGlob: vi.fn(),
  fsSaveFileAs: vi.fn(),
}));
vi.mock("@/core/commands", () => ({ commands: fs }));
vi.mock("@/core/editorBindings", () => ({ commands: fs }));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

it("accepts a single filename and normalizes its extension", () => {
  for (const invalid of ["", "../flow", "a/b", "C:\\a", ".diag"])
    expect(diagramName(invalid)).toBeNull();
  expect(diagramName(" Flow.mmd.MMD ")).toBe("Flow.mmd");
});

async function start(name: string) {
  const open = vi.fn();
  render(() => <DiagramPanel root="/work" workspace={null} onOpen={open} />);
  await vi.waitFor(() => {
    flush();
    expect(
      (screen.getByLabelText("New diagram") as HTMLButtonElement).disabled,
    ).toBe(false);
  });
  fireEvent.click(screen.getByLabelText("New diagram"));
  flush();
  const field = screen.getByLabelText("Diagram name");
  fireEvent.input(field, { target: { value: name } });
  flush();
  const form = field.closest("form");
  if (!form) throw new Error("Missing create form");
  fireEvent.submit(form);
  flush();
  return open;
}

it("creates a Mermaid flowchart at the workspace root", async () => {
  fs.fsGlob.mockResolvedValue({ hits: [], truncated: false });
  const open = await start("Flow");
  await vi.waitFor(() => expect(open).toHaveBeenCalledWith("/work/Flow.mmd"));
  expect(fs.fsSaveFileAs).toHaveBeenCalledWith(
    "/work/Flow.mmd",
    "/work",
    expect.stringContaining("flowchart LR"),
    null,
  );
});

it("keeps existing diagrams and can open nested Mermaid files", async () => {
  fs.fsGlob.mockResolvedValue({
    hits: [{ rel: "docs/other.mermaid" }],
    truncated: false,
  });
  fs.fsSaveFileAs.mockRejectedValue(new Error("Already exists"));
  const open = await start("Flow");
  await vi.waitFor(() => {
    flush();
    expect(screen.getByText(/Already exists/)).toBeTruthy();
  });
  expect(open).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("docs/other.mermaid"));
  expect(open).toHaveBeenCalledWith("/work/docs/other.mermaid");
});
