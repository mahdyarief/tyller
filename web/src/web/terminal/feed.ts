/**
 * The SSE messages a remote terminal receives, applied to a Ghostty model.
 * Ported from React feed.ts. The server sends a snapshot after `meta` on a
 * fresh connection, and only events after the browser's Last-Event-ID on a
 * reconnect. Reset only on an explicit snapshot (new baseline); replayed
 * events never trigger replies — the model is created without an onReply
 * sink, and `suppressingReplies` gates any reply path during replay.
 */

export type Rgb = readonly [number, number, number];

export type RemoteTheme = {
  readonly foreground: Rgb;
  readonly background: Rgb;
  readonly cursor: Rgb;
  readonly palette: readonly Rgb[];
};

export type MetaMessage = {
  readonly cols: number;
  readonly rows: number;
  readonly truncated: boolean;
  readonly theme: RemoteTheme | null;
  /** The grids the snapshot was written for: byte offset, columns, rows. */
  readonly sizes?: readonly (readonly [number, number, number])[];
};

/** The part of the Ghostty model a feed touches. */
export type FeedTerminal = {
  write(bytes: Uint8Array): void;
  resize(cols: number, rows: number): void;
  clear(): void;
};

export function decodeBase64(text: string): Uint8Array {
  const binary = atob(text);
  const bytes = new Uint8Array(binary.length);
  for (let at = 0; at < binary.length; at += 1) {
    bytes[at] = binary.charCodeAt(at);
  }
  return bytes;
}

/** RIS. `clear` alone keeps the prompt line, and the replay prints it again. */
const FULL_RESET = new TextEncoder().encode("\x1bc");

const MARK = [0x1b, 0x5d, 0x31, 0x33, 0x33, 0x3b]; // ESC ] 133 ;

/** Where the last prompt starts (OSC 133 A), or -1 if a command ran since (C). */
function idlePrompt(bytes: Uint8Array): number {
  for (let at = bytes.length - MARK.length - 1; at >= 0; at -= 1) {
    if (!MARK.every((byte, i) => bytes[at + i] === byte)) continue;
    const kind = bytes[at + MARK.length];
    if (kind === 0x41) return at;
    if (kind === 0x43) return -1;
  }
  return -1;
}

export class RemoteTerminalFeed {
  cols = 80;
  rows = 24;
  truncated = false;
  theme: RemoteTheme | null = null;
  /** The replay sequence of the last applied event. */
  sequence = 0;
  exited: { code: number } | null = null;
  /**
   * True while a snapshot/replay batch is being applied. Callers gate
   * terminal replies (e.g. device-attribute answers) on this, so replayed
   * output never sends a reply the live PTY would misread.
   */
  replaying = false;
  live = false;
  private seen = -1;

  /**
   * The grid this view asked the host for. Until the answer the terminal has
   * it already, so the picture does not change its size when the answer comes.
   */
  private wanted: { cols: number; rows: number } | null = null;
  /** The last snapshot had output. */
  private printed = false;
  private sizes: NonNullable<MetaMessage["sizes"]> = [];

  constructor(private readonly terminal: FeedTerminal) {}

  meta(message: MetaMessage): void {
    this.wanted = null;
    const resized = message.cols !== this.cols || message.rows !== this.rows;
    this.cols = message.cols;
    this.rows = message.rows;
    this.truncated = message.truncated;
    this.theme = message.theme;
    this.sizes = message.sizes ?? [];
    if (resized) this.terminal.resize(this.cols, this.rows);
  }

  get waiting(): boolean {
    return this.wanted !== null;
  }

  /** Before a snapshot: draw it at the grid this view is about to ask for. */
  want(size: { cols: number; rows: number }): void {
    this.wanted = { cols: size.cols, rows: size.rows };
  }

  /** The host did not take the wanted grid. */
  unwant(): void {
    if (!this.wanted) return;
    this.wanted = null;
    this.terminal.resize(this.cols, this.rows);
  }

  /** A full rebuild: the log no longer reaches back to where this viewer was. */
  snapshot(id: string | null, data: string): void {
    this.replaying = true;
    try {
      this.terminal.clear();
      this.terminal.write(FULL_RESET);
      const bytes = decodeBase64(data);
      // A shell's redraw after a size change is only right at that size.
      this.printed = bytes.length > 0;
      const sizes = this.sizes;
      for (let i = 0; i + 1 < sizes.length; i += 1) {
        const [offset, cols, rows] = sizes[i]!;
        this.terminal.resize(cols, rows);
        this.terminal.write(bytes.subarray(offset, sizes[i + 1]![0]));
      }
      const last = sizes.at(-1)?.[0] ?? 0;
      let from = last;
      if (this.wanted) {
        // Only an idle prompt is right at another grid. What programs drew
        // moves the cursor by the rows it had at the shell's own grid.
        const prompt = idlePrompt(bytes);
        from = prompt < 0 ? bytes.length : Math.max(last, prompt);
        if (from > last) {
          this.terminal.resize(this.cols, this.rows);
          this.terminal.write(bytes.subarray(last, from));
        }
      }
      const { cols, rows } = this.wanted ?? this;
      this.terminal.resize(cols, rows);
      this.terminal.write(bytes.subarray(from));
      this.sequence = sequenceOf(id, this.sequence);
      this.seen = Math.max(this.seen, this.sequence);
    } finally {
      this.replaying = false;
    }
  }

  /** New output only; a reconnect resumes here without repeating anything. */
  data(
    id: string | null,
    data: string,
    live?: (bytes: Uint8Array) => void,
  ): void {
    const next = sequenceOf(id, this.sequence);
    if (id && next <= this.sequence) return;
    const wasReplaying = this.replaying;
    this.live = this.seen >= 0 && next > this.seen && !!id;
    this.replaying = true;
    try {
      const bytes = decodeBase64(data);
      this.terminal.write(bytes);
      this.sequence = next;
      if (this.live) {
        this.seen = next;
        live?.(bytes);
      }
    } finally {
      this.live = false;
      this.replaying = wasReplaying;
    }
  }

  resize(message: { cols: number; rows: number }): void {
    if (message.cols === this.cols && message.rows === this.rows) return;
    // The shell prints its prompt again: pass through its old grid, so that
    // Ghostty clears the present one also when it has the new grid already.
    // A shell that was still starting prints its first one, and only that.
    if (this.wanted && this.printed) this.terminal.resize(this.cols, this.rows);
    this.wanted = null;
    this.cols = message.cols;
    this.rows = message.rows;
    this.terminal.resize(this.cols, this.rows);
  }

  exit(message: { code: number }): void {
    this.exited = { code: message.code };
  }
}

function sequenceOf(id: string | null, fallback: number): number {
  const parsed = id === null ? Number.NaN : Number(id);
  return Number.isFinite(parsed) ? parsed : fallback;
}
