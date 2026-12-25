import { SettingsWindow } from "@/features/settings/SettingsWindow";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterAll, afterEach, expect, it, vi } from "vitest";
import { narrowPage } from "./narrow";

const bridge = vi.hoisted(() => ({
  listener: undefined as undefined | ((event: { payload: string }) => void),
  stop: vi.fn(),
}));
vi.mock("@/core/state", () => ({
  useTopic: () => ({ value: { revision: 1 } }),
}));
vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  isTauri: () => true,
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({
    listen: async (name: string, listener: typeof bridge.listener) => {
      expect(name).toBe("tyller:settings-tab");
      bridge.listener = listener;
      return bridge.stop;
    },
  }),
}));
vi.mock("@/app/WindowControls", () => ({ WindowControls: () => null }));
vi.mock("../AboutSection", () => ({ AboutSection: () => <h1>About</h1> }));
const themes = vi.hoisted(() => {
  let load = () => {};
  const loaded = new Promise<void>((resolve) => {
    load = resolve;
  });
  return { load, loaded };
});
vi.mock("../ThemesSection", async () => {
  await themes.loaded;
  return { ThemesSection: () => <h1>Themes</h1> };
});
vi.mock("../EditorSection", () => ({ EditorSection: () => <h1>Editor</h1> }));
vi.mock("../GeneralSection", () => ({
  GeneralSection: () => <h1>General</h1>,
}));

afterAll(themes.load);
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  window.history.replaceState(null, "", "/");
});

it("sends legacy assistant tabs to General and keeps native navigation and keyboard focus", async () => {
  window.history.replaceState(null, "", "/settings.html?tab=connections");
  const view = render(() => <SettingsWindow />);
  expect(
    view.getByRole("tab", { name: "General" }).getAttribute("aria-selected"),
  ).toBe("true");
  expect(view.queryByRole("tab", { name: "Models" })).toBeNull();
  expect(view.queryByRole("tab", { name: "Agents" })).toBeNull();
  expect(await view.findByRole("heading", { name: "General" })).toBeTruthy();

  bridge.listener?.({ payload: "about" });
  expect(await view.findByRole("heading", { name: "About" })).toBeTruthy();
  for (const legacy of ["agents", "models", "ai"]) {
    bridge.listener?.({ payload: legacy });
    expect(await view.findByRole("heading", { name: "General" })).toBeTruthy();
    expect(
      view.getByRole("tab", { name: "General" }).getAttribute("aria-selected"),
    ).toBe("true");
  }

  bridge.listener?.({ payload: "about" });
  expect(await view.findByRole("heading", { name: "About" })).toBeTruthy();
  bridge.listener?.({ payload: "unknown" });
  const about = view.getByRole("tab", { name: "About" });
  expect(about.getAttribute("aria-selected")).toBe("true");
  fireEvent.keyDown(about, { key: "Home" });
  expect(document.activeElement).toBe(
    view.getByRole("tab", { name: "General" }),
  );
  expect(await view.findByRole("heading", { name: "General" })).toBeTruthy();
  view.unmount();
  await vi.waitFor(() => expect(bridge.stop).toHaveBeenCalledOnce());
});

it("takes the focus from the page as an overlay and gives it back", () => {
  const terminal = document.body.appendChild(
    document.createElement("textarea"),
  );
  terminal.focus();
  const view = render(() => (
    <SettingsWindow initialTab="about" onClose={() => {}} />
  ));
  expect(document.activeElement).toBe(view.getByRole("tab", { name: "About" }));
  view.unmount();
  expect(document.activeElement).toBe(terminal);
  terminal.remove();
});

it.each([
  ["on the desktop", undefined],
  ["in /app", () => {}],
])(
  "counts keys from the focused tab while a section loads, %s",
  async (_place, onClose) => {
    const view = render(() => (
      <SettingsWindow initialTab="general" onClose={onClose} />
    ));
    expect(await view.findByRole("heading", { name: "General" })).toBeTruthy();
    const tab = (name: string) => view.getByRole("tab", { name });
    // Each key is an event of its own, as from a keyboard.
    const press = async (key: string) => {
      fireEvent.keyDown(document.activeElement as Element, { key });
      await new Promise((resolve) => setTimeout(resolve));
    };
    tab("General").focus();
    // Editor, then Themes, whose code has not arrived.
    await press("ArrowRight");
    await press("ArrowRight");
    expect(document.activeElement).toBe(tab("Themes"));
    await press("ArrowLeft");
    expect(document.activeElement).toBe(tab("Editor"));
    await press("End");
    await press("ArrowRight");
    expect(document.activeElement).toBe(tab("General"));
    await press("End");
    await press("Home");
    await press("ArrowRight");
    expect(document.activeElement).toBe(tab("Editor"));
    expect(await view.findByRole("heading", { name: "Editor" })).toBeTruthy();
    expect(tab("Editor").getAttribute("aria-selected")).toBe("true");
  },
);

it("shows the section as one menu button at phone width", async () => {
  narrowPage();
  const onClose = vi.fn();
  const view = render(() => (
    <SettingsWindow initialTab="general" onClose={onClose} />
  ));
  expect(view.queryByRole("tablist")).toBeNull();
  const button = await view.findByRole("button", { name: "General" });
  await vi.waitFor(() => expect(document.activeElement).toBe(button));
  fireEvent.click(button);
  flush();
  const about = await screen.findByRole("menuitemradio", { name: "About" });
  expect(screen.getAllByRole("menuitemradio")).toHaveLength(8);
  fireEvent.click(about);
  flush();
  expect(await view.findByRole("heading", { name: "About" })).toBeTruthy();
  expect(view.getByRole("button", { name: "About" })).toBeTruthy();
  view.getByRole("button", { name: "Close" }).click();
  expect(onClose).toHaveBeenCalledOnce();
});
