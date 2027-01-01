import { ensureGhosttyBlocks } from "@/features/terminal/ghostty/ghosttyBlockSessions";
import { NO_TEXT_CONTRAST } from "@/features/terminal/ghostty/gpu/textContrast";
import type { WebGlRendererProfile } from "@/features/terminal/ghostty/webgl/WebGlCellRenderer";
import { SurfaceBlink } from "@/features/terminal/remote";
import type { PaneStream } from "./paneStream";
import { cursorSpan, followCursorScrollLeft, gridCssSize } from "./view";

/** Draws one stream, once per display frame at most. */
export function createPaint(stream: PaneStream) {
  const {
    setNatural,
    refs,
    props,
    setBlockFrame,
    setScrolledBack,
    setHasSelection,
    fitScale,
    setStatus,
    setMessage,
    run,
  } = stream;
  // Publish the grid and its CSS transform with the canvas frame that shows
  // it: a frame held back must keep its own size.
  const syncGrid = () => {
    if (!run.m || !run.model) return;
    const size = gridCssSize(run.model.cols, run.model.rows, run.m);
    setNatural((prev) =>
      prev.width === size.width && prev.height === size.height ? prev : size,
    );
    refs.cellWidth = run.model.cols ? size.width / run.model.cols : 0;
    refs.cellHeight = run.model.rows ? size.height / run.model.rows : 0;
  };
  let maskRevision = 0;
  const paint = () => {
    run.frame = 0;
    if (!run.renderer || !run.model || run.disposed) return;
    run.links?.invalidate();
    if (run.replacing && run.snapshotFeed) return;
    // The last picture stays until the shell has this size.
    if (refs.feedRef?.waiting && run.drawn) return;
    if (run.model.deferPresentation()) return;
    syncGrid();
    run.selectionController?.reconcile();
    run.output?.search.refreshOverlay();
    run.renderer.resize(run.model.cols, run.model.rows);
    const damage = run.model.consumeDamage();
    const revision = run.output?.search.maskRevision ?? 0;
    const changed = revision !== maskRevision;
    maskRevision = revision;
    if (blink) {
      const cursor = run.model.cursor();
      blink.nativeCursorVisible = cursor.visible;
      blink.cursorBlinking = cursor.blinking;
      if (!state.focused || !cursor.blinking) blink.cursorVisible = true;
      blink.armCursor();
    }
    run.renderer.render({
      model: run.model,
      damage: changed ? { kind: "full" } : damage,
      // Before the first snapshot this only warms the renderer up.
      cursorVisible:
        run.snapshotFeed !== undefined && (blink?.cursorVisible ?? true),
      textBlinkVisible: true,
      selection: run.selectionController?.normalizedBounds() ?? null,
      searchMatchAt: (row, column) =>
        run.output?.search.matchAt(row, column) ?? 0,
    });
    if (run.undrawn) {
      run.undrawn = false;
      props.onStream?.("drawn");
    }
    // Here and not per damage: the model reports only the first after a
    // picture, which can come before the shell's mark.
    if (props.blocks) {
      if (props.leafId != null) ensureGhosttyBlocks(props.leafId).changed();
      setBlockFrame((n) => n + 1);
    }
    if (!run.m) return;
    const back = run.model.scrollPosition().offset > 0;
    setScrolledBack((prev) => (prev === back ? prev : back));
    setHasSelection(run.selectionController?.value != null);
    if (refs.viewport && refs.cellWidth) {
      const scale = fitScale();
      if (changed && run.output?.search.snapshot().query) {
        const match = run.model
          .searchViewportMatches()
          .find((span) => span.selected);
        if (match) {
          refs.viewport.scrollLeft = Math.max(
            0,
            match.startColumn * refs.cellWidth * scale -
              refs.viewport.clientWidth / 2,
          );
          refs.viewport.scrollTop = Math.max(
            0,
            match.row * refs.cellHeight * scale -
              refs.viewport.clientHeight / 2,
          );
        }
      }
      const target = followCursorScrollLeft(
        cursorSpan(run.model, refs.cellWidth, scale),
        refs.viewport,
        refs.following && !run.output?.search.snapshot().query,
      );
      if (target !== null) refs.viewport.scrollLeft = target;
    }
  };
  const schedule = () => {
    if (!run.frame && !run.disposed) run.frame = requestAnimationFrame(paint);
  };
  const state = {
    get focused() {
      return props.focused !== false;
    },
    get showing() {
      return !refs.hidden && !run.disposed;
    },
    get documentSuspended() {
      return document.hidden;
    },
    windowFocused: document.hasFocus(),
  };
  const blink = props.app
    ? new SurfaceBlink(state, false, true, schedule)
    : null;
  if (blink) {
    const sync = () =>
      blink.handleWindowFocus(document.hasFocus() && !document.hidden);
    window.addEventListener("focus", sync);
    window.addEventListener("blur", sync);
    document.addEventListener("visibilitychange", sync);
    run.stopBlink = () => {
      blink.clear();
      window.removeEventListener("focus", sync);
      window.removeEventListener("blur", sync);
      document.removeEventListener("visibilitychange", sync);
    };
  }
  refs.redraw = schedule;
  const profile = (): WebGlRendererProfile | null =>
    run.m
      ? {
          metrics: run.m,
          theme: run.theme,
          scale: run.m.scale,
          contrast: NO_TEXT_CONTRAST,
        }
      : null;
  const failed = (error: Error) => {
    if (run.disposed) return;
    refs.ended = true;
    setStatus("error");
    setMessage(error.message);
  };
  return {
    syncGrid,
    profile,
    schedule,
    failed,
  };
}

export type PanePaint = ReturnType<typeof createPaint>;
