import {
  GHOSTTY_CONFIG_SIZE,
  type GhosttyCell,
  type GhosttyTerminalConfig,
  type GhosttyWasmExports,
  type TerminalHandle,
} from './types';
import { encodeCursorStyle, terminalTextDecoder } from './terminalEventDecoder';

export const GHOSTTY_CELL_SIZE = 16;
export const MAX_HYPERLINK_URI_BYTES = 32 * 1024;

export function writeTerminalConfig(
  exports: GhosttyWasmExports,
  memory: WebAssembly.Memory,
  cols: number,
  rows: number,
  config: GhosttyTerminalConfig,
): TerminalHandle {
  // Allocate config struct in WASM memory
  const configPtr = exports.ghostty_wasm_alloc_u8_array(GHOSTTY_CONFIG_SIZE);
  if (configPtr === 0) {
    throw new Error('Failed to allocate config (out of memory)');
  }

  try {
    // Write config to WASM memory
    const view = new DataView(memory.buffer);
    let offset = configPtr;

    // scrollback_limit (u32)
    view.setUint32(offset, config.scrollbackLimit ?? 10000, true);
    offset += 4;

    // fg_color (u32)
    view.setUint32(offset, config.fgColor ?? 0, true);
    offset += 4;

    // bg_color (u32)
    view.setUint32(offset, config.bgColor ?? 0, true);
    offset += 4;

    // cursor_color (u32)
    view.setUint32(offset, config.cursorColor ?? 0, true);
    offset += 4;

    // palette[16] (u32 * 16)
    for (let i = 0; i < 16; i++) {
      view.setUint32(offset, config.palette?.[i] ?? 0, true);
      offset += 4;
    }

    view.setUint8(offset, encodeCursorStyle(config.cursorStyle ?? 'block'));
    offset += 1;
    view.setUint8(offset, config.cursorBlink ? 1 : 0);
    offset += 1;
    view.setUint16(offset, 0, true);

    return exports.ghostty_terminal_new_with_config(cols, rows, configPtr);
  } finally {
    // Free the config memory
    exports.ghostty_wasm_free_u8_array(configPtr, GHOSTTY_CONFIG_SIZE);
  }
}

export function initGhosttyCellPool(cellPool: GhosttyCell[], total: number): void {
  if (cellPool.length > total) cellPool.length = total;
  if (cellPool.length < total) {
    for (let i = cellPool.length; i < total; i++) {
      cellPool.push({
        codepoint: 0,
        fg_r: 204,
        fg_g: 204,
        fg_b: 204,
        bg_r: 0,
        bg_g: 0,
        bg_b: 0,
        flags: 0,
        width: 1,
        hyperlink_id: 0,
        grapheme_len: 0,
      });
    }
  }
}

export function parseCellsIntoGhosttyPool(
  memory: WebAssembly.Memory,
  cellPool: GhosttyCell[],
  ptr: number,
  count: number,
): void {
  const buffer = memory.buffer;
  const u8 = new Uint8Array(buffer, ptr, count * GHOSTTY_CELL_SIZE);
  const view = new DataView(buffer, ptr, count * GHOSTTY_CELL_SIZE);

  for (let i = 0; i < count; i++) {
    const offset = i * GHOSTTY_CELL_SIZE;
    const cell = cellPool[i];
    cell.codepoint = view.getUint32(offset, true);
    cell.fg_r = u8[offset + 4];
    cell.fg_g = u8[offset + 5];
    cell.fg_b = u8[offset + 6];
    cell.bg_r = u8[offset + 7];
    cell.bg_g = u8[offset + 8];
    cell.bg_b = u8[offset + 9];
    cell.flags = u8[offset + 10];
    cell.width = u8[offset + 11];
    cell.hyperlink_id = view.getUint16(offset + 12, true);
    cell.grapheme_len = u8[offset + 14]; // grapheme_len is at byte 14
  }
}

export function parsePackedGhosttyCells(
  buffer: ArrayBufferLike,
  bytes: Uint8Array,
  cellCount: number,
): GhosttyCell[] {
  const cells: GhosttyCell[] = [];
  const view = new DataView(buffer, bytes.byteOffset, bytes.byteLength);

  for (let i = 0; i < cellCount; i++) {
    const cellOffset = i * GHOSTTY_CELL_SIZE;
    cells.push({
      codepoint: view.getUint32(cellOffset, true),
      fg_r: bytes[cellOffset + 4],
      fg_g: bytes[cellOffset + 5],
      fg_b: bytes[cellOffset + 6],
      bg_r: bytes[cellOffset + 7],
      bg_g: bytes[cellOffset + 8],
      bg_b: bytes[cellOffset + 9],
      flags: bytes[cellOffset + 10],
      width: bytes[cellOffset + 11],
      hyperlink_id: view.getUint16(cellOffset + 12, true),
      grapheme_len: bytes[cellOffset + 14],
    });
  }

  return cells;
}

export interface HyperlinkBufferState {
  ptr: number;
  size: number;
}

export function readGhosttyHyperlinkUri(
  exports: GhosttyWasmExports,
  memory: WebAssembly.Memory,
  handle: TerminalHandle,
  buf: HyperlinkBufferState,
  scrollback: boolean,
  rowOrOffset: number,
  col: number,
): string | null {
  ensureHyperlinkBuffer(exports, buf, 2048);
  while (buf.size <= MAX_HYPERLINK_URI_BYTES) {
    const bytesWritten = scrollback
      ? exports.ghostty_terminal_get_scrollback_hyperlink_uri(
          handle,
          rowOrOffset,
          col,
          buf.ptr,
          buf.size,
        )
      : exports.ghostty_terminal_get_hyperlink_uri(
          handle,
          rowOrOffset,
          col,
          buf.ptr,
          buf.size,
        );
    if (bytesWritten === 0) return null;
    if (bytesWritten > 0) {
      return terminalTextDecoder.decode(
        new Uint8Array(memory.buffer, buf.ptr, bytesWritten),
      );
    }
    if (bytesWritten !== -1 || buf.size === MAX_HYPERLINK_URI_BYTES) {
      return null;
    }
    ensureHyperlinkBuffer(
      exports,
      buf,
      Math.min(MAX_HYPERLINK_URI_BYTES, buf.size * 4),
    );
  }
  return null;
}

function ensureHyperlinkBuffer(
  exports: GhosttyWasmExports,
  buf: HyperlinkBufferState,
  size: number,
): void {
  if (buf.size >= size) return;
  if (buf.ptr) {
    exports.ghostty_wasm_free_u8_array(buf.ptr, buf.size);
  }
  buf.ptr = exports.ghostty_wasm_alloc_u8_array(size);
  buf.size = size;
  if (!buf.ptr) {
    buf.size = 0;
    throw new Error('Failed to allocate terminal hyperlink buffer');
  }
}
