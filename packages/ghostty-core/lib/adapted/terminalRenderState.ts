import type { TypedArray, ViewCacheEntry } from "./types";
import { createViewCacheEntry } from "./viewCache";

export type RenderViewCache = {
  readonly codepoints: ViewCacheEntry<Uint32Array>;
  readonly contentTags: ViewCacheEntry<Uint8Array>;
  readonly widths: ViewCacheEntry<Uint8Array>;
  readonly cellFlags: ViewCacheEntry<Uint16Array>;
  readonly styleFlags: ViewCacheEntry<Uint16Array>;
  readonly underlineStyles: ViewCacheEntry<Uint8Array>;
  readonly linkIds: ViewCacheEntry<Uint32Array>;
  readonly foregroundRgba: ViewCacheEntry<Uint8Array>;
  readonly backgroundRgba: ViewCacheEntry<Uint8Array>;
  readonly underlineRgba: ViewCacheEntry<Uint8Array>;
  readonly graphemeOffsets: ViewCacheEntry<Uint32Array>;
  readonly graphemeLengths: ViewCacheEntry<Uint32Array>;
  readonly graphemeCodepoints: ViewCacheEntry<Uint32Array>;
  readonly selectionStarts: ViewCacheEntry<Int16Array>;
  readonly selectionEnds: ViewCacheEntry<Int16Array>;
  readonly rowWrapped: ViewCacheEntry<Uint8Array>;
  readonly dirtyRows: ViewCacheEntry<Uint8Array>;
  readonly linkOffsets: ViewCacheEntry<Uint32Array>;
  readonly linkLengths: ViewCacheEntry<Uint32Array>;
  readonly linkBytes: ViewCacheEntry<Uint8Array>;
  readonly gpuCells: ViewCacheEntry<Uint8Array>;
  readonly gpuCellWords: ViewCacheEntry<Uint32Array>;
  readonly gpuNewGlyphs: ViewCacheEntry<Uint32Array>;
  readonly gpuAllGlyphs: ViewCacheEntry<Uint32Array>;
};

export function clearRenderViewCache(cache: RenderViewCache): void {
  for (const entry of Object.values(cache) as ViewCacheEntry<TypedArray>[]) {
    entry.buffer = null;
    entry.view = null;
    entry.pointer = 0;
    entry.length = 0;
  }
}

export function createRenderViewCache(): RenderViewCache {
  return {
    codepoints: createViewCacheEntry(),
    contentTags: createViewCacheEntry(),
    widths: createViewCacheEntry(),
    cellFlags: createViewCacheEntry(),
    styleFlags: createViewCacheEntry(),
    underlineStyles: createViewCacheEntry(),
    linkIds: createViewCacheEntry(),
    foregroundRgba: createViewCacheEntry(),
    backgroundRgba: createViewCacheEntry(),
    underlineRgba: createViewCacheEntry(),
    graphemeOffsets: createViewCacheEntry(),
    graphemeLengths: createViewCacheEntry(),
    graphemeCodepoints: createViewCacheEntry(),
    selectionStarts: createViewCacheEntry(),
    selectionEnds: createViewCacheEntry(),
    rowWrapped: createViewCacheEntry(),
    dirtyRows: createViewCacheEntry(),
    linkOffsets: createViewCacheEntry(),
    linkLengths: createViewCacheEntry(),
    linkBytes: createViewCacheEntry(),
    gpuCells: createViewCacheEntry(),
    gpuCellWords: createViewCacheEntry(),
    gpuNewGlyphs: createViewCacheEntry(),
    gpuAllGlyphs: createViewCacheEntry(),
  };
}
