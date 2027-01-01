import { createTerminalActivity } from "@/features/terminal/remote";
import { createRoot, flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { RemoteActivity } from "../terminal/remoteActivity";

const encode = (value: string) => new TextEncoder().encode(value);
const osc = (value: string) => encode(`\x1b]${value}\x07`);

function setup() {
  const activity = createRoot((dispose) => ({
    ...createTerminalActivity(),
    dispose,
  }));
  const notify = vi.spyOn(activity, "notify");
  const enabled = vi.fn(() => true);
  const observer = new RemoteActivity(activity, enabled);
  return { activity, notify, observer, enabled };
}

describe("remote terminal activity", () => {
  it("distinguishes a standalone BEL, ST, ConEmu progress and notifications", () => {
    const { activity, observer, notify } = setup();
    try {
      for (const byte of encode(
        "\x07\x1b]9;build\x1b\\\x1b]9;4;1;46\x07\x1b]777;notify;test;done\x07",
      ))
        observer.push(Uint8Array.of(byte));
      flush();
      expect(notify.mock.calls).toEqual([["Bell"], ["build"], ["test · done"]]);
      expect(activity.progress()).toEqual({ state: "normal", percent: 46 });
      observer.push(osc("133;D;0"));
      flush();
      expect(activity.progress()).toBeNull();
    } finally {
      activity.dispose();
    }
  });

  it("combines bounded Kitty parts, ignores agent markers, unsupported actions and oversized payloads", () => {
    const { activity, observer, notify, enabled } = setup();
    try {
      observer.push(osc("99;i=1:d=0;Build"));
      observer.push(osc(`99;i=1:p=body:e=1;${btoa("done")}`));
      observer.push(osc("99;p=buttons;open"));
      observer.push(osc("777;notify;Terax;working"));
      observer.push(osc(`9;${"a".repeat(2049)}`));
      observer.push(osc("52;c;QQ=="));
      observer.push(encode("\x1b_Gabc\x07\x1b\\"));
      enabled.mockReturnValue(false);
      observer.push(encode("\x07"));
      observer.push(osc("9;duplicate"));
      expect(notify.mock.calls).toEqual([["Build · done"]]);
    } finally {
      activity.dispose();
    }
  });

  it("sanitizes labels, rate limits bursts, and clears partial sequences on reconnect", () => {
    const { activity, observer } = setup();
    try {
      observer.push(osc("2;name\u202e"));
      for (let i = 0; i < 7; i++) observer.push(osc(`9;build ${i}`));
      flush();
      expect(activity.title()).toBe("name");
      expect(activity.note()).toBe("build 4");
      observer.push(encode("\x1b]2;stale"));
      observer.reset();
      observer.push(encode("\x1b\\"));
      flush();
      expect(activity.title()).toBe("");
      expect(activity.note()).toBe("");
    } finally {
      activity.dispose();
    }
  });
});
