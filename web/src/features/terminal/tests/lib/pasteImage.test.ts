import { describe, expect, it, vi } from "vitest";
import { imageArgument, pasteClipboardImage } from "../../lib/pasteImage";

const posix = () => "posix" as const;

describe("pasteClipboardImage", () => {
  it("saves through the injected port and returns the quoted path", async () => {
    const save = vi.fn(async () => "/tmp/shot.png");
    await expect(pasteClipboardImage(save, posix)).resolves.toBe(
      "'/tmp/shot.png' ",
    );
    expect(save).toHaveBeenCalledTimes(1);
  });

  it("quotes simple paths too and refuses cmd expansion", () => {
    expect(imageArgument("C:\\a.png", "cmd")).toBe('"C:\\a.png" ');
    expect(imageArgument("C:\\a.png", "powershell")).toBe("'C:\\a.png' ");
    expect(imageArgument("/mnt/c/a.png", "posix")).toBe("'/mnt/c/a.png' ");
    expect(() => imageArgument("%TEMP%/a.png", "cmd")).toThrow();
  });

  it("returns null when the clipboard holds no image", async () => {
    await expect(
      pasteClipboardImage(vi.fn(async () => null), posix),
    ).resolves.toBeNull();
  });

  it("returns null and reports when the save fails", async () => {
    const report = vi.fn();
    const save = vi.fn(async () => {
      throw new Error("boom");
    });
    await expect(pasteClipboardImage(save, posix, report)).resolves.toBeNull();
    expect(report).toHaveBeenCalledTimes(1);
  });

  it("rejects empty and control-character paths", async () => {
    await expect(
      pasteClipboardImage(vi.fn(async () => ""), posix),
    ).resolves.toBeNull();
    await expect(
      pasteClipboardImage(vi.fn(async () => "/tmp/a\nb.png"), posix),
    ).resolves.toBeNull();
    await expect(
      pasteClipboardImage(vi.fn(async () => "/tmp/a\rb.png"), posix),
    ).resolves.toBeNull();
  });

  it("falls back to the platform dialect when the shell's is unknown", async () => {
    const save = vi.fn(async () => "/tmp/a b.png");
    const quoted = await pasteClipboardImage(save, () => null);
    expect(quoted).toContain("/tmp/a b.png");
    expect(quoted?.endsWith(" ")).toBe(true);
  });
});
