// Review probe for Worker AM: copied into web/src/features/editor/tests/ to run, never committed.
import { commands as editorCommands } from "@/core/editorBindings";
import { FilePane } from "@/features/editor/FilePane";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("@/core/editorBindings", () => ({ commands: { fsSaveFileAs: vi.fn(), fsReadEditorFile: vi.fn(), fsSaveEditorFile: vi.fn() } }));
vi.mock("@/core/commands", () => ({ commands: {
  workspaceCommand: vi.fn().mockResolvedValue(null), assetGrant: vi.fn().mockResolvedValue("g"), assetRevoke: vi.fn().mockResolvedValue(null),
  fsCanonicalize: vi.fn((p: string) => Promise.resolve(p)), fsWatchAdd: vi.fn().mockResolvedValue(null), fsWatchRemove: vi.fn().mockResolvedValue(null),
  fsReadBinary: vi.fn().mockResolvedValue({ kind: "binary", content: btoa("x"), size: 1 }), fsPublishHtml: vi.fn().mockResolvedValue("http://x/"),
} }));
vi.mock("@/core/state", () => ({ useTopic: () => ({}) }));
vi.mock("@/features/editor/editorPreferences", () => ({ useEditorPreferences: () => () => ({}) }));
vi.mock("@/features/lsp/LspProvider", () => ({ createEditorLsp: () => ({ extension: () => null, saved() {} }) }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (p: string) => p, invoke: vi.fn() }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ listen: async () => () => {} }) }));
vi.mock("@/features/editor/lib/officeArchive", async (importOriginal) => ({ ...(await importOriginal<object>()), MAX_OFFICE_PREVIEW_BYTES: 1e7, validateOfficeArchive: () => {} }));
vi.mock("mammoth", () => ({ default: { convertToHtml: async () => ({ value: '<p>hello doc</p><a href="javascript:alert(1)">bad</a>' }) } }));
vi.mock("read-excel-file/browser", () => ({ default: async () => [{ sheet: "S", data: [["cell-a"]] }] }));
vi.mock("@/features/editor/CodeEditor", () => ({ SYNTAX_MAX_BYTES: Infinity,
  CodeEditor: (p: { content: string; onChange(v: string): void }) => <textarea aria-label="File editor" value={p.content} onInput={(e) => p.onChange(e.currentTarget.value)} /> }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });
const mount = (path: string, file: object) => {
  vi.mocked(editorCommands.fsReadEditorFile).mockResolvedValue({ file, version: { hash: "h", size: 1 } } as never);
  return render(() => <FilePane kind="editor" visible workspace={{ kind: "local" }} registerCapabilities={() => () => {}}
    tab={{ kind: "editor", id: 1, title: "f", path, cold: false, dirty: false, preview: false, overrideLanguage: null }} />);
};
it("docx shows content", async () => { mount("/r/a.docx", { kind: "binary", size: 1 }); await screen.findByText("hello doc", {}, { timeout: 3000 }); });
it("docx drops javascript links", async () => { const v = mount("/r/a.docx", { kind: "binary", size: 1 }); await screen.findByText("bad", {}, { timeout: 3000 }); expect(v.container.innerHTML).not.toContain("javascript:"); });
it("xlsx shows content", async () => { mount("/r/a.xlsx", { kind: "binary", size: 1 }); await screen.findByText("cell-a", {}, { timeout: 3000 }); });
it("svg edits survive Raw -> Rendered -> Raw", async () => {
  mount("/r/a.svg", { kind: "text", content: "<svg/>", mtime: 1, size: 6 });
  fireEvent.click(await screen.findByRole("button", { name: "Raw" }, { timeout: 10000 })); flush();
  fireEvent.input(await screen.findByRole("textbox", { name: "File editor" }, { timeout: 10000 }), { target: { value: "<svg>edited</svg>" } }); flush();
  fireEvent.click(screen.getByRole("button", { name: "Rendered" })); flush();
  fireEvent.click(screen.getByRole("button", { name: "Raw" })); flush();
  expect(((await screen.findByRole("textbox", { name: "File editor" }, { timeout: 10000 })) as HTMLTextAreaElement).value).toBe("<svg>edited</svg>");
});
