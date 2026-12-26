import { consume, type GhosttyInputControllerOptions } from "./inputTypes";
import {
  cursorKeySequence,
  DEFAULT_SCROLL_SPEED,
  MAX_WHEEL_REPORTS_PER_EVENT,
  MODE_ALTERNATE_SCROLL,
  MODE_CURSOR_KEYS,
  WheelAccumulator,
  wheelLines,
  wheelRoute,
  wheelUnits,
} from "./terminalWheel";

/** Turns wheel events into scrollback movement, cursor keys or mouse reports. */
export class WheelInput {
  private readonly wheel = new WheelAccumulator();

  constructor(
    private readonly options: GhosttyInputControllerOptions,
    private readonly sendKeys: (sequence: string) => void,
    private readonly reportMouse: (
      event: WheelEvent,
      up: boolean,
      times: number,
    ) => void,
  ) {}

  reset(): void {
    this.wheel.reset();
  }

  readonly handle = (event: WheelEvent): void => {
    if (!Number.isFinite(event.deltaY) || event.deltaY === 0) return;
    const { model } = this.options;
    const modes = model.modes();
    const route = wheelRoute({
      mouseTracking: modes.mouseTracking,
      shiftKey: event.shiftKey,
      alternateScreen: modes.alternateScreen,
      alternateScroll:
        modes.alternateScreen && model.mode(MODE_ALTERNATE_SCROLL),
    });
    const lines = wheelLines(
      event.deltaY,
      event.deltaMode,
      this.options.cellSize().height,
      model.rows,
      this.options.scrollSpeed?.() ?? DEFAULT_SCROLL_SPEED,
    );

    if (route === "scrollback") {
      if (model.scrollPosition().history === 0) {
        this.wheel.reset();
        return;
      }
      const whole = this.wheel.push(route, wheelUnits(route, lines));
      if (whole !== 0) model.scrollBy(whole);
      consume(event);
      return;
    }

    consume(event);
    const count = this.wheel.push(
      route,
      wheelUnits(route, lines),
      MAX_WHEEL_REPORTS_PER_EVENT,
    );
    if (count === 0) return;
    const times = Math.abs(count);
    if (route === "arrows") {
      if (model.nativeInput) {
        model.nativeInput({ kind: "arrows", up: count < 0, times });
        return;
      }
      const sequence = cursorKeySequence(
        count < 0 ? "up" : "down",
        model.mode(MODE_CURSOR_KEYS),
      );
      this.sendKeys(sequence.repeat(times));
      return;
    }
    this.reportMouse(event, count < 0, times);
  };
}
