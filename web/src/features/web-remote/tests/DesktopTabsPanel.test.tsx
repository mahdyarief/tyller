import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { emitTo } from "@tauri-apps/api/event";
import type { RemoteTab, TabsSnapshotController } from "@/web/tabs";
import { DesktopTabsPanel } from "../DesktopTabsPanel";

vi.mock("@tauri-apps/api/event", () => ({ emitTo: vi.fn() }));
vi.mock("@/web/terminal/RemoteTerminal", () => ({
  RemoteTerminal: (p: { ptyId: number; typing: boolean }) => (
    <span>
      PTY {p.ptyId} {p.typing ? "input" : "read only"}
    </span>
  ),
}));
const label = "remote-d1-t1";
function panel(tabs: RemoteTab[]) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => ({
      ok: true,
      json: async () => ({ grant: { input: true } }),
    })),
  );
  const tabsSnapshot = {
    snapshot: () => ({ version: 1, tabs }),
  } as TabsSnapshotController;
  render(() => (
    <DesktopTabsPanel
      activeSpaceId="b"
      myLabel={label}
      localTerminalTabs={[{ id: 2, title: "Local", spaceId: "a" }]}
      tabsSnapshot={tabsSnapshot}
    />
  ));
}
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});
it("excludes this browser and sends its terminal to main with the original space", () => {
  panel([{ id: 2, title: "Local", window: label, kind: "terminal" }]);
  expect(screen.getByText("No tabs open on other windows.")).toBeTruthy();
  fireEvent.click(screen.getByText("Send back"));
  expect(emitTo).toHaveBeenCalledExactlyOnceWith(
    "main",
    "remote:take-over-tab",
    { tabId: 2, targetWindow: "main", spaceId: "a", fromWindow: label },
  );
});
it("previews the active pane, takes it over and returns to the list", async () => {
  panel([
    {
      id: 1,
      title: "Shell",
      window: "space-a",
      kind: "terminal",
      panes: [
        { leafId: 3, ptyId: 7, active: false },
        { leafId: 4, ptyId: 8, active: true },
      ],
    },
  ]);
  fireEvent.click(screen.getByText("Shell"));
  expect(await screen.findByText("PTY 8 input")).toBeTruthy();
  fireEvent.click(screen.getByText("Take over"));
  expect(emitTo).toHaveBeenCalledWith("space-a", "remote:take-over-tab", {
    tabId: 1,
    targetWindow: label,
    spaceId: "b",
  });
  expect(await screen.findByText("Shell")).toBeTruthy();
  fireEvent.click(await screen.findByText("Take over"));
  expect(emitTo).toHaveBeenCalledTimes(2);
});
