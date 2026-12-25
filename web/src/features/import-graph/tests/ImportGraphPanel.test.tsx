import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import ImportGraphPanel from "../ImportGraphPanel";

const fs = vi.hoisted(() => ({
  fsGlob: vi.fn(),
  fsReadFile: vi.fn(),
  fsCreateFile: vi.fn(),
  fsWriteFile: vi.fn(),
}));
vi.mock("@/core/commands", () => ({ commands: fs }));

const files: Record<string, string> = {
  "src/a.ts": 'import "./b";',
  "src/b.ts": 'import "./a";',
};

function setupFs() {
  fs.fsGlob.mockResolvedValue({
    hits: [
      { path: "/work/src/a.ts", rel: "src/a.ts" },
      { path: "/work/src/b.ts", rel: "src/b.ts" },
      { path: "/work/node_modules/x.js", rel: "node_modules/x.js" },
    ],
    truncated: false,
  });
  fs.fsReadFile.mockImplementation((path: string) => {
    if (path.endsWith("tsconfig.json") || path.endsWith("jsconfig.json"))
      return Promise.reject(new Error("missing"));
    const rel = path.replace(/^\/work\//, "");
    const content = files[rel];
    return content === undefined
      ? Promise.resolve({ kind: "binary", size: 10 })
      : Promise.resolve({
          kind: "text",
          content,
          size: content.length,
          mtime: 1,
        });
  });
  fs.fsCreateFile.mockResolvedValue(null);
  fs.fsWriteFile.mockResolvedValue(42);
}

afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

async function waitReady() {
  await vi.waitFor(() => {
    expect(screen.queryByText("Analyzing…")).toBeNull();
    expect(screen.getByRole("button", { name: "src/a.ts" })).toBeTruthy();
  });
}

it("shows dependencies and importers and opens a file on node click", async () => {
  setupFs();
  const open = vi.fn();
  render(() => <ImportGraphPanel root="/work" onOpen={open} />);
  await waitReady();
  expect(screen.getByLabelText("Analysis limits").textContent).toContain(
    "Ignored: node_modules",
  );
  expect(screen.getByText("Imports (1)")).toBeTruthy();
  expect(screen.getByText("Imported by (1)")).toBeTruthy();
  fireEvent.click(screen.getAllByRole("button", { name: "src/b.ts" })[0]);
  expect(open).toHaveBeenCalledWith("/work/src/b.ts");
  expect(await screen.findByText("Imports (1)")).toBeTruthy();
});

it("exports a Mermaid file without overwriting an existing one", async () => {
  setupFs();
  render(() => <ImportGraphPanel root="/work" onOpen={() => {}} />);
  await waitReady();
  fireEvent.click(screen.getByRole("button", { name: "Export .mmd" }));
  await vi.waitFor(() =>
    expect(fs.fsWriteFile).toHaveBeenCalledWith(
      "/work/import-graph.mmd",
      expect.stringContaining("graph LR"),
      null,
      null,
    ),
  );
  expect(fs.fsCreateFile).toHaveBeenCalledWith("/work/import-graph.mmd", null);

  vi.clearAllMocks();
  setupFs();
  fs.fsCreateFile.mockRejectedValue(new Error("Already exists"));
  fireEvent.click(screen.getByRole("button", { name: "Export .mmd" }));
  await vi.waitFor(() =>
    expect(screen.getByRole("alert").textContent).toContain("Already exists"),
  );
  expect(fs.fsWriteFile).not.toHaveBeenCalled();
});

it("drops stale index results when the workspace changes", async () => {
  setupFs();
  let resolveOld: (value: unknown) => void = () => {};
  fs.fsGlob.mockImplementation((_pattern: string, root: string) => {
    if (root === "/old")
      return new Promise((resolve) => (resolveOld = resolve));
    return Promise.resolve({
      hits: [{ path: "/new/next.ts", rel: "next.ts" }],
      truncated: true,
    });
  });
  fs.fsReadFile.mockImplementation((path: string) => {
    if (path.endsWith(".json")) return Promise.reject(new Error("missing"));
    if (path === "/old/stale.ts") {
      return Promise.resolve({
        kind: "text",
        content: "",
        size: 0,
        mtime: 1,
      });
    }
    return Promise.resolve({
      kind: "text",
      content: 'import "./toolarge";',
      size: 20,
      mtime: 1,
    });
  });
  const [root, setRoot] = createSignal("/old");
  const open = vi.fn();
  render(() => <ImportGraphPanel root={root()} onOpen={open} />);
  await vi.waitFor(() => expect(resolveOld).toBeTruthy());
  setRoot("/new");
  await vi.waitFor(() =>
    expect(screen.getByRole("button", { name: "next.ts" })).toBeTruthy(),
  );
  resolveOld({
    hits: [{ path: "/old/stale.ts", rel: "stale.ts" }],
    truncated: false,
  });
  await vi.waitFor(() =>
    expect(screen.getByLabelText("Analysis limits").textContent).toContain(
      "Showing the first 2000 files only.",
    ),
  );
  expect(screen.queryByRole("button", { name: "stale.ts" })).toBeNull();
});
