import { commands, type TerminalColors } from "@/core/commands";
import type { AdaptedGhosttyTerminalModel } from "@/features/terminal/ghostty/AdaptedGhosttyTerminalModel";
import type { DeferredTerminalLinks } from "@/features/terminal/ghostty/core/terminalLinksLoader";
import { ensureGhosttyBlocks } from "@/features/terminal/ghostty/ghosttyBlockSessions";
import {
  rgbToInt,
  type TerminalFontMetrics,
} from "@/features/terminal/ghostty/gpu/terminalVisuals";
import type { TerminalSelectionController } from "@/features/terminal/ghostty/selection/TerminalSelectionController";
import type { WebGlCellRenderer } from "@/features/terminal/ghostty/webgl/WebGlCellRenderer";
import type { RemoteTerminalFeed } from "./feed";
import { fallbackTheme } from "./model";
import type { RemoteOutput } from "./output";
import type { PaneState } from "./paneState";
import { rememberScroll } from "./scrollMemory";

/** What the parts of one stream share and write to. */
interface StreamRun {
  cleanupEffects?: () => void;
  output?: RemoteOutput;
  stopBlink?: () => void;
  snapshotFeed: RemoteTerminalFeed | undefined;
  // A snapshot of the present stream is not on the canvas yet.
  undrawn: boolean;
  // The canvas shows output of an earlier stream.
  drawn: boolean;
  // `meta` came; its snapshot replaces the content next.
  replacing: boolean;
  // A hidden pane asks for its size before it opens the stream.
  sizing: boolean;
  disposed: boolean;
  source: EventSource | null;
  renderer: WebGlCellRenderer | null;
  model: AdaptedGhosttyTerminalModel | null;
  selectionController: TerminalSelectionController | null;
  links: DeferredTerminalLinks | null;
  linkPress: boolean;
  unbindLinkPress: (() => void) | null;
  m: TerminalFontMetrics | null;
  theme: ReturnType<typeof fallbackTheme>;
  frame: number;
  reconnectTimer: ReturnType<typeof setTimeout> | null;
  unsubscribeContext: (() => void) | null;
  onVisibility: (() => void) | null;
  connect: () => void;
  reapplyTheme: () => void;
  unsubDamage: (() => void) | null;
  exited: boolean;
}

/** One stream of a terminal: its colors, how it ends and how it comes back. */
export function createStream(
  pane: PaneState,
  hostEl: HTMLDivElement,
  ptyId: number,
) {
  const {
    props,
    setBackground,
    setStatus,
    setMessage,
    setBlockSurface,
    setHasSelection,
    setNatural,
    setBlockFrame,
    setScrolledBack,
    fitScale,
    cursorModel,
    setMetrics,
    activate,
    setFitting,
    setControl,
    fits,
    paneGrid,
    setActive,
    settleFit,
    refs,
  } = pane;
  const scrollKey = JSON.stringify([
    props.session,
    props.documentNonce,
    props.leafId,
    ptyId,
  ]);
  const run: StreamRun = {
    snapshotFeed: undefined,
    undrawn: false,
    drawn: false,
    replacing: false,
    sizing: false,
    disposed: false,
    source: null,
    renderer: null,
    model: null,
    selectionController: null,
    links: null,
    linkPress: false,
    unbindLinkPress: null,
    m: null,
    theme: fallbackTheme(),
    frame: 0,
    reconnectTimer: null,
    unsubscribeContext: null,
    onVisibility: null,
    connect: () => undefined,
    reapplyTheme: () => undefined,
    unsubDamage: null,
    exited: false,
  };
  if (props.app) setBackground(`rgb(${run.theme.background.join(" ")})`);
  // /app/ cells use the page's default colors, as the desktop terminal does.
  const colorModel = () => {
    if (!props.app || !run.model) return;
    run.model.setColors(
      rgbToInt(run.theme.foreground),
      rgbToInt(run.theme.background),
      rgbToInt(run.theme.cursor),
      run.theme.palette.map(rgbToInt),
    );
  };
  // Programs that ask for the terminal's colours must hear the ones drawn
  // here; the host's own window can have another theme.
  const tellColors = () => {
    if (
      !props.app ||
      props.canResize === false ||
      refs.hidden ||
      pane.control() === "other"
    )
      return;
    const { foreground, background, cursor, palette } = run.theme;
    void commands
      .ptySetColors(ptyId, {
        foreground,
        background,
        cursor,
        palette,
      } as TerminalColors)
      .catch(() => undefined);
  };
  // Theme switches rewrite the root's class and style.
  const themeObserver =
    props.app && typeof MutationObserver !== "undefined"
      ? new MutationObserver(() => {
          if (!run.disposed) run.reapplyTheme();
        })
      : null;
  themeObserver?.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["class", "style", "data-theme"],
  });
  refs.ended = false;
  refs.lastSent = null;
  setStatus("loading");
  setMessage(null);

  function cancelReconnect() {
    if (run.reconnectTimer !== null) {
      clearTimeout(run.reconnectTimer);
      run.reconnectTimer = null;
    }
  }

  function dispose() {
    if (run.disposed) return;
    run.disposed = true;
    refs.ended = true;
    refs.syncStream = null;
    themeObserver?.disconnect();
    run.unsubscribeContext?.();
    run.unsubscribeContext = null;
    cancelReconnect();
    props.activity?.reset();
    if (run.output) {
      props.onOutput?.(null);
      run.output.search.dispose();
      run.output = undefined;
    }
    refs.modelRef = null;
    run.source?.close();
    run.source = null;
    if (run.onVisibility)
      document.removeEventListener("visibilitychange", run.onVisibility);
    if (run.frame) cancelAnimationFrame(run.frame);
    clearTimeout(refs.fitTimer);
    refs.remeasure = undefined;
    run.stopBlink?.();
    refs.redraw = null;
    refs.feedRef = null;
    run.unsubDamage?.();
    run.unsubDamage = null;
    setBlockSurface(null);
    run.links?.dispose();
    run.links = null;
    run.unbindLinkPress?.();
    const previousSelection = run.selectionController;
    run.selectionController = null;
    if (refs.selectionRef === previousSelection) refs.selectionRef = null;
    previousSelection?.dispose();
    setHasSelection(false);
    if (props.blocks && props.leafId != null) {
      const state = ensureGhosttyBlocks(props.leafId);
      state.controller = null;
      state.model = null;
    }
    if (run.model && run.snapshotFeed) {
      rememberScroll(
        scrollKey,
        run.model.scrollPosition(),
        run.snapshotFeed.sequence,
      );
    }
    run.cleanupEffects?.();
    run.cleanupEffects = undefined;
    run.model?.dispose();
    run.renderer?.dispose();
  }

  function reconnectLater() {
    cancelReconnect();
    run.reconnectTimer = setTimeout(() => {
      run.reconnectTimer = null;
      if (!run.disposed) run.connect();
    }, 1000);
  }
  return {
    run,
    setNatural,
    refs,
    props,
    setBlockFrame,
    setScrolledBack,
    setHasSelection,
    fitScale,
    setStatus,
    setMessage,
    colorModel,
    cursorModel,
    setMetrics,
    setBlockSurface,
    hostEl,
    activate,
    setFitting,
    ptyId,
    setBackground,
    tellColors,
    setControl,
    fits,
    paneGrid,
    setActive,
    scrollKey,
    settleFit,
    cancelReconnect,
    dispose,
    reconnectLater,
  };
}

export type PaneStream = ReturnType<typeof createStream>;
