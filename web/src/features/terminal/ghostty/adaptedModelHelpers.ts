import type {
  TerminalDamage,
  TerminalModes,
  TerminalRowRange,
} from "@/features/terminal/backend/contracts";
import type {
  TyllerGhosttyRenderBase,
  TyllerGhosttyRenderState,
} from "@tyller/ghostty-core/adapted";
import { CellFlags } from "@tyller/ghostty-core/protocol";
import type { Rgb, TerminalCellReader } from "./core/packedCells";
import type {
  GhosttyGpuGlyph,
  TerminalBufferPoint,
  TerminalBufferSelection,
} from "./GhosttyTerminalModel";

const MAX_DIMENSION = 4_096;
const MAX_CELLS = 1_048_576;
export const NO_DAMAGE: TerminalDamage = { kind: "none" };
export const FULL_DAMAGE: TerminalDamage = { kind: "full" };
export const NO_GLYPHS: readonly GhosttyGpuGlyph[] = Object.freeze([]);
export const NO_RANGES: readonly TerminalRowRange[] = Object.freeze([]);

export type BufferLine = {
  readonly cells: string[];
  readonly wrapped: boolean;
};

export type ScrollPosition = {
  readonly offset: number;
  readonly history: number;
};

export const DEFAULT_MODES: TerminalModes = Object.freeze({
  alternateScreen: false,
  bracketedPaste: false,
  focusReporting: false,
  mouseTracking: false,
  synchronizedOutput: false,
});

export class GhosttyRenderCellView implements TerminalCellReader {
  #state: TyllerGhosttyRenderState | null = null;

  get length(): number {
    return this.#current().cellCount;
  }

  update(state: TyllerGhosttyRenderState): void {
    this.#state = state;
  }

  clear(): void {
    this.#state = null;
  }

  codepoint(index: number): number {
    return this.#current().codepoints[index];
  }

  flags(index: number): number {
    const state = this.#current();
    return rendererFlags(state.styleFlags[index], state.underlineStyles[index]);
  }

