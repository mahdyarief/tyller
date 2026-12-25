import type {
  TyllerGhosttyKeyEvent,
  TyllerGhosttySearchStatus,
  TyllerGhosttySearchViewportSpan,
  TyllerGhosttySelection,
  TyllerGhosttyWasmExports,
} from "./types";
import type { GhosttyTerminalEvent } from "../types";
import {
  EVENT_HEADER_BYTES, MAX_EVENT_PAYLOAD_BYTES, MAX_SEARCH_QUERY_BYTES,
  type RecordViewHolder, SEARCH_STATUS_BYTES, SEARCH_VIEWPORT_SPAN_BYTES,
  checkResult, clampInteger, decodeTerminalEvent, emptyBytes, emptyEvents,
  getRecordView, textDecoder, validateRange,
} from "./wasmDecoders";

export interface TerminalOpsContext {
  readonly exports: TyllerGhosttyWasmExports;
  readonly handle: number;
  readonly memory: WebAssembly.Memory;
  readonly recordView: RecordViewHolder;
  readonly textEncoder: TextEncoder;
  readonly writeInput: (bytes: Uint8Array) => number;
  readonly allocate: (length: number) => number;
}

const REUSABLE_INPUT_LIMIT = 64 * 1024;

export function writeTerminalBytes(ctx: TerminalOpsContext, bytes: Uint8Array): void {
  if (bytes.byteLength === 0) return;
  if (bytes.byteLength > REUSABLE_INPUT_LIMIT) {
    const pointer = ctx.allocate(bytes.byteLength);
    try {
      new Uint8Array(ctx.memory.buffer, pointer, bytes.byteLength).set(bytes);
      checkResult(ctx.exports.restty_write(ctx.handle, pointer, bytes.byteLength), "write");
    } finally {
      ctx.exports.restty_free(pointer, bytes.byteLength);
    }
    return;
  }
  const pointer = ctx.writeInput(bytes);
  checkResult(ctx.exports.restty_write(ctx.handle, pointer, bytes.byteLength), "write");
}

export function drainTerminalOutputBytes(ctx: TerminalOpsContext): Uint8Array {
  const length = ctx.exports.restty_output_len(ctx.handle);
  if (length === 0) return emptyBytes;
  const pointer = ctx.exports.restty_output_ptr(ctx.handle);
  validateRange(ctx.memory.buffer, pointer, length);
  const result = new Uint8Array(length);
  result.set(new Uint8Array(ctx.memory.buffer, pointer, length));
  checkResult(ctx.exports.restty_output_consume(ctx.handle, length), "consume terminal output");
  return result;
}

export function drainTerminalEvents(ctx: TerminalOpsContext): GhosttyTerminalEvent[] {
  const length = ctx.exports.restty_events_len(ctx.handle);
  if (length === 0) {
    const dropped = ctx.exports.restty_take_dropped_events(ctx.handle);
    return dropped > 0 ? [{ type: "overflow", dropped }] : emptyEvents;
  }

  const events: GhosttyTerminalEvent[] = [];
  const pointer = ctx.exports.restty_events_ptr(ctx.handle);
  const view = getRecordView(ctx.memory, ctx.recordView, pointer, length);
  const end = pointer + length;
  let offset = pointer;
  try {
    while (offset < end) {
      if (end - offset < EVENT_HEADER_BYTES) throw new Error("Truncated Ghostty semantic event header");
      const type = view.getUint8(offset);
      const payloadLength = view.getUint32(offset + 1, true);
      offset += EVENT_HEADER_BYTES;
      if (payloadLength > MAX_EVENT_PAYLOAD_BYTES || offset + payloadLength > end) {
        throw new Error("Invalid Ghostty semantic event payload");
      }
      const event = decodeTerminalEvent(type, new Uint8Array(view.buffer, offset, payloadLength), view);
      if (event) events.push(event);
      offset += payloadLength;
    }
  } finally {
    checkResult(ctx.exports.restty_events_consume(ctx.handle, length), "consume semantic events");
  }
  const dropped = ctx.exports.restty_take_dropped_events(ctx.handle);
  if (dropped > 0) events.push({ type: "overflow", dropped });
  return events;
}

export function readTerminalTextRange(
  ctx: TerminalOpsContext,
  total: number,
  cols: number,
  startLine: number,
  endLine: number,
  startCol: number,
  endCol: number,
): string {
  if (!Number.isSafeInteger(startLine) || !Number.isSafeInteger(endLine) || startLine < 0 || endLine < startLine || startLine >= total) return "";
  checkResult(ctx.exports.restty_text_range_prepare(ctx.handle, startLine, clampInteger(startCol, 0, cols - 1), Math.min(total - 1, endLine), clampInteger(endCol, 0, cols - 1)), "read terminal text range");
  const length = ctx.exports.restty_selection_text_len(ctx.handle);
  const pointer = ctx.exports.restty_selection_text_ptr(ctx.handle);
  validateRange(ctx.memory.buffer, pointer, length);
  return textDecoder.decode(new Uint8Array(ctx.memory.buffer, pointer, length));
}

