import type { UpdaterStatus_Serialize } from "@/core/commands";
import { UpdaterNotice } from "@/features/updater/UpdaterNotice";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const commands = vi.hoisted(() => ({
  updaterDismiss: vi.fn().mockResolvedValue(null),
  updaterDownloadAndInstall: vi.fn().mockResolvedValue(null),
}));
const opener = vi.hoisted(() => ({ openUrl: vi.fn().mockResolvedValue(null) }));
vi.mock("@/core/commands", () => ({ commands }));
vi.mock("@tauri-apps/plugin-opener", () => opener);
vi.mock("@/core/state", () => ({ useTopic: () => topic }));
const remote = vi.hoisted(() => ({ isRemoteWorkspace: vi.fn(() => false) }));
vi.mock("@/core/remoteWorkspace", () => remote);

const [status, setStatus] = createSignal<UpdaterStatus_Serialize>({
  kind: "idle",
});
const topic = {
  get value() {
    return { status: status(), lastCheck: null };
  },
};

beforeEach(() => {
  vi.clearAllMocks();
  remote.isRemoteWorkspace.mockReturnValue(false);
  setStatus({ kind: "idle" });
  flush();
  vi.stubGlobal("navigator", {
    clipboard: { writeText: vi.fn().mockResolvedValue(undefined) },
  });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

async function showNotes(body: string) {
  setStatus({ kind: "available", update: { version: "1.1.0", body } });
  flush();
  render(() => <UpdaterNotice />);
  return screen.findByRole("dialog");
}

it("displays the v1.1.0 title, sections and individual bullets", async () => {
  // Published notes from the v1.1.0 latest.json manifest.
  const notes = `Tyller 1.1.0

Fixes
- Windows: the file manager no longer refuses folders with "directory is outside the authorized explorer root".
- Language servers: a server whose runtime (for example Node from nvm, fnm or Homebrew) is only on the interactive shell PATH now starts when the app is opened from Finder or the Dock. Applies to every built-in language server, on desktop and in the browser.
- Language servers: when a server fails to start, the message now says why (the server's own error, the first line of its error output, or its exit code) instead of always "The server did not initialize". An enabled server that is not installed is reported instead of stopping silently.
- The Agents button, sidebar entry, shortcut and palette command no longer appear when orchestration is off for the active Space.
- Closing the desktop window no longer ends Tyller while a paired /app page is open; it exits 60 seconds after the last page disconnects.
- Browser app on a phone: tapping the terminal now reaches the program, so buttons and choices drawn by terminal programs can be pressed.

Changes
- Reconnecting in the browser app is now a centred dialog over a dimmed page, in the style of the loading screen. It appears after one second without a connection and closes by itself when the connection is back.
- Loading screen: the Tyller mark and the progress bar are animated, and keep moving while the app loads. The desktop window now appears with the loading screen instead of staying hidden until the app is ready.

Releases
- A release now publishes fewer files: one SHA256SUMS file replaces the per-file checksum files, and the separate signature files are no longer attached (the updater reads signatures from latest.json).
- The release description is taken from the tag message.

Under the hood
- Source files are limited to 500 lines and follow one naming table, checked in CI (docs/contributing/code-standards.md). The codebase was split and renamed to match; duplicated helpers were merged.
- Rust code is formatted with cargo fmt, checked in CI.
- The main branch requires green CI before a merge.
`;
  const dialog = await showNotes(notes);
  expect(screen.getByText("Tyller 1.1.0").tagName).toBe("P");
  expect(
    Array.from(dialog.querySelectorAll("h3"), (h) => h.textContent),
  ).toEqual(["Fixes", "Changes", "Releases", "Under the hood"]);
  expect(
    screen.getAllByRole("list").map((list) => list.children.length),
  ).toEqual([6, 2, 2, 3]);
  expect(
    screen.getAllByRole("listitem").map((item) => item.textContent),
  ).toEqual(
    notes
      .split("\n")
      .filter((line) => line.startsWith("- "))
      .map((line) => line.slice(2)),
  );
});

it("shows a single line as plain text", async () => {
  const line = "See <strong>changes</strong> in the release.";
  await showNotes(line);
  expect(screen.getByText(line).tagName).toBe("P");
});

it("uses the default message for empty notes", async () => {
  await showNotes("");
  expect(screen.getByText("A new version is ready to install.")).toBeDefined();
});

it("allows dismissal again if the install request leaves the offer open", async () => {
  setStatus({ kind: "available", update: { version: "0.10.1", body: null } });
  flush();
  render(() => <UpdaterNotice />);
  const dialog = await screen.findByRole("dialog");
  expect(screen.getByRole("button", { name: "Close" })).toBeDefined();
  screen.getByRole("button", { name: "Install & restart" }).click();
  flush();
  expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
  fireEvent.keyDown(dialog, { key: "Escape" });
  expect(commands.updaterDismiss).not.toHaveBeenCalled();

  const close = await screen.findByRole("button", { name: "Close" });
  close.click();
  expect(commands.updaterDismiss).toHaveBeenCalledOnce();
});

it("only installs on confirmation and follows native download and restart states", async () => {
  render(() => <UpdaterNotice />);
  expect(screen.queryByRole("dialog")).toBeNull();
  setStatus({
    kind: "available",
    update: { version: "0.10.1", body: "Release notes" },
  });
  flush();
  await vi.dynamicImportSettled();
  flush();
  expect(
    await screen.findByRole("dialog", { name: "Tyller v0.10.1 is available" }),
  ).toBeDefined();
  expect(screen.getByText("Release notes")).toBeDefined();
  expect(commands.updaterDownloadAndInstall).not.toHaveBeenCalled();

  screen.getByRole("button", { name: "Install & restart" }).click();
  expect(commands.updaterDownloadAndInstall).toHaveBeenCalledOnce();
  setStatus({ kind: "downloading", downloaded: 4096, contentLength: null });
  flush();
  expect(
    (await screen.findByRole("progressbar")).getAttribute("aria-valuenow"),
  ).toBeNull();
  setStatus({ kind: "downloading", downloaded: 4096, contentLength: 8192 });
  flush();
  const dialog = screen.getByRole("dialog", { name: "Downloading update…" });
  expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
  expect(screen.getByText("50% — 4.0 KB")).toBeDefined();
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe(
    "50",
  );
  fireEvent.keyDown(dialog, { key: "Escape" });
  expect(commands.updaterDismiss).not.toHaveBeenCalled();
  setStatus({ kind: "ready" });
  flush();
  const installing = screen.getByRole("dialog", { name: "Installing update…" });
  expect(
    screen.getByText("Tyller will restart automatically after installation."),
  ).toBeDefined();
  expect(
    screen.queryByRole("button", { name: "Install & restart" }),
  ).toBeNull();
  expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
  fireEvent.keyDown(installing, { key: "Escape" });
  expect(commands.updaterDismiss).not.toHaveBeenCalled();
});

const manual = (command: string | null): UpdaterStatus_Serialize => ({
  kind: "manual-available",
  info: {
    version: "1.0.1",
    currentVersion: "1.0.0",
    body: "",
    releaseUrl: "https://github.com/mahdyarief/tyller/releases/tag/v1.0.1",
    command,
  },
});

it("shows a package install its command and opens the release only on click", async () => {
  setStatus(manual("npm install -g tyller@1.0.1"));
  flush();
  render(() => <UpdaterNotice />);
  expect(
    await screen.findByText("$ npm install -g tyller@1.0.1"),
  ).toBeDefined();
  screen.getByRole("button", { name: "Copy" }).click();
  await screen.findByRole("button", { name: "Copied" });
  expect(navigator.clipboard.writeText).toHaveBeenCalledWith(
    "npm install -g tyller@1.0.1",
  );
  expect(opener.openUrl).not.toHaveBeenCalled();
  screen.getByRole("button", { name: "Open release page" }).click();
  expect(opener.openUrl).toHaveBeenCalledWith(
    "https://github.com/mahdyarief/tyller/releases/tag/v1.0.1",
  );
  screen.getByRole("button", { name: "Later" }).click();
  expect(commands.updaterDismiss).toHaveBeenCalledOnce();
  expect(commands.updaterDownloadAndInstall).not.toHaveBeenCalled();
  setStatus({ kind: "idle" });
  flush();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("only tells a hand copy that an update exists", async () => {
  setStatus(manual(null));
  flush();
  render(() => <UpdaterNotice />);
  expect(
    await screen.findByRole("dialog", { name: "Tyller v1.0.1 is available" }),
  ).toBeDefined();
  expect(screen.queryByRole("button", { name: "Copy" })).toBeNull();
  expect(
    screen.getByRole("button", { name: "Open release page" }),
  ).toBeDefined();
});

it("shows the update in /app without the install it may not ask for", async () => {
  remote.isRemoteWorkspace.mockReturnValue(true);
  setStatus({ kind: "available", update: { version: "1.0.1", body: null } });
  flush();
  render(() => <UpdaterNotice />);
  expect(
    await screen.findByRole("dialog", { name: "Tyller v1.0.1 is available" }),
  ).toBeDefined();
  expect(
    screen.queryByRole("button", { name: "Install & restart" }),
  ).toBeNull();
  expect(screen.getByRole("button", { name: "Later" })).toBeDefined();
});