  width(index: number): number {
    return rendererWidth(this.#current().widths[index]);
  }

  graphemeLength(index: number): number {
    return this.#current().graphemeLengths[index];
  }

  underlineStyle(index: number): number {
    return this.#current().underlineStyles[index];
  }

  underlineColorPacked(index: number): number {
    return packedRgb(this.#current().underlineRgba, index * 4);
  }

  overline(index: number): boolean {
    return (this.#current().styleFlags[index] & (1 << 7)) !== 0;
  }

  foreground(index: number): Rgb {
    const state = this.#current();
    const offset = index * 4;
    return [
      state.foregroundRgba[offset],
      state.foregroundRgba[offset + 1],
      state.foregroundRgba[offset + 2],
    ];
  }

  foregroundPacked(index: number): number {
    return packedRgb(this.#current().foregroundRgba, index * 4);
  }

  background(index: number): Rgb {
    const state = this.#current();
    const offset = index * 4;
    return [
      state.backgroundRgba[offset],
      state.backgroundRgba[offset + 1],
      state.backgroundRgba[offset + 2],
    ];
  }

  backgroundPacked(index: number): number {
    return packedRgb(this.#current().backgroundRgba, index * 4);
  }

  #current(): TyllerGhosttyRenderState {
    if (!this.#state) throw new Error("Ghostty render cells are unavailable");
    return this.#state;
  }
}

export function emptyBufferLine(cols: number): BufferLine {
  return { cells: Array.from({ length: cols }, () => ""), wrapped: false };
}

export function rendererWidth(width: number): number {
  if (width === 1) return 2;
  if (width === 2 || width === 3) return 0;
  return 1;
}

export function rendererFlags(style: number, underlineStyle: number): number {
  let flags = 0;
  if ((style & (1 << 0)) !== 0) flags |= CellFlags.BOLD;
  if ((style & (1 << 1)) !== 0) flags |= CellFlags.ITALIC;
  if ((style & (1 << 2)) !== 0) flags |= CellFlags.FAINT;
  if ((style & (1 << 3)) !== 0) flags |= CellFlags.BLINK;
  if ((style & (1 << 4)) !== 0) flags |= CellFlags.INVERSE;
  if ((style & (1 << 5)) !== 0) flags |= CellFlags.INVISIBLE;
  if ((style & (1 << 6)) !== 0) flags |= CellFlags.STRIKETHROUGH;
  if (underlineStyle !== 0) flags |= CellFlags.UNDERLINE;
  return flags;
}

function packedRgb(colors: Uint8Array, offset: number): number {
  return (
    (colors[offset] << 16) | (colors[offset + 1] << 8) | colors[offset + 2]
  );
}

export function encodePalette(palette: readonly number[]): Uint8Array {
  const colors = new Uint8Array(Math.min(256, palette.length) * 3);
  for (let index = 0; index < colors.byteLength / 3; index += 1) {
    const color = palette[index] >>> 0;
    colors[index * 3] = (color >>> 16) & 0xff;
    colors[index * 3 + 1] = (color >>> 8) & 0xff;
    colors[index * 3 + 2] = color & 0xff;
  }
  return colors;
}

export function damageFromRenderState(state: TyllerGhosttyRenderBase): TerminalDamage {
  if (state.fullDamage) return FULL_DAMAGE;
  const ranges: TerminalRowRange[] = [];
  let first = -1;
  for (let row = 0; row < state.rows; row += 1) {
    if (state.dirtyRows[row] !== 0) {
      if (first < 0) first = row;
    } else if (first >= 0) {
      ranges.push({ start: first, end: row - 1 });
      first = -1;
    }
  }
  if (first >= 0) ranges.push({ start: first, end: state.rows - 1 });
  return ranges.length === 0 ? NO_DAMAGE : { kind: "rows", ranges };
}

export function mergeDamage(
  previous: TerminalDamage,
  next: TerminalDamage,
): TerminalDamage {
  if (previous.kind === "full" || next.kind === "full") return FULL_DAMAGE;
  if (previous.kind === "none") return next;
  if (next.kind === "none") return previous;
  const sorted = [...previous.ranges, ...next.ranges].sort(
    (a, b) => a.start - b.start,
  );
  const ranges: TerminalRowRange[] = [];
  for (const range of sorted) {
    const last = ranges[ranges.length - 1];
    if (last && range.start <= last.end + 1)
      ranges[ranges.length - 1] = {
        start: last.start,
        end: Math.max(last.end, range.end),
      };
    else ranges.push(range);
  }
  return { kind: "rows", ranges };
}

export function selectionDamage(
  selection: TerminalBufferSelection | null,
  origin: number,
  rows: number,
): TerminalDamage {
  if (!selection) return NO_DAMAGE;
  const start = Math.max(
    0,
    Math.min(selection.anchor.line, selection.focus.line) - origin,
  );
  const end = Math.min(
    rows - 1,
    Math.max(selection.anchor.line, selection.focus.line) - origin,
  );
  return start > end ? NO_DAMAGE : { kind: "rows", ranges: [{ start, end }] };
}

export function modesFromBits(bits: number): TerminalModes {
  if (bits === 0) return DEFAULT_MODES;
  return Object.freeze({
    alternateScreen: (bits & (1 << 0)) !== 0,
    bracketedPaste: (bits & (1 << 1)) !== 0,
    focusReporting: (bits & (1 << 2)) !== 0,
    mouseTracking: (bits & (1 << 3)) !== 0,
    synchronizedOutput: (bits & (1 << 4)) !== 0,
  });
}

export function scrollPositionFromScrollbar(scrollbar: {
  readonly total: number;
  readonly length: number;
  readonly offset: number;
}): ScrollPosition {
  const history = Math.max(0, scrollbar.total - scrollbar.length);
  return {
    offset: Math.max(0, history - Math.min(history, scrollbar.offset)),
    history,
  };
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

export function normalizeBufferSelection(selection: TerminalBufferSelection): {
  readonly start: TerminalBufferPoint;
  readonly end: TerminalBufferPoint;
  readonly left: number;
  readonly right: number;
} {
  const anchorFirst =
    selection.anchor.line < selection.focus.line ||
    (selection.anchor.line === selection.focus.line &&
      selection.anchor.column <= selection.focus.column);
  const start = anchorFirst ? selection.anchor : selection.focus;
  const end = anchorFirst ? selection.focus : selection.anchor;
  return {
    start,
    end,
    left: Math.min(selection.anchor.column, selection.focus.column),
    right: Math.max(selection.anchor.column, selection.focus.column),
  };
}

export function wordCategory(value: string): "space" | "word" | "punctuation" {
  if (/\s/u.test(value)) return "space";
  if (/^[\p{Letter}\p{Number}_]$/u.test(value)) return "word";
  return "punctuation";
}

export function clampInteger(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, Math.trunc(value)));
}