export function encodeTerminalKey(ctx: TerminalOpsContext, event: TyllerGhosttyKeyEvent): Uint8Array {
  const utf8 = event.utf8 ? ctx.textEncoder.encode(event.utf8) : emptyBytes;
  const inputPointer = utf8.byteLength > 0 ? ctx.writeInput(utf8) : 0;
  checkResult(
    ctx.exports.restty_encode_key(
      ctx.handle, event.action, event.key, event.mods,
      event.consumedMods ?? 0, event.composing ? 1 : 0, event.unshiftedCodepoint ?? 0,
      inputPointer, utf8.byteLength,
    ),
    "encode key",
  );
  const length = ctx.exports.restty_key_output_len(ctx.handle);
  if (length === 0) return emptyBytes;
  const pointer = ctx.exports.restty_key_output_ptr(ctx.handle);
  validateRange(ctx.memory.buffer, pointer, length);
  return new Uint8Array(ctx.memory.buffer, pointer, length).slice();
}

export function setTerminalSearchQuery(
  ctx: TerminalOpsContext,
  query: string,
  clearSearch: () => void,
): TyllerGhosttySearchStatus {
  const bytes = ctx.textEncoder.encode(query);
  if (bytes.byteLength === 0) {
    clearSearch();
    return readSearchStatus(ctx);
  }
  if (bytes.byteLength > MAX_SEARCH_QUERY_BYTES) {
    throw new RangeError(`Ghostty search query exceeds ${MAX_SEARCH_QUERY_BYTES} UTF-8 bytes`);
  }
  const inputPointer = ctx.writeInput(bytes);
  checkResult(ctx.exports.restty_search_set_query(ctx.handle, inputPointer, bytes.byteLength), "set search query");
  return readSearchStatus(ctx);
}

export function readSearchStatus(ctx: TerminalOpsContext): TyllerGhosttySearchStatus {
  const pointer = ctx.exports.restty_search_status_ptr(ctx.handle);
  const view = getRecordView(ctx.memory, ctx.recordView, pointer, SEARCH_STATUS_BYTES);
  return {
    active: view.getUint8(pointer) !== 0,
    pending: view.getUint8(pointer + 1) !== 0,
    complete: view.getUint8(pointer + 2) !== 0,
    generation: view.getUint32(pointer + 4, true),
    totalMatches: view.getUint32(pointer + 8, true),
    selectedIndex: view.getInt32(pointer + 12, true),
  };
}

export function readSearchViewportMatches(ctx: TerminalOpsContext): TyllerGhosttySearchViewportSpan[] {
  const count = ctx.exports.restty_search_viewport_match_count(ctx.handle);
  if (count === 0) return [];
  const pointer = ctx.exports.restty_search_viewport_matches_ptr(ctx.handle);
  const view = getRecordView(ctx.memory, ctx.recordView, pointer, count * SEARCH_VIEWPORT_SPAN_BYTES);
  const matches = new Array<TyllerGhosttySearchViewportSpan>(count);
  for (let index = 0; index < count; index += 1) {
    const offset = pointer + index * SEARCH_VIEWPORT_SPAN_BYTES;
    matches[index] = {
      row: view.getUint16(offset, true),
      startColumn: view.getUint16(offset + 2, true),
      endColumn: view.getUint16(offset + 4, true),
      selected: view.getUint8(offset + 6) !== 0,
    };
  }
  return matches;
}

export function setTerminalSelection(ctx: TerminalOpsContext, selection: TyllerGhosttySelection | null): void {
  if (!selection) {
    checkResult(ctx.exports.restty_selection_clear(ctx.handle), "clear selection");
    return;
  }
  checkResult(
    ctx.exports.restty_selection_set(
      ctx.handle,
      clampInteger(selection.anchor.line, 0, 0xffff_ffff),
      clampInteger(selection.anchor.column, 0, 0xffff),
      clampInteger(selection.focus.line, 0, 0xffff_ffff),
      clampInteger(selection.focus.column, 0, 0xffff),
      selection.rectangular ? 1 : 0,
    ),
    "set selection",
  );
}

export function readTerminalSelection(ctx: TerminalOpsContext): TyllerGhosttySelection | null {
  if (ctx.exports.restty_selection_active(ctx.handle) === 0) return null;
  return {
    anchor: {
      line: ctx.exports.restty_selection_start_line(ctx.handle),
      column: ctx.exports.restty_selection_start_col(ctx.handle),
    },
    focus: {
      line: ctx.exports.restty_selection_end_line(ctx.handle),
      column: ctx.exports.restty_selection_end_col(ctx.handle),
    },
    rectangular: ctx.exports.restty_selection_rectangular(ctx.handle) !== 0,
  };
}

export function readTerminalSelectionText(ctx: TerminalOpsContext): string {
  checkResult(ctx.exports.restty_selection_text_prepare(ctx.handle), "prepare selection text");
  const length = ctx.exports.restty_selection_text_len(ctx.handle);
  if (length === 0) return "";
  const pointer = ctx.exports.restty_selection_text_ptr(ctx.handle);
  validateRange(ctx.memory.buffer, pointer, length);
  return textDecoder.decode(new Uint8Array(ctx.memory.buffer, pointer, length));
}

export function setTerminalPalette(ctx: TerminalOpsContext, colors: Uint8Array): void {
  if (colors.byteLength % 3 !== 0 || colors.byteLength > 256 * 3) {
    throw new RangeError("Ghostty palette must contain at most 256 RGB triples");
  }
  if (colors.byteLength === 0) return;
  const pointer = ctx.allocate(colors.byteLength);
  try {
    new Uint8Array(ctx.memory.buffer, pointer, colors.byteLength).set(colors);
    checkResult(ctx.exports.restty_set_palette(ctx.handle, pointer, colors.byteLength / 3), "set palette");
  } finally {
    ctx.exports.restty_free(pointer, colors.byteLength);
  }
}
