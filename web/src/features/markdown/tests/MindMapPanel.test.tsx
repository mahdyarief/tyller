import MindMapPanel, {
  mindMapName,
  mindMapStarter,
} from "@/features/markdown/MindMapPanel";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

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

it("accepts a single name and normalizes repeated mind map suffixes", () => {
  for (const invalid of ["", ".mm.md", "../plan", "a/b", "C:\\a", "a..b", "a?b", "a\nb"])
    expect(mindMapName(invalid)).toBeNull();
  expect(mindMapName(" Plan.MM.MD.mm.md ")).toBe("Plan.mm.md");
  expect(mindMapName("Project plan")).toBe("Project plan.mm.md");
});

it("starts with the file title and two branches", () => {
  expect(mindMapStarter("Project plan.mm.md")).toBe(
    "# Project plan\n\n## Ideas\n\n## Next steps\n",
  );
});

function mount() {
  const open = vi.fn();
  render(() => <MindMapPanel root="/work" workspace={null} onOpen={open} />);
  return open;
}

it("lists nested maps, shows the limit, filters by path and opens a match", async () => {
  fs.fsGlob.mockResolvedValue({
    hits: [{ rel: "docs/Plan.MM.MD" }, { rel: "Ideas.mm.md" }],
    truncated: true,
  });
  const open = mount();
  await screen.findByText("docs/Plan.MM.MD");
  expect(fs.fsGlob).toHaveBeenCalledWith("**/*.[mM][mM].[mM][dD]", "/work", 1000, null);
  expect(screen.getByText("Showing the first 1,000 files.")).toBeTruthy();
  fireEvent.input(screen.getByLabelText("Search mind maps"), { target: { value: "PLAN" } });
  flush();
  expect(screen.queryByText("Ideas.mm.md")).toBeNull();
  fireEvent.click(screen.getByText("docs/Plan.MM.MD"));
  expect(open).toHaveBeenCalledWith("/work/docs/Plan.MM.MD");
});

async function createMap() {
  fs.fsGlob.mockResolvedValue({ hits: [], truncated: false });
  const open = mount();
  await screen.findByText("No mind maps found.");
  fireEvent.click(screen.getByLabelText("New mind map"));
  flush();
  fireEvent.input(screen.getByLabelText("Mind map name"), { target: { value: "Plan" } });
  flush();
  fireEvent.click(screen.getByText("Create"));
  flush();
  return open;
}

it("creates and opens a new map in the workspace root", async () => {
  const open = await createMap();
  await screen.findByText("Plan.mm.md");
  expect(fs.fsSaveFileAs).toHaveBeenCalledWith(
    "/work/Plan.mm.md",
    "/work",
    mindMapStarter("Plan.mm.md"),
    null,
  );
  expect(open).toHaveBeenCalledWith("/work/Plan.mm.md");
});

it("shows a conflict without opening or adding a file", async () => {
  fs.fsSaveFileAs.mockRejectedValue(new Error("Already exists"));
  const open = await createMap();
  await screen.findByText(/Already exists/);
  expect(open).not.toHaveBeenCalled();
  expect(screen.queryByText("Plan.mm.md")).toBeNull();
});

it("refreshes an open panel only for its own Space root", async () => {
  fs.fsGlob.mockResolvedValueOnce({ hits: [], truncated: false })
    .mockResolvedValue({ hits: [{ rel: "hemat.mm.md" }], truncated: false });
  mount();
  await screen.findByText("No mind maps found.");
  window.dispatchEvent(new CustomEvent("tyller:mind-map-created", { detail: "/other" }));
  expect(fs.fsGlob).toHaveBeenCalledTimes(1);
  window.dispatchEvent(new CustomEvent("tyller:mind-map-created", { detail: "/work" }));
  await screen.findByText("hemat.mm.md");
});
