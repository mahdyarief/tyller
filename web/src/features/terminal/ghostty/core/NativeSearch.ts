import type {
  GhosttySearchStatus,
  GhosttySearchViewportSpan,
} from "@/features/terminal/ghostty/ghosttyTerminalModel";
import type { NativeFrameMetadata } from "./nativeFrame";
import { EMPTY_SEARCH, type Intent } from "./nativeGrid";

/** The query sent to the native terminal, and the block match shown in its place. */
export class NativeSearch {
  blockMatch: { line: number; col: number; len: number } | null = null;
  private query = "";
  private generation = 0;

  constructor(private readonly send: (intent: Intent) => boolean) {}

  received(generation: number): void {
    this.generation = Math.max(this.generation, generation);
  }

  setQuery(query: string): void {
    if (query !== this.query && this.send({ kind: "search", query })) {
      this.query = query;
      this.generation++;
    }
  }

  /** The reported status, or a pending one until the terminal answers the latest query. */
  status(reported: GhosttySearchStatus | undefined): GhosttySearchStatus {
    const status = reported ?? EMPTY_SEARCH;
    if (status.generation >= this.generation) return status;
    return {
      ...EMPTY_SEARCH,
      active: this.query !== "",
      pending: this.query !== "",
      complete: this.query === "",
      generation: this.generation,
    };
  }

  viewportMatches(
    metadata: NativeFrameMetadata | null,
    origin: number,
    rows: number,
  ): readonly GhosttySearchViewportSpan[] {
    const block = this.blockMatch;
    if (!block)
      return this.status(metadata?.search).generation ===
        metadata?.search?.generation
        ? (metadata?.searchMatches ?? [])
        : [];
    const row = block.line - origin;
    if (row < 0 || row >= rows) return [];
    return [
      {
        row,
        startColumn: block.col,
        endColumn: block.col + block.len,
        selected: true,
      },
    ];
  }
}
