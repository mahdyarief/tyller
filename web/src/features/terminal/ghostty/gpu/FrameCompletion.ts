import { terminalWindowPresentation } from "@/core/windowPresentation";
import {
  GPU_COMPLETION_TIMEOUT_MS,
  LatencyTracker,
  toError,
  type WebGpuRuntimeSurface,
} from "./webGpuRuntimeTypes";

type FrameCompletionHooks = {
  readonly device: () => GPUDevice | null;
  /** The queue finished more frames. */
  readonly advanced: () => void;
  readonly failed: (error: Error) => void;
  readonly timedOut: () => void;
};

/** Counts the frames given to the queue and the ones it finished. */
export class FrameCompletion {
  submitted = 0;
  peakInFlight = 0;
  waits = 0;
  readonly latency = new LatencyTracker();
  private confirmed = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;
  /** First submission for each pane since it joined the window canvas. */
  private readonly pendingReveals = new Map<WebGpuRuntimeSurface, number>();
  private latestWait: { through: number; completion: Promise<unknown> } | null =
    null;

  constructor(
    /** The panes the runtime currently draws. */
    private readonly surfaces: ReadonlySet<WebGpuRuntimeSurface>,
    private readonly hooks: FrameCompletionHooks,
  ) {}

  get inFlight(): number {
    return this.submitted - this.confirmed;
  }

  /** A frame went to the queue; `revealed` are the panes it draws for the first time. */
  frameSubmitted(revealed: readonly WebGpuRuntimeSurface[]): void {
    this.peakInFlight = Math.max(this.peakInFlight, this.inFlight);
    for (const pane of revealed) this.pendingReveals.set(pane, this.submitted);
    // Batch ordinary updates behind one wait. A new pane needs confirmation
    // of this submission before its DOM background can step aside.
    if (!this.latestWait || revealed.length > 0) this.confirm();
    this.updateTimer();
  }

  forget(surface: WebGpuRuntimeSurface): void {
    this.updateTimer();
    this.pendingReveals.delete(surface);
  }

  /** The device is gone: nothing it was given will finish. */
  abandon(): void {
    this.pendingReveals.clear();
    // Frame numbers never restart. Late successes and failures from this
    // device are now at or below the confirmed frame and have no effect.
    this.latestWait = null;
    this.confirmed = this.submitted;
    this.updateTimer();
  }

  // A queue can stop completing without reporting device loss. Only real
  // progress renews the deadline, never additional output or pointer input.
  updateTimer(progress = false): void {
    const waiting =
      this.inFlight > 0 &&
      this.surfaces.size > 0 &&
      terminalWindowPresentation().visible;
    if (this.timer !== null && (progress || !waiting)) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    if (waiting && this.timer === null) {
      this.timer = setTimeout(() => {
        this.timer = null;
        if (terminalWindowPresentation().visible) this.hooks.timedOut();
      }, GPU_COMPLETION_TIMEOUT_MS);
    }
  }

  /** A queue completion covers every submission through this frame, including older waits. */
  confirm(): Promise<unknown> {
    const through = this.submitted;
    if (this.latestWait?.through === through) return this.latestWait.completion;
    const completion = this.hooks.device()?.queue.onSubmittedWorkDone();
    if (!completion) return Promise.resolve();
    this.waits += 1;
    this.latestWait = { through, completion };
    const issuedAt = performance.now();
    void completion.then(
      () => {
        if (through <= this.confirmed) return;
        this.latency.record(performance.now() - issuedAt);
        this.confirmed = through;
        if (this.latestWait?.through === through) this.latestWait = null;
        this.updateTimer(true);
        if (this.inFlight > 0 && !this.latestWait) this.confirm();
        this.hooks.advanced();
        if (this.pendingReveals.size === 0) return;
        for (const [pane, firstFrame] of this.pendingReveals) {
          if (firstFrame > through) continue;
          this.pendingReveals.delete(pane);
          pane.handleCanvasRevealed?.();
        }
      },
      (error: unknown) => {
        if (through <= this.confirmed) return;
        this.hooks.failed(toError(error));
      },
    );
    return completion;
  }
}
