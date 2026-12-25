import type { TyllerGhosttyLine, TyllerGhosttyRenderBase } from "./types";
import { GpuGlyphBatch } from "./gpuGlyphs";
import type { GhosttyTerminalEvent } from "../types";

export const CURSOR_BYTES = 16;
export const EVENT_HEADER_BYTES = 5;
export const SEARCH_STATUS_BYTES = 16;
export const SEARCH_VIEWPORT_SPAN_BYTES = 8;
export const MAX_EVENT_PAYLOAD_BYTES = 256 * 1024;
export const LINE_CHUNK_LINES = 64;
export const MAX_SEARCH_QUERY_BYTES = 4 * 1024;
const MAX_DIMENSION = 4_096;
const MAX_CELLS = 1_048_576;

export const textDecoder = new TextDecoder();
export const emptyBytes = new Uint8Array(0);
export const emptyUint32 = new Uint32Array(0);
// Empty batches own no WASM memory and remain valid across instances and growth.
export const emptyGlyphs = Object.freeze(new GpuGlyphBatch(emptyUint32));
export const emptyEvents: GhosttyTerminalEvent[] = [];

export type RecordViewHolder = { view: DataView | null };

// A memory growth replaces the buffer and detaches the old view. Check
// the requested region even when reusing the view for another record.
export function getRecordView(
  memory: WebAssembly.Memory,
  holder: RecordViewHolder,
  pointer: number,
  length: number,
): DataView {
  const buffer = memory.buffer;
  validateRange(buffer, pointer, length);
  if (holder.view?.buffer !== buffer) holder.view = new DataView(buffer);
  return holder.view;
}

export function validateDimensions(cols: number, rows: number): void {
  if (
    !Number.isSafeInteger(cols) ||
    !Number.isSafeInteger(rows) ||
    cols <= 0 ||
    rows <= 0 ||
    cols > MAX_DIMENSION ||
    rows > MAX_DIMENSION ||
    cols * rows > MAX_CELLS
  ) {
    throw new RangeError(`Invalid terminal dimensions: ${cols}x${rows}`);
  }
}

export function validateRange(
  buffer: ArrayBuffer,
  pointer: number,
  byteLength: number,
): void {
  if (
    !Number.isSafeInteger(pointer) ||
    !Number.isSafeInteger(byteLength) ||
    pointer <= 0 ||
    byteLength < 0 ||
    pointer + byteLength > buffer.byteLength
  ) {
    throw new RangeError(
      `Invalid Ghostty WASM range: ptr=${pointer}, bytes=${byteLength}`,
    );
  }
}

export function normalizeLimit(
  value: number | undefined,
  fallback: number,
  maximum: number,
): number {
  if (value === undefined) return fallback;
  if (!Number.isFinite(value)) return fallback;
  return clampInteger(value, 0, maximum);
}

export function clampInteger(value: number, minimum: number, maximum: number): number {
  return Math.max(minimum, Math.min(maximum, Math.trunc(value)));
}

export function alignCapacity(value: number, alignment: number): number {
  return Math.ceil(value / alignment) * alignment;
}

export function checkResult(code: number, operation: string): void {
  if (code === 0) return;
  const reason =
    code === 1
      ? "invalid handle"
      : code === 2
        ? "out of memory"
        : code === 3
          ? "invalid argument"
          : "internal error";
  throw new Error(`Adapted Ghostty ${operation} failed: ${reason} (${code})`);
}

export function decodeCursorStyle(value: number): "block" | "underline" | "bar" {
  // Render-state ABI (cursorStyleToAbi), distinct from setCursorOptions input.
  if (value === 1) return "bar";
  if (value === 2) return "underline";
  return "block";
}

export function validateCellIndex(
  state: TyllerGhosttyRenderBase,
  cellIndex: number,
): number {
  if (
    !Number.isSafeInteger(cellIndex) ||
    cellIndex < 0 ||
    cellIndex >= state.cellCount
  ) {
    throw new RangeError(`Invalid Ghostty cell index: ${cellIndex}`);
  }
  return cellIndex;
}

export function decodeLines(
  words: Uint32Array,
  cols: number,
  into: TyllerGhosttyLine[],
): void {
  let index = 0;
  while (index < words.length) {
    const wrapped = words[index++] !== 0;
    const cells = new Array<string>(cols);
    for (let column = 0; column < cols; column += 1) {
      if (index >= words.length) {
        throw new RangeError("Truncated Ghostty line cell data");
      }
      const count = words[index++];
      if (index + count > words.length) {
        throw new RangeError("Invalid Ghostty line cell data");
      }
      if (count === 0) {
        cells[column] = "";
      } else if (count === 1) {
        cells[column] = String.fromCodePoint(words[index]);
      } else {
        cells[column] = String.fromCodePoint(
          ...words.subarray(index, index + count),
        );
      }
      index += count;
    }
    into.push({ cells, wrapped });
  }
}

export function decodeTerminalEvent(
  type: number,
  payload: Uint8Array,
  view: DataView,
): GhosttyTerminalEvent | null {
  const offset = payload.byteOffset;
  switch (type) {
    case 1:
      return { type: "bell" };
    case 2:
      return { type: "title", title: textDecoder.decode(payload) };
    case 3:
      return { type: "pwd", uri: textDecoder.decode(payload) };
    case 4:
      if (payload.byteLength < 1) return null;
      return {
        type: "clipboard",
        selection: String.fromCharCode(payload[0]),
        data: textDecoder.decode(payload.subarray(1)),
      };
    case 5: {
      if (payload.byteLength < 4) return null;
      const titleLength = view.getUint32(offset, true);
      if (titleLength > payload.byteLength - 4) return null;
      return {
        type: "notification",
        title: textDecoder.decode(payload.subarray(4, 4 + titleLength)),
        body: textDecoder.decode(payload.subarray(4 + titleLength)),
      };
    }
    case 6: {
      if (payload.byteLength < 4) return { type: "prompt-start" };
      const marker = view.getUint32(offset, true);
      return marker ? { type: "prompt-start", marker } : { type: "prompt-start" };
    }
    case 7:
      return { type: "prompt-continuation" };
    case 8:
      return payload.byteLength > 0 && payload[0] === 0
        ? { type: "prompt-end", blockInput: false }
        : { type: "prompt-end" };
    case 9: {
      if (payload.byteLength < 4) return null;
      const marker = view.getUint32(offset, true);
      return marker ? { type: "end-of-input", marker, command: textDecoder.decode(payload.subarray(4)) } : { type: "end-of-input" };
    }
    case 10: {
      if (payload.byteLength < 9) return null;
      const marker = view.getUint32(offset, true);
      return {
        type: "end-of-command",
        exitCode: payload[4] ? view.getInt32(offset + 5, true) : null,
        ...(marker ? { marker } : {}),
      };
    }
    case 11:
      return { type: "screen-cleared" };
    case 12:
      return { type: "synchronized-output-reset" };
    default:
      return null;
  }
}
