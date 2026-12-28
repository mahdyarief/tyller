// @vitest-environment jsdom

import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { sendInputMock } = vi.hoisted(() => ({ sendInputMock: vi.fn() }));
vi.mock("../api", () => ({ sendInput: sendInputMock }));
vi.mock("@/ui/toast", () => ({ toast: { error: vi.fn() } }));

import { ensureGhosttyBlocks } from "@/features/terminal/ghostty/ghosttyBlockSessions";
import {
  createRemoteTerminalFileDrop,
  focusRemoteTerminal,
  hasRemotePty,
  pasteRemoteCommand,
  registerRemotePty,
  setRemotePtyFocus,
  setRemotePtyModel,
  submitRemoteCommand,
} from "../terminal/remoteFileDrop";

describe("remote terminal file drop", () => {
  beforeEach(() => {
    sendInputMock.mockReset();
    sendInputMock.mockResolvedValue(undefined);
    document.body.innerHTML = "";
  });
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("updateTarget reports hit/miss and dropPath sends quoted paths to PTY", () => {
    const leaf = document.createElement("div");
    leaf.dataset.terminalDropLeaf = "9";
    document.body.appendChild(leaf);
    (document as any).elementFromPoint = () => leaf;
    registerRemotePty(9, { ptyId: 3, documentNonce: "nonce", session: "sess" });

    const drop = createRemoteTerminalFileDrop();
    expect(drop.updateTarget(5, 5)).toBe(true);
    flush();
    expect(drop.target()).toBe(9);

    const ok = drop.dropPath(["/tmp/a b.txt"], 5, 5);
    expect(ok).toBe(true);
    flush();
    expect(sendInputMock).toHaveBeenCalledTimes(1);
    const [ptyId, bytes, nonce, session] = sendInputMock.mock.calls[0] as [number, Uint8Array, string, string];
    expect(ptyId).toBe(3);
    expect(nonce).toBe("nonce");
    expect(session).toBe("sess");
    const text = new TextDecoder().decode(bytes);
    expect(text).toContain("'/tmp/a b.txt'");
  });

  it("dropPath returns false when no registered PTY", () => {
    const leaf = document.createElement("div");
    leaf.dataset.terminalDropLeaf = "77";
    document.body.appendChild(leaf);
    (document as any).elementFromPoint = () => leaf;

    const drop = createRemoteTerminalFileDrop();
    expect(drop.dropPath(["/tmp/x"], 1, 1)).toBe(false);
    flush();
    expect(sendInputMock).not.toHaveBeenCalled();
  });
});

