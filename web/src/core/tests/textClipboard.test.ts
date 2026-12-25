// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  isTauri: false,
  writeText: vi.fn(async () => undefined),
}));

vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => native.isTauri,
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: native.writeText,
}));

import { writeClipboardText } from "../textClipboard";

function installCopyCommand(
  options: { result?: boolean; dispatch?: boolean; withData?: boolean } = {},
) {
  const setData = vi.fn();
  const exec = vi.fn(() => {
    if (options.dispatch ?? true) {
      const event = new Event("copy", { cancelable: true });
      if (options.withData ?? true)
        Object.assign(event, { clipboardData: { setData } });
      document.dispatchEvent(event);
    }
    return options.result ?? true;
  });
  Object.defineProperty(document, "execCommand", {
    configurable: true,
    value: exec,
  });
  return { setData, exec };
}

beforeEach(() => {
  native.isTauri = false;
  native.writeText.mockClear();
  vi.stubGlobal("navigator", {});
});

afterEach(() => {
  delete (document as unknown as { execCommand?: unknown }).execCommand;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("browser clipboard text", () => {
  it("falls back to the copy command when navigator.clipboard is missing", async () => {
    const { setData, exec } = installCopyCommand();
    const input = document.createElement("textarea");
    input.value = "hello world";
    document.body.append(input);
    input.focus();
    input.setSelectionRange(1, 5);
    await writeClipboardText("hello");
    expect(setData).toHaveBeenCalledWith("text/plain", "hello");
    expect(exec).toHaveBeenCalledWith("copy");
    expect(document.activeElement).toBe(input);
    expect(input.selectionStart).toBe(1);
    expect(input.selectionEnd).toBe(5);
    expect(native.writeText).not.toHaveBeenCalled();
    input.remove();
  });

  it("falls back when navigator.clipboard refuses the write", async () => {
    const writeText = vi.fn(async () => {
      throw new Error("denied");
    });
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    const { setData } = installCopyCommand();
    await writeClipboardText("refused");
    expect(writeText).toHaveBeenCalledWith("refused");
    expect(setData).toHaveBeenCalledWith("text/plain", "refused");
  });

  it("reports failure when execCommand returns false", async () => {
    const { setData } = installCopyCommand({ result: false });
    await expect(writeClipboardText("no")).rejects.toThrow(
      "Clipboard is unavailable",
    );
    expect(setData).toHaveBeenCalledWith("text/plain", "no");
    setData.mockClear();
    document.dispatchEvent(new Event("copy", { cancelable: true }));
    expect(setData).not.toHaveBeenCalled();
  });

  it("reports failure when the copy listener did not run", async () => {
    installCopyCommand({ result: true, dispatch: false });
    await expect(writeClipboardText("no")).rejects.toThrow(
      "Clipboard is unavailable",
    );
  });

  it("reports failure when the copy event has no clipboard data", async () => {
    installCopyCommand({ withData: false });
    await expect(writeClipboardText("no")).rejects.toThrow(
      "Clipboard is unavailable",
    );
  });

  it("leaves the native branch untouched", async () => {
    native.isTauri = true;
    const { exec } = installCopyCommand();
    await writeClipboardText("native text");
    expect(native.writeText).toHaveBeenCalledWith("native text");
    expect(exec).not.toHaveBeenCalled();
  });
});

it("is the only way a text goes to the clipboard", () => {
  // The plugin is refused to a browser, and plain HTTP has no navigator.clipboard.
  const sources = import.meta.glob<string>(
    ["/src/**/*.{ts,tsx}", "!/src/**/tests/**", "!/src/core/textClipboard.ts"],
    { query: "?raw", import: "default", eager: true },
  );
  expect(Object.keys(sources).length).toBeGreaterThan(100);
  const direct = Object.entries(sources).filter(([, code]) =>
    /clipboard\??\s*\.writeText\b|import \{[^}]*\bwriteText\b[^}]*\} from "@tauri-apps\/plugin-clipboard-manager"/.test(
      code,
    ),
  );
  expect(direct.map(([path]) => path)).toEqual([]);
});
