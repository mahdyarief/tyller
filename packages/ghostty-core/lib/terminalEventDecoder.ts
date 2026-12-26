import type { GhosttyTerminalEvent } from "./types";

export const MAX_HYPERLINK_URI_BYTES = 32 * 1024;
const TERMINAL_EVENT_HEADER_BYTES = 5;
const MAX_TERMINAL_EVENT_PAYLOAD_BYTES = 1024 * 1024;
export const terminalTextDecoder = new TextDecoder();

export class TerminalEventDecoder {
  private readonly header = new Uint8Array(TERMINAL_EVENT_HEADER_BYTES);
  private headerOffset = 0;
  private eventType = 0;
  private skippedBytes = 0;
  private payload = new Uint8Array(0);
  private payloadOffset = 0;

  push(bytes: Uint8Array, target: GhosttyTerminalEvent[]): void {
    let offset = 0;
    while (offset < bytes.byteLength) {
      if (this.skippedBytes > 0) {
        const count = Math.min(this.skippedBytes, bytes.byteLength - offset);
        this.skippedBytes -= count;
        offset += count;
        continue;
      }
      if (this.headerOffset < TERMINAL_EVENT_HEADER_BYTES) {
        const count = Math.min(
          TERMINAL_EVENT_HEADER_BYTES - this.headerOffset,
          bytes.byteLength - offset
        );
        this.header.set(bytes.subarray(offset, offset + count), this.headerOffset);
        this.headerOffset += count;
        offset += count;
        if (this.headerOffset < TERMINAL_EVENT_HEADER_BYTES) continue;

        const payloadBytes = new DataView(this.header.buffer).getUint32(1, true);
        if (payloadBytes > MAX_TERMINAL_EVENT_PAYLOAD_BYTES) {
          this.reset();
          this.skippedBytes = payloadBytes;
          target.push({ type: 'overflow', dropped: 1 });
          continue;
        }
        this.eventType = this.header[0];
        this.payload = new Uint8Array(payloadBytes);
        this.payloadOffset = 0;
        if (payloadBytes === 0) {
          const event = decodeTerminalEvent(this.eventType, this.payload);
          if (event) target.push(event);
          this.reset();
        }
        continue;
      }

      const count = Math.min(
        this.payload.byteLength - this.payloadOffset,
        bytes.byteLength - offset
      );
      this.payload.set(bytes.subarray(offset, offset + count), this.payloadOffset);
      this.payloadOffset += count;
      offset += count;
      if (this.payloadOffset === this.payload.byteLength) {
        const event = decodeTerminalEvent(this.eventType, this.payload);
        if (event) target.push(event);
        this.reset();
      }
    }
  }

  private reset(): void {
    this.headerOffset = 0;
    this.eventType = 0;
    this.payload = new Uint8Array(0);
    this.payloadOffset = 0;
  }
}

function decodeTerminalEvent(
  type: number,
  payload: Uint8Array
): GhosttyTerminalEvent | null {
  switch (type) {
    case 1:
      return { type: 'bell' };
    case 2:
      return { type: 'title', title: decodeEventText(payload) };
    case 3:
      return { type: 'pwd', uri: decodeEventText(payload) };
    case 4:
      if (payload.byteLength < 1) return null;
      return {
        type: 'clipboard',
        selection: String.fromCharCode(payload[0]),
        data: decodeEventText(payload.subarray(1)),
      };
    case 5: {
      if (payload.byteLength < 4) return null;
      const titleLength = new DataView(
        payload.buffer,
        payload.byteOffset,
        payload.byteLength
      ).getUint32(0, true);
      if (titleLength > payload.byteLength - 4) return null;
      return {
        type: 'notification',
        title: decodeEventText(payload.subarray(4, 4 + titleLength)),
        body: decodeEventText(payload.subarray(4 + titleLength)),
      };
    }
    case 6:
      return { type: 'prompt-start' };
    case 7:
      return { type: 'prompt-continuation' };
    case 8:
      return { type: 'prompt-end' };
    case 9:
      return { type: 'end-of-input' };
    case 10:
      return {
        type: 'end-of-command',
        exitCode: payload[0] === undefined || payload[0] === 255 ? null : payload[0],
      };
    default:
      return null;
  }
}

function decodeEventText(bytes: Uint8Array): string {
  return terminalTextDecoder.decode(bytes);
}

export function nextPowerOfTwo(value: number): number {
  let result = 256;
  while (result < value) result *= 2;
  return result;
}

export function encodeCursorStyle(style: 'block' | 'underline' | 'bar'): number {
  if (style === 'underline') return 1;
  if (style === 'bar') return 2;
  return 0;
}

export function decodeCursorStyle(value: number): 'block' | 'underline' | 'bar' {
  if (value === 1) return 'underline';
  if (value === 2) return 'bar';
  return 'block';
}
