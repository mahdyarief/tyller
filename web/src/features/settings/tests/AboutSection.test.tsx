import { commands, type UpdaterStatus_Serialize } from "@/core/commands";
import { setRemoteContext } from "@/core/remoteWorkspace";
import { toast } from "@/ui/toast";
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { version as pageVersion } from "../../../../../package.json";
import { AboutSection } from "../AboutSection";
import { SettingsProvider } from "../SettingsForm";

const state = vi.hoisted(() => ({
  status: (): UpdaterStatus_Serialize => ({ kind: "idle" }),
  openUrl: vi.fn(async () => {}),
  getVersion: vi.fn(async () => "0.9.0"),
  getName: vi.fn(async () => "Tyller"),
  platform: vi.fn(() => "macos"),
}));
vi.mock("@/core/state", () => ({
  useTopic: (name: string) => ({
    get value() {
      return name === "settings" ? {} : { status: state.status() };
    },
  }),
}));
vi.mock("@/core/commands", () => ({
  commands: {
    updaterCheckNow: vi.fn(async () => null),
    updaterDownloadAndInstall: vi.fn(async () => null),
  },
}));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: state.getVersion,
  getName: state.getName,
}));
vi.mock("@tauri-apps/plugin-os", () => ({
  platform: state.platform,
  arch: () => "aarch64",
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: state.openUrl }));
afterEach(cleanup);
it("shows native metadata and follows each update status from the topic", async () => {
  const [status, setStatus] = createSignal<UpdaterStatus_Serialize>({
    kind: "idle",
  });
  state.status = status;
  const view = render(() => (
    <SettingsProvider>
      <AboutSection />
    </SettingsProvider>
  ));
  expect(await view.findByText("macOS · aarch64 · v0.9.0")).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Check for updates" }));
  expect(commands.updaterCheckNow).toHaveBeenCalledOnce();
  setStatus({ kind: "available", update: { version: "1.0", body: null } });
  flush();
  fireEvent.click(view.getByRole("button", { name: "Install v1.0" }));
  expect(commands.updaterDownloadAndInstall).toHaveBeenCalledOnce();
  setStatus({ kind: "downloading", downloaded: 37, contentLength: 100 });
  flush();
  expect(view.getByText("37%")).toBeTruthy();
  setStatus({ kind: "error", message: "Transport unavailable" });
  flush();
  expect(view.getByText("Transport unavailable")).toBeTruthy();
  setStatus({
    kind: "manual-available",
    info: {
      currentVersion: "0.9",
      version: "1.0",
      releaseUrl: "https://tyller.app/release",
      body: "",
      command: null,
    },
  });
  flush();
  fireEvent.click(view.getByRole("button", { name: "Update to v1.0" }));
  expect(state.openUrl).toHaveBeenCalledWith("https://tyller.app/release");
});

it("keeps the version and leaves the platform line empty when the OS plugin fails", async () => {
  state.platform.mockImplementationOnce(() => {
    throw new Error("Platform unavailable");
  });
  const view = render(() => (
    <SettingsProvider>
      <AboutSection />
    </SettingsProvider>
  ));
  await waitFor(() => expect(view.getAllByText("v0.9.0")).toHaveLength(2));
  expect(view.queryByText(/macOS/)).toBeNull();
  expect(view.queryByRole("alert")).toBeNull();
});

it("shows the page's version in a browser without asking the host", () => {
  state.getVersion.mockClear();
  state.getName.mockClear();
  const error = vi.spyOn(toast, "error");
  setRemoteContext({
    session: { id: "s", label: "remote-s" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "0".repeat(32),
  });
  try {
    const view = render(() => (
      <SettingsProvider>
        <AboutSection />
      </SettingsProvider>
    ));
    expect(view.getAllByText(`v${pageVersion}`)).toHaveLength(2);
    expect(state.getVersion).not.toHaveBeenCalled();
    expect(state.getName).not.toHaveBeenCalled();
    expect(error).not.toHaveBeenCalled();
  } finally {
    setRemoteContext(null);
  }
});
