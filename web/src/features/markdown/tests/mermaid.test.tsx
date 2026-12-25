import { MermaidPreview } from "@/features/markdown/MermaidPreview";
import { renderMarkdown } from "@/features/markdown/renderMarkdown";
import { toast } from "@/ui/toast";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mermaid = vi.hoisted(() => ({
  initialize: vi.fn(),
  render: vi.fn(),
}));
const clipboard = vi.hoisted(() => ({
  writeClipboardText: vi.fn(async () => {}),
}));
const png = vi.hoisted(() => ({
  canvasToPngBlob: vi.fn(async () => new Blob(["png"])),
  writePngClipboard: vi.fn(async () => "clipboard"),
  downloadBlob: vi.fn(),
}));
vi.mock("mermaid", () => ({ default: mermaid }));
vi.mock("@/core/textClipboard", () => clipboard);
vi.mock("@/features/markdown/lib/pngClipboard", () => png);
vi.mock("@/ui/toast", () => ({
  toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }),
}));

beforeEach(() => {
  mermaid.render.mockImplementation(async (_id: string, code: string) => {
    if (code.includes("bad")) throw new Error("Parse error\nline 2");
    return { svg: `<svg viewBox="0 0 10 10"><text>${code}</text></svg>` };
  });
});
afterEach(() => {
  cleanup();
  document.documentElement.classList.remove("dark");
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

function mountMarkdown(code: string) {
  const controller = new AbortController();
  const { fragment } = renderMarkdown(
    {
      type: "root",
      children: [
        {
          type: "element",
          tagName: "pre",
          children: [
            {
              type: "element",
              tagName: "code",
              properties: { className: ["language-mermaid"] },
              children: [{ type: "text", value: code }],
            },
          ],
        },
      ],
    },
    { path: "/a.md", boundary: "/", signal: controller.signal },
  );
  const body = document.body.appendChild(document.createElement("div"));
  body.append(fragment);
  return {
    body,
    close: () => {
      controller.abort();
      body.remove();
    },
  };
}

it("keeps the last good diagram while the source is broken", async () => {
  const [code, setCode] = createSignal("graph A");
  render(() => <MermaidPreview code={code()} />);
  expect(screen.getByText("Rendering diagram…")).toBeTruthy();
  await screen.findByText("graph A");
  setCode("bad");
  flush();
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toBe(
    "Diagram could not be rendered: Parse error · showing the last version that rendered",
  );
  expect(screen.getByText("graph A")).toBeTruthy();
  setCode(" ");
  flush();
  await screen.findByText("Empty diagram");
});

it("ignores a slow render that a newer one overtook", async () => {
  let finish = (_: { svg: string }) => {};
  mermaid.render.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const [code, setCode] = createSignal("old");
  render(() => <MermaidPreview code={code()} />);
  await vi.waitFor(() => expect(mermaid.render).toHaveBeenCalledTimes(1));
  setCode("new");
  flush();
  await screen.findByText("new");
  finish({ svg: "<svg><text>old</text></svg>" });
  await new Promise((resolve) => setTimeout(resolve));
  flush();
  expect(screen.queryByText("old")).toBeNull();
});

it("redraws when the theme changes", async () => {
  render(() => <MermaidPreview code="graph A" />);
  await screen.findByText("graph A");
  expect(mermaid.initialize.mock.lastCall?.[0].theme).toBe("default");
  document.documentElement.classList.add("dark");
  await vi.waitFor(() =>
    expect(mermaid.initialize.mock.lastCall?.[0].theme).toBe("dark"),
  );
});

it("opens the large view of a Markdown diagram and closes it", async () => {
  const { body, close } = mountMarkdown("graph A");
  expect(body.textContent).toContain("graph A");
  const expand = await screen.findByRole("button", { name: "Expand diagram" });
  fireEvent.click(expand);
  await screen.findByRole("button", { name: "Download diagram as PNG" });
  expect(screen.getByRole("dialog", { name: "Diagram" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Close diagram view" }));
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  fireEvent.keyDown(
    screen.getByRole("button", { name: "Diagram: open large view" }),
    { key: "Enter" },
  );
  fireEvent.keyDown(await screen.findByRole("dialog"), { key: "Escape" });
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  close();
});

it("shows the source of an invalid Markdown diagram", async () => {
  const { body, close } = mountMarkdown("bad");
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Diagram could not be rendered: Parse error",
  );
  expect(body.querySelector("pre")?.textContent).toBe("bad");
  close();
});

it("copies SVG and PNG, and downloads when images cannot be copied", async () => {
  vi.stubGlobal(
    "Image",
    class {
      onload = () => {};
      set src(_: string) {
        queueMicrotask(() => this.onload());
      }
    },
  );
  vi.stubGlobal("URL", {
    createObjectURL: () => "blob:x",
    revokeObjectURL: () => {},
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    fillRect: () => {},
    drawImage: () => {},
  } as never);
  render(() => <MermaidPreview code="graph A" />);
  const svg = await screen.findByRole("button", {
    name: "Copy diagram as SVG",
  });
  const copyPng = screen.getByRole<HTMLButtonElement>("button", {
    name: "Copy diagram as PNG",
  });
  const idle = () => {
    flush();
    expect(copyPng.disabled).toBe(false);
  };

  fireEvent.click(svg);
  flush();
  expect(copyPng.disabled).toBe(true);
  await vi.waitFor(() =>
    expect(toast.success).toHaveBeenLastCalledWith("Copied as SVG"),
  );
  await vi.waitFor(idle);

  fireEvent.click(copyPng);
  await vi.waitFor(() =>
    expect(toast.success).toHaveBeenLastCalledWith("Copied as PNG"),
  );
  await vi.waitFor(idle);

  png.writePngClipboard.mockRejectedValueOnce(new Error("no clipboard"));
  fireEvent.click(copyPng);
  await vi.waitFor(() =>
    expect(toast).toHaveBeenCalledWith(
      "Copied as PNG is not available here — downloaded diagram.png",
      { description: "no clipboard" },
    ),
  );
  expect(png.downloadBlob).toHaveBeenCalledWith(
    expect.any(Blob),
    "diagram.png",
  );
  await vi.waitFor(idle);

  clipboard.writeClipboardText.mockRejectedValueOnce(new Error("denied"));
  fireEvent.click(svg);
  await vi.waitFor(() =>
    expect(toast.error).toHaveBeenCalledWith("Copy failed", {
      description: "denied",
    }),
  );
});

it("uses flat panel colours and crisp strokes in the Mermaid SVG", async () => {
  render(() => <MermaidPreview code="flowchart LR" />);
  await screen.findByText("flowchart LR");
  expect(mermaid.initialize.mock.lastCall?.[0]).toMatchObject({
    look: "classic",
    securityLevel: "strict",
    themeCSS: expect.stringContaining("filter: none"),
    themeVariables: {
      primaryColor: "#f5f6f7",
      primaryBorderColor: "#147442",
      pie1: "#2f6bb5",
      xyChart: { plotColorPalette: expect.stringMatching(/^#2f6bb5,/) },
    },
  });
});
