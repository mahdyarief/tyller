import type { PtyOutputReceiver } from "@/features/terminal/lib/PtyOutputReceiver";
import { PTY_WINDOW_BYTES, type PtyFrame } from "@/features/terminal/lib/ptyWire";

/** Unparsed-but-acknowledgeable bytes that justify an ack-only request. */
export const ACK_ONLY_BYTES = PTY_WINDOW_BYTES / 2;
export const RETRY_BASE_MS = 50;
export const RETRY_MAX_MS = 1_000;
export const STALL_AFTER_FAILURES = 5;

export type PtyStreamResponse = { status: number; body: Uint8Array };

/** The network edge of the stream; faked in tests, `fetch` in the app. */
export interface PtyStreamTransport {
  /** Opens (or reopens) the stream and returns its secret token. */
  open(): Promise<Uint8Array>;
  /** Long poll: resolves when native has output due, or after a keepalive. */
  poll(
    body: Uint8Array<ArrayBuffer>,
    signal: AbortSignal,
  ): Promise<PtyStreamResponse>;
  ack(body: Uint8Array<ArrayBuffer>): Promise<PtyStreamResponse>;
}

export type NativeFrame = Extract<PtyFrame, { kind: `native${string}` }>;

export type PtyStreamCursor = {
  /** Bytes delivered to the receiver: the offset the next data frame must carry. */
  received: number;
  /** Cumulative bytes the receiver finished parsing (at chunk boundaries). */
  target: number;
  /** Highest `target` included in a request that is outstanding or applied. */
  sent: number;
  /** Highest `target` known to be applied natively. */
  confirmed: number;
};

export type PtyNativeOutput = {
  recover(): void;
  deliver(frame: NativeFrame, cursor: PtyStreamCursor): number;
};

export type Entry = PtyStreamCursor & {
  readonly id: number;
  readonly receiver: PtyOutputReceiver;
  readonly native?: PtyNativeOutput;
  readonly onExit: (code: number) => void;
  /** An acknowledgement entry (the attach announcement) was sent. */
  attachSent: boolean;
  /** Native accepted the attach announcement. */
  attached: boolean;
  /** Native is waiting on this PTY: acknowledge as soon as bytes are parsed. */
  urgent: boolean;
  /** Exited or failed: no more acknowledgements. */
  dead: boolean;
};

export type Included = { entry: Entry; bytes: number };

export type PtyStreamHandle = {
  /** The receiver parsed up to this cumulative offset. */
  progress(processedBytes: number): void;
};

