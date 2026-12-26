import type { GhosttyTerminalModelApi } from "@/features/terminal/ghostty/ghosttyTerminalModel";

// ---------------------------------------------------------------------------------------------
// Ink / Claude-Code-like output generator
// ---------------------------------------------------------------------------------------------

const SPINNER = ["·", "✢", "✳", "✶", "✻", "✽"];
const WORDS = (
  "the renderer presents damaged rows through a shared atlas while hidden panes keep parsing " +
  "output without allocating presentation buffers and agents keep streaming tokens into scrollback"
).split(" ");
const REGION_LINES = 12;
const ERASE_REGION = "\x1b[2K\x1b[1A".repeat(REGION_LINES) + "\x1b[2K\x1b[G";
const encoder = new TextEncoder();

const clip = (text: string, width: number) => {
  const glyphs = Array.from(text);
  return glyphs.length <= width ? text : glyphs.slice(0, width).join("");
};

type DriverStats = {
  renders: number;
  bytes: number;
  writeMs: number;
  lagSumMs: number;
  lagMaxMs: number;
  lagSamples: number;
};
export const driverStats: DriverStats = {
  renders: 0,
  bytes: 0,
  writeMs: 0,
  lagSumMs: 0,
  lagMaxMs: 0,
  lagSamples: 0,
};

/**
 * Mimics an Ink application: every render erases the previous 12-line dynamic region with
 * cursor-up + erase-line, then rewrites it. Content is identical between renders apart from the
 * spinner glyph and the partially streamed token line; completed token lines are flushed above
 * the region into scrollback, exactly where Ink's <Static> output lands.
 */
export class InkAgent {
  private spinner = 0;
  private stream = "";
  private rendered = false;
  private seed: number;
  private timers = new Set<ReturnType<typeof setTimeout>>();
  private running = false;

  constructor(
    private readonly model: GhosttyTerminalModelApi,
    seed: number,
  ) {
    this.seed = seed * 2654435761;
  }

  private random(): number {
    this.seed = (Math.imul(this.seed, 1664525) + 1013904223) >>> 0;
    return this.seed / 0x100000000;
  }

  private nextTokens(chars: number): string {
    let text = "";
    while (text.length < chars) text += `${WORDS[Math.floor(this.random() * WORDS.length)]} `;
    return text.slice(0, chars);
  }

  private region(width: number): string {
    const dim = (text: string) => `\x1b[90m${clip(text, width)}\x1b[0m`;
    const lines = [
      dim("─".repeat(width)),
      `\x1b[38;5;209m${SPINNER[this.spinner % SPINNER.length]}\x1b[0m \x1b[38;5;209mThinking…\x1b[0m ${dim("(esc to interrupt · ctrl+t to show todos)")}`,
      "",
      `\x1b[38;5;75m●\x1b[0m ${clip(this.stream, width - 3)}`,
      "",
      `  ${dim("⎿")}  \x1b[32m☒\x1b[0m ${clip("Read renderer sources and window policy", width - 8)}`,
      `     \x1b[32m☒\x1b[0m ${clip("Add occlusion and agent workloads to the lab", width - 8)}`,
      `     \x1b[1m☐\x1b[0m ${clip("Capture baseline footprint, CPU and energy", width - 8)}`,
      `     ☐ ${clip("Compare candidate against the baseline report", width - 8)}`,
      dim(`╭${"─".repeat(Math.max(0, width - 2))}╮`),
      `\x1b[90m│\x1b[0m > ${clip('Try "fix the failing test"', width - 6).padEnd(Math.max(0, width - 6))} \x1b[90m│\x1b[0m`,
      dim(`╰${"─".repeat(Math.max(0, width - 2))}╯`),
    ];
    return `${lines.join("\r\n")}\r\n`;
  }

  /** One Ink render. `token` appends streamed text; otherwise only the spinner advances. */
  render(token: boolean): void {
    const width = Math.max(40, this.model.cols - 1);
    if (token) this.stream += this.nextTokens(40);
    else this.spinner++;
    let output = this.rendered ? ERASE_REGION : "";
    if (this.stream.length >= width - 6) {
      output += `\x1b[38;5;75m●\x1b[0m ${clip(this.stream, width - 3)}\r\n`;
      this.stream = "";
    }
    output += this.region(width);
    this.rendered = true;
    const bytes = encoder.encode(output);
    const start = performance.now();
    try {
      this.model.write(bytes);
    } finally {
      driverStats.writeMs += performance.now() - start;
      driverStats.renders++;
      driverStats.bytes += bytes.byteLength;
    }
  }

  start(spinnerMs: number, tokenMs: number, offsetMs: number): void {
    this.running = true;
    this.schedule(spinnerMs, offsetMs, false);
    this.schedule(tokenMs, offsetMs / 2 + 7, true);
  }

  private schedule(period: number, offset: number, token: boolean): void {
    const origin = performance.now() + offset;
    let count = 0;
    const tick = () => {
      if (!this.running) return;
      const lag = performance.now() - (origin + count * period);
      driverStats.lagSumMs += Math.max(0, lag);
      driverStats.lagMaxMs = Math.max(driverStats.lagMaxMs, lag);
      driverStats.lagSamples++;
      this.render(token);
      count++;
      const timer = setTimeout(tick, Math.max(0, origin + count * period - performance.now()));
      this.timers.add(timer);
    };
    this.timers.add(setTimeout(tick, offset));
  }

  stop(): void {
    this.running = false;
    for (const timer of this.timers) clearTimeout(timer);
    this.timers.clear();
  }
}
