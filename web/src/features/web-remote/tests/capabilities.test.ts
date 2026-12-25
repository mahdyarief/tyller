import { appCapabilities } from "@/features/web-remote/capabilities";
import { describe, expect, it } from "vitest";

describe("appCapabilities", () => {
  it("native: every desktop control is on", () => {
    expect(appCapabilities({ native: true, remote: false })).toEqual({
      native: true,
      remote: false,
      palette: true,
      settings: true,
      ai: true,
      newEditor: true,
      gitGraph: true,
      shellPicker: true,
      splitPanes: true,
      openFile: "native",
      sourceControl: "native",
      folderPicker: "native",
      resources: "native",
      spaces: { create: true, rename: true, reorder: true, remove: true },
      monitorSwitch: false,
    });
  });

  it("remote: only space create/rename/reorder, scoped reads, monitor switch", () => {
    expect(appCapabilities({ native: false, remote: true })).toEqual({
      native: false,
      remote: true,
      palette: false,
      settings: false,
      ai: false,
      newEditor: false,
      gitGraph: false,
      shellPicker: false,
      splitPanes: false,
      openFile: "readonly",
      sourceControl: "readonly",
      folderPicker: "browser",
      resources: "scoped",
      spaces: { create: true, rename: true, reorder: true, remove: true },
      monitorSwitch: true,
    });
  });

  it("a desktop webview missing isTauri() still keeps the desktop surfaces", () => {
    const caps = appCapabilities({ native: false, remote: false });
    expect(caps.palette).toBe(true);
    expect(caps.sourceControl).toBe("native");
    expect(caps.spaces.remove).toBe(true);
    expect(caps.monitorSwitch).toBe(false);
  });
});
