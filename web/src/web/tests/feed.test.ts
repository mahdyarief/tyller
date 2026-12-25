import { describe, expect, it, vi } from "vitest";
import { RemoteTerminalFeed } from "../terminal/feed";

function fakeTerminal() {
  return { write: vi.fn(), resize: vi.fn(), clear: vi.fn() };
}

const b64 = (s: string) => btoa(s);

describe("RemoteTerminalFeed", () => {
  it("snapshot resets (explicit baseline) then data appends in order", () => {
    const term = fakeTerminal();
    const feed = new RemoteTerminalFeed(term);
    feed.snapshot("1", b64("hello"));
    expect(term.clear).toHaveBeenCalledTimes(1);
    expect(Array.from(term.write.mock.calls[1][0] as Uint8Array)).toEqual(Array.from(new TextEncoder().encode("hello")));
    feed.data("2", b64(" world"));
    expect(term.clear).toHaveBeenCalledTimes(1);
    expect(feed.sequence).toBe(2);
  });

  it("reconnect replay (data only) never resets", () => {
    const term = fakeTerminal();
    const feed = new RemoteTerminalFeed(term);
    feed.snapshot("1", b64("a"));
    feed.data("2", b64("b"));
    feed.data("3", b64("c"));
    expect(term.clear).toHaveBeenCalledTimes(1);
    expect(term.write).toHaveBeenCalledTimes(4);
  });

  it("replaying flag is true during writes and false after", () => {
    const seen: boolean[] = [];
    let feedRef: RemoteTerminalFeed;
    const term = {
      write: () => seen.push(feedRef!.replaying),
      resize: () => undefined,
      clear: () => undefined,
    };
    feedRef = new RemoteTerminalFeed(term);
    feedRef.data("5", b64("x"));
    expect(seen).toEqual([true]);
    expect(feedRef.replaying).toBe(false);
  });

  it("meta resize is deduped; exit is respected", () => {
    const term = fakeTerminal();
    const feed = new RemoteTerminalFeed(term);
    feed.meta({ cols: 100, rows: 30, truncated: true, theme: null });
    expect(term.resize).toHaveBeenCalledWith(100, 30);
    feed.meta({ cols: 100, rows: 30, truncated: true, theme: null });
    expect(term.resize).toHaveBeenCalledTimes(1);
    expect(feed.truncated).toBe(true);
    feed.exit({ code: 0 });
    expect(feed.exited).toEqual({ code: 0 });
  });

  it("sequence falls back when Last-Event-ID is absent", () => {
    const feed = new RemoteTerminalFeed(fakeTerminal());
    feed.data(null, b64("x"));
    expect(feed.sequence).toBe(0);
    feed.data("7", b64("y"));
    expect(feed.sequence).toBe(7);
  });
});
