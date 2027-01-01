import { OrderedInput } from "@/core/OrderedInput";
import { afterEach, expect, it, vi } from "vitest";

afterEach(() => {
  vi.useRealTimers();
});
it.each(["cancel", "timeout", "failure"])(
  "drops dependent Enter on %s",
  async (kind) => {
    vi.useFakeTimers();
    const error = vi.fn();
    const input = new OrderedInput(error);
    const send = vi.fn(() => true);
    let finish!: (text: string | null) => void;
    input.read(
      () =>
        new Promise((done) => {
          finish = done;
        }),
      send,
    );
    input.after(() => send());
    if (kind === "cancel") input.cancel();
    if (kind === "timeout") await vi.advanceTimersByTimeAsync(60_000);
    finish(kind === "failure" ? null : "late");
    await Promise.resolve();
    expect(send).not.toHaveBeenCalled();
    expect(input.pending).toBe(false);
    expect(error).toHaveBeenCalledTimes(kind === "timeout" ? 1 : 0);
  },
);