describe("remote terminal submit and focus", () => {
  beforeEach(() => {
    sendInputMock.mockReset();
    sendInputMock.mockResolvedValue(undefined);
    document.body.innerHTML = "";
  });
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("submitRemoteCommand uses bracketed paste when mode 2004 active", () => {
    const model = { mode: (m: number) => m === 2004 };
    registerRemotePty(5, { ptyId: 7, documentNonce: "n", session: "s" });
    setRemotePtyModel(5, model as never);
    submitRemoteCommand(5, "line1\nline2");
    expect(sendInputMock).toHaveBeenCalledTimes(1);
    const [, bytes] = sendInputMock.mock.calls[0] as [number, Uint8Array];
    const text = new TextDecoder().decode(bytes);
    expect(text).toContain("\x1b[200~");
    expect(text).toContain("line1");
    expect(text).toContain("line2");
  });

  it("submitRemoteCommand sends raw lines when mode 2004 inactive", () => {
    const model = { mode: (_m: number) => false };
    registerRemotePty(6, { ptyId: 8, documentNonce: "n2", session: "s2" });
    setRemotePtyModel(6, model as never);
    submitRemoteCommand(6, "line1\nline2");
    expect(sendInputMock).toHaveBeenCalledTimes(1);
    const [, bytes] = sendInputMock.mock.calls[0] as [number, Uint8Array];
    const text = new TextDecoder().decode(bytes);
    expect(text).not.toContain("\x1b[200~");
    expect(text.endsWith("\r")).toBe(true);
  });

  it("submitRemoteCommand names the block before the shell gets the command", () => {
    registerRemotePty(7, { ptyId: 9, documentNonce: "n", session: "s" });
    const submitted = vi.fn();
    ensureGhosttyBlocks(7).controller = { mode: "prompt", submitted } as never;
    submitRemoteCommand(7, "ls");
    expect(submitted).toHaveBeenCalledExactlyOnceWith("ls");
    expect(submitted.mock.invocationCallOrder[0]).toBeLessThan(
      sendInputMock.mock.invocationCallOrder[0]!,
    );
  });

  it("pasteRemoteCommand sends nothing when bracketed paste is off", () => {
    registerRemotePty(15, { ptyId: 17, documentNonce: "n", session: "s" });
    expect(hasRemotePty(15)).toBe(true);
    expect(hasRemotePty(99)).toBe(false);
    setRemotePtyModel(15, { mode: () => false } as never);
    expect(pasteRemoteCommand(15, "line1\nline2")).toBe(false);
    expect(sendInputMock).not.toHaveBeenCalled();
  });

  it("pasteRemoteCommand pastes one bracketed paste without sending Enter", () => {
    registerRemotePty(15, { ptyId: 17, documentNonce: "n", session: "s" });
    setRemotePtyModel(15, {
      mode: (m: number) => m === 2004,
    } as never);
    expect(pasteRemoteCommand(15, "line1\nline2")).toBe(true);
    expect(sendInputMock).toHaveBeenCalledTimes(1);
    const [, pasted] = sendInputMock.mock.calls[0] as [number, Uint8Array];
    const text = new TextDecoder().decode(pasted);
    expect(text).toBe("\x1b[200~line1\rline2\x1b[201~");
    expect(text.endsWith("\r")).toBe(false);
    expect(pasteRemoteCommand(999, "hello")).toBe(false);
  });

  it("dropPath uses mode from model for both modes", () => {
    for (const active of [true, false]) {
      sendInputMock.mockReset();
      sendInputMock.mockResolvedValue(undefined);
      const leaf = document.createElement("div");
      leaf.dataset.terminalDropLeaf = String(active ? 11 : 12);
      document.body.appendChild(leaf);
      (document as any).elementFromPoint = () => leaf;
      const model = { mode: (_m: number) => active };
      registerRemotePty(active ? 11 : 12, {
        ptyId: active ? 101 : 102,
        documentNonce: "dn",
        session: "ss",
      });
      setRemotePtyModel(active ? 11 : 12, model as never);

      const drop = createRemoteTerminalFileDrop();
      const ok = drop.dropPath(["/tmp/p.txt"], 1, 1);
      expect(ok).toBe(true);
      const [, bytes] = sendInputMock.mock.calls[0] as [number, Uint8Array];
      const text = new TextDecoder().decode(bytes);
      if (active) expect(text).toContain("\x1b[200~");
      else expect(text).not.toContain("\x1b[200~");
    }
  });

  it("focusRemoteTerminal calls stored focus even before registration", () => {
    const focus = vi.fn();
    setRemotePtyFocus(99, focus);
    focusRemoteTerminal(99);
    expect(focus).toHaveBeenCalled();
  });

  it("focus survives ptyId change (re-registration preserves focus)", () => {
    const focus = vi.fn();
    registerRemotePty(7, { ptyId: 1, documentNonce: "n", session: "s" });
    setRemotePtyFocus(7, focus);
    // simulate ptyId change re-registration
    registerRemotePty(7, { ptyId: 2, documentNonce: "n", session: "s" });
    focusRemoteTerminal(7);
    expect(focus).toHaveBeenCalled();
  });

  it("cleanup releases model and focus maps when terminal is removed", () => {
    const focus = vi.fn();
    const dispose = registerRemotePty(55, { ptyId: 10, documentNonce: "n", session: "s" });
    setRemotePtyModel(55, { mode: (m: number) => m === 2004 } as never);
    setRemotePtyFocus(55, focus);
    focusRemoteTerminal(55);
    expect(focus).toHaveBeenCalledTimes(1);

    dispose();
    focusRemoteTerminal(55);
    expect(focus).toHaveBeenCalledTimes(1);

    const focus2 = vi.fn();
    registerRemotePty(55, { ptyId: 11, documentNonce: "n", session: "s" });
    focusRemoteTerminal(55);
    expect(focus2).not.toHaveBeenCalled();
    submitRemoteCommand(55, "hello");
    const [, bytes] = sendInputMock.mock.calls[0] as [number, Uint8Array];
    const text = new TextDecoder().decode(bytes);
    expect(text).not.toContain("\x1b[200~");
  });

  it("cleanup of old registration does not remove maps of re-registered terminal", () => {
    const focus1 = vi.fn();
    const dispose1 = registerRemotePty(56, { ptyId: 20, documentNonce: "n", session: "s" });
    setRemotePtyFocus(56, focus1);
    const focus2 = vi.fn();
    const dispose2 = registerRemotePty(56, { ptyId: 21, documentNonce: "n", session: "s" });
    setRemotePtyFocus(56, focus2);
    dispose1();
    focusRemoteTerminal(56);
    expect(focus2).toHaveBeenCalledTimes(1);
    expect(focus1).not.toHaveBeenCalled();
    dispose2();
  });
});
