import { afterEach, expect, it, vi } from "vitest";
import { readSessionPaste } from "../../ghostty/ghosttySessionInput";
import type { GhosttySession } from "../../ghostty/ghosttySessionTypes";
import { PasteQueue } from "../../ghostty/input/PasteQueue";

afterEach(() => {
  vi.useRealTimers();
});

it.each([true, false])(
  "allows a slow workspace save only for the same terminal (replaced %s)",
  async (replace) => {
    vi.useFakeTimers();
    const pasteImage = vi.fn(
      () =>
        new Promise<string>((done) =>
          setTimeout(() => done("'shot.png' "), 5000),
        ),
    );
    const target = {
      pty: { id: 7 },
      focused: true,
      services: { pasteImage },
    } as unknown as GhosttySession;
    const deliver = vi.fn();
    const queue = new PasteQueue();
    queue.read(deliver, readSessionPaste(target, Promise.resolve("")));
    await vi.advanceTimersByTimeAsync(4000);
    expect(deliver).not.toHaveBeenCalled();
    expect(pasteImage).toHaveBeenCalledExactlyOnceWith(7, undefined);
    if (replace) target.pty = null;
    await vi.advanceTimersByTimeAsync(2000);
    expect(deliver).toHaveBeenCalledExactlyOnceWith(
      replace ? null : "'shot.png' ",
    );
  },
);

it("preserves text without inspecting an image", async () => {
  const pasteImage = vi.fn();
  const target = {
    pty: { id: 7 },
    focused: true,
    services: { pasteImage },
  } as unknown as GhosttySession;
  expect(await readSessionPaste(target, Promise.resolve("text"))).toBe("text");
  expect(pasteImage).not.toHaveBeenCalled();
});
