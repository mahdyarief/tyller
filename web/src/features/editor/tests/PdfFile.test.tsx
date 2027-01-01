import { FileMedia } from "@/features/editor/FileMedia";
import { showsPdf } from "@/features/editor/PdfFile";
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
const failed = vi.hoisted(() => vi.fn());
vi.mock("@/core/commands", () => ({
  commands: {
    assetGrant: vi.fn(async () => "grant"),
    assetRevoke: vi.fn(async () => null),
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `/scheme/asset/s1/${encodeURIComponent(path)}`,
  invoke,
}));
vi.mock("@/ui/toast", () => ({ toast: { error: failed } }));

const DESKTOP = "Mozilla/5.0 (X11; Linux x86_64) Chrome/150.0.0.0 Safari/537.36";
const ANDROID = "Mozilla/5.0 (Linux; Android 10; K) Chrome/150.0.0.0 Mobile Safari/537.36";
const FIREFOX = "Mozilla/5.0 (Android 15; Mobile; rv:150.0) Gecko/150.0 Firefox/150.0";
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 15_0 like Mac OS X) Version/15.0 Mobile/15E148 Safari/604.1";
const runtime = globalThis as { __TYLLER_REMOTE__?: boolean };

function browser(userAgent: string, pdfViewerEnabled?: boolean) {
  vi.stubGlobal("navigator", { userAgent, pdfViewerEnabled });
}
function open(name = "Laporan Q3 — final.pdf", size?: number) {
  return render(() => (
    <FileMedia kind="pdf" path={`/work/${name}`} size={size} workspace={null} active />
  ));
}

beforeEach(() => {
  runtime.__TYLLER_REMOTE__ = true;
});
afterEach(() => {
  cleanup();
  runtime.__TYLLER_REMOTE__ = undefined;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  invoke.mockReset();
  failed.mockReset();
});

it.each([
  ["a desktop browser with a viewer", DESKTOP, true, true],
  ["a desktop browser with its viewer off", DESKTOP, false, false],
  ["an old desktop browser that does not say", DESKTOP, undefined, true],
  ["Chrome on Android", ANDROID, false, false],
  ["a newer Chrome on Android that claims a viewer", ANDROID, true, false],
  ["Firefox on Android", FIREFOX, true, true],
  ["an old iPhone that does not say", IPHONE, undefined, false],
])("knows whether %s shows a PDF in the page", (_, agent, says, shows) => {
  browser(agent, says);
  expect(showsPdf()).toBe(shows);
});

it("keeps the PDF in the page where the browser can show it", async () => {
  browser(DESKTOP, true);
  const view = open();
  await vi.waitFor(() =>
    expect(view.container.querySelector("iframe")?.getAttribute("src")).toContain("?token=grant"),
  );
  expect(view.queryByRole("link")).toBeNull();
});

it("keeps the PDF in the page in a desktop window", async () => {
  runtime.__TYLLER_REMOTE__ = undefined;
  browser(DESKTOP, false);
  const view = open();
  await vi.waitFor(() => expect(view.container.querySelector("iframe")).toBeTruthy());
});

it("offers the file to open or download where the browser cannot show it", async () => {
  browser(ANDROID, false);
  const name = "Laporan Q3 — final.pdf";
  const view = open(name, 2048);
  const link = await view.findByRole("link", { name: `Open ${name}` });
  expect(view.container.querySelector("iframe")).toBeNull();
  expect(view.getByRole("region", { name }).textContent).toContain("2.0 KB");
  expect(link.getAttribute("href")).toBe(
    `/scheme/asset/s1/${encodeURIComponent(`/work/${name}`)}?token=grant`,
  );
  expect(link.getAttribute("target")).toBe("_blank");
  expect(link.className).toContain("hit-area");

  const button = view.getByRole("button", { name: `Download ${name}` });
  expect(button.className).toContain("hit-area");
  const saved: string[] = [];
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
    this: HTMLAnchorElement,
  ) {
    saved.push(this.download, this.getAttribute("href") ?? "");
  });
  invoke.mockResolvedValueOnce({ token: "t1", name, kind: "file" });
  fireEvent.click(button);
  await vi.waitFor(() =>
    expect(saved).toEqual([name, `/api/app/download/t1/${encodeURIComponent(name)}`]),
  );
  expect(invoke).toHaveBeenCalledWith("fs_download_grant", {
    paths: [`/work/${name}`],
    workspace: undefined,
  });

  invoke.mockRejectedValueOnce("access denied");
  fireEvent.click(button);
  await vi.waitFor(() =>
    expect(failed).toHaveBeenCalledWith("Download failed", { description: "access denied" }),
  );
});
