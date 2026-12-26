import {
  type ResizeOutcome,
  TerminalResizeSync,
} from "@/features/terminal/lib/terminalResizeSync";
import type { GhosttyTerminalModelApi } from "../ghosttyTerminalModel";

/** `TerminalResizeSync` for a surface, which must not react to the damage its own fit causes. */
export class SurfaceResizeSync {
  private applyingFit = false;
  private readonly sync: TerminalResizeSync;

  constructor(
    model: GhosttyTerminalModelApi,
    notify: (cols: number, rows: number) => void,
  ) {
    this.sync = new TerminalResizeSync({
      model: {
        get cols() {
          return model.cols;
        },
        get rows() {
          return model.rows;
        },
        resize: (cols, rows) => {
          this.applyingFit = true;
          try {
            model.resize(cols, rows);
          } finally {
            this.applyingFit = false;
          }
        },
      },
      notify,
    });
  }

  /** The model is resizing right now. */
  get applying(): boolean {
    return this.applyingFit;
  }

  request(cols: number, rows: number): ResizeOutcome {
    return this.sync.request(cols, rows);
  }
}
