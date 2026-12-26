import type { FramePlan } from "@/features/terminal/ghostty/SurfaceFramePacer";
import { requestTerminalFrame } from "@/features/terminal/ghostty/terminalAnimationFrame";

type FrameClockHooks = {
  /** A sleep ended: plan again. */
  readonly wake: () => void;
  readonly frame: (frameAt: number) => void;
};

/** The one pending frame: an animation frame, or a sleep until one is worth asking for. */
export class FrameClock {
  wakeups = 0;
  private cancelAnimation: (() => void) | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private timerDueAt = 0;

  constructor(private readonly hooks: FrameClockHooks) {}

  get framePending(): boolean {
    return this.cancelAnimation !== null;
  }

  get scheduled(): boolean {
    return this.cancelAnimation !== null || this.timer !== null;
  }

  follow(plan: FramePlan, now: number): void {
    if (plan.kind === "idle") return;
    if (this.timer !== null) {
      // A pane that turns dirty while the page sleeps for a later deadline (a background tick)
      // must not wait for that sleep: keep it only if it already ends in time.
      if (plan.kind === "wait" && now + plan.delayMs >= this.timerDueAt - 0.5)
        return;
      this.cancel();
    }
    if (plan.kind === "wait") {
      // Sleep until a callback requested then lands on a vsync that can serve the deadline.
      this.timerDueAt = now + plan.delayMs;
      this.timer = setTimeout(() => {
        this.timer = null;
        this.wakeups += 1;
        this.hooks.wake();
      }, plan.delayMs);
      return;
    }
    this.cancelAnimation = requestTerminalFrame((frameAt) => {
      this.cancelAnimation = null;
      this.hooks.frame(frameAt);
    });
  }

  cancel(): void {
    this.cancelAnimation?.();
    this.cancelAnimation = null;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }
}
