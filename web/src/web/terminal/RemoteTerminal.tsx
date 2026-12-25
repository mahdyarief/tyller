import { rememberScroll, resumeScroll } from "./scrollMemory";
import {
  EndedTerminal,
  type WorkerEnd,
} from "@/features/terminal/EndedTerminal";
import type { RemoteContext } from "@/core/remoteWorkspace";
import { subscribeRemoteContext } from "@/core/remoteWorkspace";
import type { AdaptedGhosttyTerminalModel } from "@/features/terminal/ghostty/AdaptedGhosttyTerminalModel";
import { GhosttyBlocks } from "@/features/terminal/ghostty/GhosttyBlocks";
import { ensureGhosttyBlocks } from "@/features/terminal/ghostty/ghosttyBlockSessions";
import {
  clipboardShortcut,
  ignoredForIme,
  isSmartCopy,
  type KeyContext,
} from "@/features/terminal/ghostty/input/keyRouting";
import {
  type MousePoint,
  wheelReports,
} from "@/features/terminal/ghostty/input/TerminalMouse";
import {
  cursorKeySequence,
  DEFAULT_SCROLL_SPEED,
  MAX_WHEEL_REPORTS_PER_EVENT,
  MODE_ALTERNATE_SCROLL,
  MODE_CURSOR_KEYS,
  WheelAccumulator,
  wheelLines,
  wheelRoute,
  wheelUnits,
} from "@/features/terminal/ghostty/input/terminalWheel";
import { fitTerminalViewport } from "@/features/terminal/ghostty/gpu/TerminalFit";
import {
  measureTerminalFont,
  rgbToInt,
  type TerminalFontMetrics,
} from "@/features/terminal/ghostty/gpu/terminalVisuals";
import { NO_TEXT_CONTRAST } from "@/features/terminal/ghostty/gpu/textContrast";
import {
  WebGlCellRenderer,
  type WebGlRendererProfile,
} from "@/features/terminal/ghostty/webgl/WebGlCellRenderer";
import { commands, type TerminalColors } from "@/core/commands";
import { writeClipboardText } from "@/core/textClipboard";
import { isPrimaryModifierPressed } from "@/core/platform";
import type { WorkspaceEnv } from "@/core/commands";
import {
  type DeferredTerminalLinks,
  deferTerminalLinks,
} from "@/features/terminal/ghostty/core/terminalLinksLoader";
import type { TerminalLinkHit } from "@/features/terminal/ghostty/core/terminalLinks";
import { TerminalSelectionController } from "@/features/terminal/ghostty/selection/TerminalSelectionController";
import { toast } from "@/ui/toast";
import type { RemoteTab } from "@/web/tabs";
import {
  createEffect,
  createMemo,
  createSignal,
  Loading,
  Show,
  untrack,
} from "solid-js";
import { documentQuery, sendInput, sendResize } from "../api";
import { RemoteTerminalFeed } from "./feed";
import {
  finishWarm,
  hurryWarm,
  keepHidden,
  MAX_HIDDEN,
  offerWarm,
  showPane,
  type WarmPane,
} from "./hiddenPanes";
import { encodeKeydown, encodePaste } from "./input";
import {
  createRemoteModel,
  fallbackTheme,
  gpuThemeFromRemote,
  loadGhosttyCore,
  WEB_TERMINAL_FONT,
} from "./model";
import {
  applyStickyMods,
  encodeRowKey,
  NO_MODS,
  type RowKeyCode,
  type StickyMods,
} from "./namedKey";
import { RemoteBlockOverlay } from "./RemoteBlockOverlay";
import {
  registerRemotePty,
  setRemotePtyFocus,
  setRemotePtyModel,
} from "./remoteFileDrop";
import { attachSoftKeyboard, type SoftKeyboard } from "./softKeyboard";
import { TypingBar } from "./TypingBar";
import {
  type CursorSpan,
  clampZoom,
  cursorInView,
  fittedScale,
  followCursorScrollLeft,
  type GridSize,
  gridCssSize,
  parseStoredZoom,
  readingScale,
  resizeToSend,
  viewportCanScroll,
  ZOOM_KEY,
} from "./view";

/** The key events an input method owns are the same as on the desktop. */
const IME_CONTEXT: KeyContext = {
  isMac: false,
  isWindows: false,
  optionIsMeta: () => false,
  composing: () => false,
  alternateScreen: () => false,
  kittyFlags: () => 0,
};

/** A shorter wait shows nothing: a text that only flashes looks like a fault. */
const SLOW_MS = 500;

function isMacPlatform(): boolean {
  const userAgent =
    typeof navigator === "undefined" ? "" : (navigator.userAgent ?? "");
  return /Mac|iPhone|iPad/.test(userAgent);
}

/** True once `waiting` has lasted `SLOW_MS`. */
function createSlow(waiting: () => boolean) {
  const [slow, setSlow] = createSignal(false);
  createEffect(waiting, (value) => {
    if (!value) return;
    const timer = setTimeout(() => setSlow(true), SLOW_MS);
    return () => {
      clearTimeout(timer);
      setSlow(false);
    };
  });
  return slow;
}

/** A terminal still to come: said only when it takes long. */
function Connecting(props: { onMount?: () => void }) {
  const slow = createSlow(() => true);
  return (
    <p
      ref={() => props.onMount?.()}
      role="status"
      class="p-4 text-sm text-muted-foreground"
    >
      {slow() && "Connecting..."}
    </p>
  );
}

/** The longest wait for the shell to take this pane's size. */
const FIT_MS = 400;

type Status = "loading" | "live" | "reconnecting" | "closed" | "error";

/** Whether the zoomed drawing is scrolled up from its newest lines. */
export function isAwayFromBottom(el: {
  scrollTop: number;
  clientHeight: number;
  scrollHeight: number;
}): boolean {
  return el.scrollHeight - el.scrollTop - el.clientHeight > 8;
}

function cursorSpan(
  model: AdaptedGhosttyTerminalModel,
  cellWidth: number,
  scale: number,
): CursorSpan {
  const left = model.cursor().x * cellWidth * scale;
  return { left, right: left + cellWidth * scale };
}

/**
 * One terminal as the browser sees it. Ported from React RemoteTerminal.
 * Replies are suppressed during snapshot/replay: the model has no reply
 * sink while the feed is replaying, and live replies go nowhere (the
 * controller has no sink either) — output is display-only here.
 */
export function RemoteTerminal(props: {
  ptyId: number;
  leafId?: number;
  blocks?: boolean;
  typing?: boolean;
  /** Show the mobile key bar; defaults to `typing` (§8.2). */
  typingBar?: boolean;
  canResize?: boolean;
  documentNonce?: string;
  /** App pages bind their session on HTTP and SSE; the monitor omits it. */
  session?: string;
  /** /app/: draws with the page's own terminal theme, as the desktop does,
   * and shows the desktop's one-row key bar. The monitor keeps the host's
   * colors and its composer. */
  app?: boolean;
  allowInput?: (bytes: Uint8Array, paste?: boolean) => boolean;
  focused?: boolean;
  /** A kept pane that is not shown: it holds its last frame, without a stream. */
  hidden?: boolean;
  /** Streams although hidden, until its first content is drawn. */
  warm?: boolean;
  /** A new stream starts, its first content is drawn, or it broke. */
  onStream?: (state: "opening" | "drawn" | "lost") => void;
  /** Its process ended; the last screen stays. */
  onExit?: () => void;
  /** The pane says itself that the terminal ended. */
  ended?: boolean;
  /** The pane changed its size while it was hidden: its picture is old. */
  onStale?: () => void;
  /** /app/: the desktop's cursor setting, as React's browser app used. */
  cursorStyle?: "block" | "underline" | "bar";
  cursorBlink?: boolean;
  /** The desktop's setting: Ctrl+C copies a selection. Defaults true. */
  smartCopyPaste?: boolean;
  /** Ctrl/Cmd+click on a link or a path, as in the desktop window. */
  onOpenLink?: (hit: TerminalLinkHit) => void;
}) {
  const [background, setBackground] = createSignal<string | undefined>();
  const [mods, setMods] = createSignal<StickyMods>(NO_MODS);
  const [status, setStatus] = createSignal<Status>("loading");
  const slowOpening = createSlow(() => status() === "loading" && !props.hidden);
  const [message, setMessage] = createSignal<string | null>(null);
  const [natural, setNatural] = createSignal({ width: 0, height: 0 });
  const [box, setBox] = createSignal({ width: 0, height: 0 });
  const [zoom, setZoom] = createSignal(() => {
    try {
      return parseStoredZoom(localStorage.getItem(ZOOM_KEY));
    } catch {
      return 1;
    }
  });
  const [awayFromBottom, setAwayFromBottom] = createSignal(false);
  const [metrics, setMetrics] = createSignal<TerminalFontMetrics | null>(null);
  const [active, setActive] = createSignal(0);
  const [scrolledBack, setScrolledBack] = createSignal(false);
  const [hasSelection, setHasSelection] = createSignal(false);
  const [blockSurface, setBlockSurface] = createSignal<{
    controller: GhosttyBlocks;
    cellHeight: number;
  } | null>(null);
  /** Counts the pictures of a Blocks tab. */
  const [blockFrame, setBlockFrame] = createSignal(0);

  let viewport: HTMLDivElement | undefined;
  let input: HTMLTextAreaElement | undefined;
  let softKeyboard: SoftKeyboard | undefined;
  // A shown terminal takes the keyboard, as on the desktop. The browser
  // refuses it while the pane is still hidden, so try once more.
  createEffect(
    () => props.app && props.focused !== false && !props.hidden,
    (focused) => {
      if (!focused) return;
      // The shell can arrive late: never pull the keyboard out of a field the
      // user is typing in meanwhile.
      const typing = (el: Element | null) =>
        el instanceof HTMLElement &&
        (el.isContentEditable || el.matches("input, textarea, select")) &&
        !el.closest("[data-terminal-drop-leaf]");
      const take = () => {
        if (document.activeElement !== input && !typing(document.activeElement))
          input?.focus({ preventScroll: true });
      };
      take();
      const frame = requestAnimationFrame(take);
      return () => cancelAnimationFrame(frame);
    },
  );
  const [hostEl, setHostEl] = createSignal<HTMLDivElement | null>(null);
  let modelRef: AdaptedGhosttyTerminalModel | null = null;
  let gridBox: HTMLDivElement | undefined;
  let selectionRef: TerminalSelectionController | null = null;
  const [restarts, setRestarts] = createSignal(0);
  let syncStream: (() => void) | null = null;
  // Nothing draws or streams any more; showing the pane opens it anew.
  let ended = false;
  let hidden = false;
  let warm = false;
  const isHidden = createMemo(() => props.hidden === true);
  let cellWidth = 0;
  let cellHeight = 0;
  const wheelMotion = new WheelAccumulator();
  let swipe: { y: number } | null = null;
  let following = true;
  let lastSent: GridSize | null = null;
  // The present stream told the shell's size; `arrived`: just now.
  let sizeKnown = false;
  let arrived = false;
  // While the shell gets this pane's size, the last picture stays, unscaled.
  const [fitting, setFitting] = createSignal(true);
  let fitTimer: ReturnType<typeof setTimeout> | undefined;
  let feedRef: RemoteTerminalFeed | null = null;
  let redraw: (() => void) | null = null;
  const settleFit = () => {
    clearTimeout(fitTimer);
    feedRef?.unwant();
    setFitting(false);
    redraw?.();
  };
  // `metrics` at once: a signal shows a new value only after the task.
  let fontRef: TerminalFontMetrics | null = null;
  const paneGrid = (): GridSize | null => {
    const font = fontRef;
    const fitted = font && fitTerminalViewport(box().width, box().height, font);
    return fitted ? { cols: fitted.cols, rows: fitted.rows } : null;
  };
  let beforeFit: { ptyId: number; size: GridSize } | null = null;
  let pinch: { distance: number; zoom: number } | null = null;

  const cursorModel = (model: AdaptedGhosttyTerminalModel) => {
    if (props.app && props.cursorStyle)
      model.setCursorOptions(props.cursorStyle, props.cursorBlink ?? false);
  };
  createEffect(
    () => [props.cursorStyle, props.cursorBlink, metrics()] as const,
    () => {
      if (modelRef) cursorModel(modelRef);
    },
  );
  const fits = () => props.canResize === true;
  const activate = () => {
    if (fits()) setActive((n) => n + 1);
    input?.focus({ preventScroll: true });
  };
  const fitScale = () =>
    fits()
      ? fitting()
        ? 1
        : fittedScale(box(), natural())
      : readingScale(box().width, natural().width, zoom());

  createEffect(
    () => viewport !== undefined,
    () => {
      if (!viewport) return;
      const measure = () => {
        const el = viewport!;
        // Not displayed: keep the last real size for the first frame back.
        if (!el.clientWidth && !el.clientHeight) return;
        setBox((prev) =>
          prev.width === el.clientWidth && prev.height === el.clientHeight
            ? prev
            : { width: el.clientWidth, height: el.clientHeight },
        );
      };
      const observer = new ResizeObserver(measure);
      observer.observe(viewport);
      measure();
      return () => observer.disconnect();
    },
  );

  createEffect(zoom, (value) => {
    try {
      localStorage.setItem(ZOOM_KEY, String(value));
    } catch {
      // storage unavailable
    }
  });

  createEffect(fits, (isFit) => {
    if (!isFit) return;
    const wake = () => {
      if (document.visibilityState === "visible") setActive((n) => n + 1);
    };
    document.addEventListener("visibilitychange", wake);
    window.addEventListener("focus", wake);
    return () => {
      document.removeEventListener("visibilitychange", wake);
      window.removeEventListener("focus", wake);
    };
  });

  // One resize per real size change, debounced. Replay resize events never
  // drive this, so two views cannot answer each other forever.
  createEffect(
    () =>
      [
        fits() && !isHidden(),
        metrics(),
        box(),
        props.ptyId,
        active(),
      ] as const,
    ([fit, font, bounds, id]) => {
      clearTimeout(fitTimer);
      if (!fit || !font || !bounds.width || !bounds.height || !sizeKnown) return;
      const current = () =>
        feedRef && { cols: feedRef.cols, rows: feedRef.rows };
      const target = untrack(paneGrid);
      if (!resizeToSend(target, null, current())) {
        settleFit();
        return;
      }
      setFitting(true);
      // A visit fits at once; a pane being dragged waits until it rests.
      const wait = arrived ? 0 : 150;
      arrived = false;
      const timer = setTimeout(() => {
        const shell = current();
        // A host that does not answer must not hold the picture.
        fitTimer = setTimeout(() => {
          lastSent = null;
          settleFit();
        }, FIT_MS);
        const next = resizeToSend(target, lastSent, current());
        if (!next) return;
        if (shell && beforeFit?.ptyId !== id) {
          beforeFit = { ptyId: id, size: shell };
        }
        lastSent = next;
        void sendResize(
          id,
          next,
          props.documentNonce ?? "",
          props.session,
        ).catch(() => {
          lastSent = null;
          settleFit();
        });
      }, wait);
      return () => clearTimeout(timer);
    },
  );

  // Fit turned off: restore the previous shell size once.
  createEffect(fits, (isFit) => {
    if (isFit) return;
    const before = beforeFit;
    beforeFit = null;
    if (hidden || before?.ptyId !== props.ptyId) return;
    void sendResize(
      props.ptyId,
      before.size,
      props.documentNonce ?? "",
      props.session,
    ).catch(() => undefined);
  });

  createEffect(
    isHidden,
    (value) => {
      hidden = value;
      if (!hidden && ended) {
        setRestarts((n) => n + 1);
        return;
      }
      if (!hidden && props.leafId != null) {
        // The view drops both while the pane is hidden.
        if (modelRef) setRemotePtyModel(props.leafId, modelRef);
        if (input) setRemotePtyFocus(props.leafId, () => input?.focus());
      }
      syncStream?.();
    },
  );

  // The size a hidden pane was drawn at.
  let drawnBox: { width: number; height: number } | null = null;
  createEffect(
    () => [isHidden(), box()] as const,
    ([hide, bounds]) => {
      if (!hide) {
        drawnBox = null;
        return;
      }
      if (!drawnBox?.width) drawnBox = bounds;
      if (drawnBox.width === bounds.width && drawnBox.height === bounds.height)
        return;
      const timer = setTimeout(() => {
        drawnBox = bounds;
        props.onStale?.();
      }, 500);
      return () => clearTimeout(timer);
    },
  );

  createEffect(
    () => props.warm === true,
    (value) => {
      warm = value;
      syncStream?.();
    },
  );

  createEffect(
    () => [hostEl(), props.ptyId, restarts()] as const,
    ([hostEl, ptyId]) => {
      if (!hostEl) return;
      return startFeed(hostEl, ptyId);
    },
  );

  function startFeed(hostEl: HTMLDivElement, ptyId: number): () => void {
    const scrollKey = JSON.stringify([props.session, props.documentNonce, props.leafId, ptyId]);
    let snapshotFeed: RemoteTerminalFeed | undefined;
    // A snapshot of the present stream is not on the canvas yet.
    let undrawn = false;
    // The canvas shows output of an earlier stream.
    let drawn = false;
    // `meta` came; its snapshot replaces the content next.
    let replacing = false;
    // A hidden pane asks for its size before it opens the stream.
    let sizing = false;
    let disposed = false;
    let source: EventSource | null = null;
    let renderer: WebGlCellRenderer | null = null;
    let model: AdaptedGhosttyTerminalModel | null = null;
    let selectionController: TerminalSelectionController | null = null;
    let links: DeferredTerminalLinks | null = null;
    let linkPress = false;
    let unbindLinkPress: (() => void) | null = null;
    let m: TerminalFontMetrics | null = null;
    let theme = fallbackTheme();
    if (props.app) setBackground(`rgb(${theme.background.join(" ")})`);
    let frame = 0;
    let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
    let unsubscribeContext: (() => void) | null = null;
    let onVisibility: (() => void) | null = null;
    let connect: () => void = () => undefined;
    let reapplyTheme: () => void = () => undefined;
    // /app/ cells use the page's default colors, as the desktop terminal does.
    const colorModel = () => {
      if (!props.app || !model) return;
      model.setColors(
        rgbToInt(theme.foreground),
        rgbToInt(theme.background),
        rgbToInt(theme.cursor),
        theme.palette.map(rgbToInt),
      );
    };
    // Programs that ask for the terminal's colours must hear the ones drawn
    // here; the host's own window can have another theme.
    const tellColors = () => {
      if (!props.app) return;
      const { foreground, background, cursor, palette } = theme;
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
            if (!disposed) reapplyTheme();
          })
        : null;
    themeObserver?.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class", "style", "data-theme"],
    });
    let unsubDamage: (() => void) | null = null;
    let exited = false;
    ended = false;
    lastSent = null;
    setStatus("loading");
    setMessage(null);

    function cancelReconnect() {
      if (reconnectTimer !== null) {
        clearTimeout(reconnectTimer);
        reconnectTimer = null;
      }
    }

    function dispose() {
      if (disposed) return;
      disposed = true;
      ended = true;
      syncStream = null;
      themeObserver?.disconnect();
      unsubscribeContext?.();
      unsubscribeContext = null;
      cancelReconnect();
      modelRef = null;
      source?.close();
      source = null;
      if (onVisibility)
        document.removeEventListener("visibilitychange", onVisibility);
      if (frame) cancelAnimationFrame(frame);
      clearTimeout(fitTimer);
      redraw = null;
      feedRef = null;
      unsubDamage?.();
      unsubDamage = null;
      setBlockSurface(null);
      links?.dispose();
      links = null;
      unbindLinkPress?.();
      const previousSelection = selectionController;
      selectionController = null;
      if (selectionRef === previousSelection) selectionRef = null;
      previousSelection?.dispose();
      setHasSelection(false);
      if (props.blocks && props.leafId != null) {
        const state = ensureGhosttyBlocks(props.leafId);
        state.controller = null;
        state.model = null;
      }
      if (model && snapshotFeed) {
        rememberScroll(scrollKey, model.scrollPosition(), snapshotFeed.sequence);
      }
      model?.dispose();
      renderer?.dispose();
    }

    function reconnectLater() {
      cancelReconnect();
      reconnectTimer = setTimeout(() => {
        reconnectTimer = null;
        if (!disposed) connect();
      }, 1000);
    }

    // Publish the grid and its CSS transform with the canvas frame that shows
    // it: a frame held back must keep its own size.
    const syncGrid = () => {
      if (!m || !model) return;
      const size = gridCssSize(model.cols, model.rows, m);
      setNatural((prev) =>
        prev.width === size.width && prev.height === size.height ? prev : size,
      );
      cellWidth = model.cols ? size.width / model.cols : 0;
      cellHeight = model.rows ? size.height / model.rows : 0;
    };
    const paint = () => {
      frame = 0;
      if (!renderer || !model || disposed) return;
      links?.invalidate();
      if (replacing && snapshotFeed) return;
      // The last picture stays until the shell has this size.
      if (feedRef?.waiting && drawn) return;
      if (model.deferPresentation()) return;
      syncGrid();
      selectionController?.reconcile();
      renderer.resize(model.cols, model.rows);
      renderer.render({
        model,
        damage: model.consumeDamage(),
        // Before the first snapshot this only warms the renderer up.
        cursorVisible: snapshotFeed !== undefined,
        textBlinkVisible: true,
        selection: selectionController?.normalizedBounds() ?? null,
        searchMatchAt: () => 0,
      });
      if (undrawn) {
        undrawn = false;
        props.onStream?.("drawn");
      }
      // Here and not per damage: the model reports only the first after a
      // picture, which can come before the shell's mark.
      if (props.blocks) {
        if (props.leafId != null) ensureGhosttyBlocks(props.leafId).changed();
        setBlockFrame((n) => n + 1);
      }
      if (!m) return;
      const back = model.scrollPosition().offset > 0;
      setScrolledBack((prev) => (prev === back ? prev : back));
      setHasSelection(selectionController?.value != null);
      if (viewport && cellWidth) {
        const scale = fitScale();
        const target = followCursorScrollLeft(
          cursorSpan(model, cellWidth, scale),
          viewport,
          following,
        );
        if (target !== null) viewport.scrollLeft = target;
      }
    };
    const schedule = () => {
      if (!frame && !disposed) frame = requestAnimationFrame(paint);
    };
    redraw = schedule;
    const profile = (): WebGlRendererProfile | null =>
      m
        ? { metrics: m, theme, scale: m.scale, contrast: NO_TEXT_CONTRAST }
        : null;
    const failed = (error: Error) => {
      if (disposed) return;
      ended = true;
      setStatus("error");
      setMessage(error.message);
    };

    void (async () => {
      try {
        const core = await loadGhosttyCore();
        if (disposed) return;
        let controller: GhosttyBlocks | null = null;
        model = createRemoteModel(core, 80, 24, (event) =>
          controller?.handle(event, ""),
        );
        if (props.blocks) controller = new GhosttyBlocks(model);
        if (props.blocks && props.leafId != null && controller) {
          const state = ensureGhosttyBlocks(props.leafId);
          state.controller = controller;
          state.model = model as never;
        }
        colorModel();
        cursorModel(model);
        m = await measureTerminalFont(WEB_TERMINAL_FONT);
        if (disposed) return;
        fontRef = m;
        setMetrics(m);
        syncGrid();
        if (controller) {
          setBlockSurface({ controller, cellHeight: m.cellHeight });
        }
        const initial = profile();
        if (!initial) return;
        modelRef = model;
        selectionController = new TerminalSelectionController({
          model,
          target: input ?? hostEl,
          cellSize: () => ({
            width: cellWidth * fitScale(),
            height: cellHeight * fitScale(),
          }),
          // The selection listens on the input, above the box the links listen
          // on: a press it takes never reaches them.
          shouldIgnoreTarget: () => linkPress,
          selectWhileMouseTracking: true,
          touchSelection: true,
          onSelectionPress: activate,
          onChange: () => {
            setHasSelection(selectionController?.value != null);
            schedule();
          },
        });
        selectionRef = selectionController;
        const shown = model;
        if (props.onOpenLink && gridBox) {
          // The unscaled box: its corner is the grid's, and a cell there has
          // the size the pointer sees.
          const box = gridBox;
          // Before the input hears the press: is it a click on a shown link?
          const onPress = (event: PointerEvent) => {
            linkPress =
              isPrimaryModifierPressed(event) && box.style.cursor === "pointer";
          };
          box.addEventListener("pointerdown", onPress, true);
          unbindLinkPress = () =>
            box.removeEventListener("pointerdown", onPress, true);
          links = deferTerminalLinks({
            target: gridBox,
            keyTarget: window,
            isModifier: isPrimaryModifierPressed,
            model: shown,
            // This pane has no scrollbar of its own.
            scrollbar: document.createElement("div"),
            geometry: () => ({
              cellWidth: cellWidth * fitScale(),
              cellHeight: cellHeight * fitScale(),
              shiftY: 0,
              color: `rgb(${theme.foreground.join(" ")})`,
            }),
            onActivate: (hit) => props.onOpenLink?.(hit),
          });
        }
        // Showing a hidden pane registers it.
        if (props.leafId != null && !hidden)
          setRemotePtyModel(props.leafId, model);
        const feed = new RemoteTerminalFeed(model);
        feedRef = feed;
        // No reply sink: replayed output (and live output) sends no replies.
        model.setReplySink(null);
        connect = () => {
          undrawn = false;
          drawn = feed.sequence > 0;
          sizeKnown = false;
          lastSent = null;
          setFitting(true);
          props.onStream?.("opening");
          const events = new EventSource(
            `/api/pty/${ptyId}/stream${documentQuery(
              props.documentNonce ?? "",
              props.session,
            )}`,
            { withCredentials: true },
          );
          source = events;
          const applyTheme = () => {
            const next = props.app
              ? fallbackTheme()
              : feed.theme
                ? gpuThemeFromRemote(feed.theme, theme)
                : theme;
            const changed =
              next.background.join() !== theme.background.join() ||
              next.foreground.join() !== theme.foreground.join() ||
              next.cursor.join() !== theme.cursor.join();
            theme = next;
            if (props.app) setBackground(`rgb(${next.background.join(" ")})`);
            if (changed) {
              colorModel();
              tellColors();
            }
            const nextProfile = profile();
            if (changed && nextProfile) {
              renderer?.configure(nextProfile, schedule, failed);
              schedule();
            }
          };
          events.addEventListener("open", () => {
            if (disposed) return;
            setStatus("live");
            tellColors();
          });
          reapplyTheme = applyTheme;
          events.addEventListener("meta", (event) => {
            if (disposed) return;
            try {
              feed.meta(JSON.parse((event as MessageEvent<string>).data));
            } catch {
              return;
            }
            replacing = true;
            if (!hidden && fits()) {
              const target = resizeToSend(paneGrid(), null, {
                cols: feed.cols,
                rows: feed.rows,
              });
              if (target) feed.want(target);
            }
            applyTheme();
            setStatus("live");
            // Fit once, now that the shell's size is known.
            sizeKnown = true;
            arrived = true;
            setActive((n) => n + 1);
            schedule();
          });
          events.addEventListener("snapshot", (event) => {
            if (disposed) return;
            const msg = event as MessageEvent<string>;
            // Explicit new baseline only: reset here, never on data.
            if (model && snapshotFeed) {
              rememberScroll(scrollKey, model.scrollPosition(), snapshotFeed.sequence);
            }
            feed.snapshot(msg.lastEventId, msg.data);
            snapshotFeed = feed;
            replacing = false;
            undrawn = true;
            if (model) {
              const offset = resumeScroll(scrollKey, model.scrollPosition().history, feed.sequence, feed.truncated);
              if (offset) model.scrollTo(offset);
            }
            schedule();
          });
          events.addEventListener("data", (event) => {
            if (disposed) return;
            const msg = event as MessageEvent<string>;
            feed.data(msg.lastEventId, msg.data);
            schedule();
          });
          events.addEventListener("resize", (event) => {
            if (disposed) return;
            try {
              feed.resize(JSON.parse((event as MessageEvent<string>).data));
              lastSent = null;
              settleFit();
            } catch {
              return;
            }
            schedule();
          });
          events.addEventListener("exit", (event) => {
            if (disposed) return;
            exited = true;
            cancelReconnect();
            try {
              feed.exit(JSON.parse((event as MessageEvent<string>).data));
            } catch {
              /* keep closed state */
            }
            setStatus("closed");
            props.onExit?.();
            events.close();
            if (source === events) source = null;
            schedule();
          });
          events.addEventListener("access", () => {
            if (disposed) return;
            props.onStream?.("lost");
            setStatus((prev) => (prev === "closed" ? prev : "error"));
            setMessage("Access to this terminal was revoked.");
            dispose();
          });
          events.addEventListener("error", () => {
            if (disposed) return;
            props.onStream?.("lost");
            const closed =
              events.readyState === (globalThis.EventSource?.CLOSED ?? 2);
            if (closed) {
              setStatus((prev) => (prev === "closed" ? prev : "error"));
              setMessage("The terminal stream was refused.");
              dispose();
              return;
            }
            setStatus((prev) => (prev === "closed" ? prev : "reconnecting"));
            // It would also retry by itself, next to the one opened below.
            events.close();
            reconnectLater();
          });
        };
        const paused = () =>
          (hidden && !warm) || document.visibilityState === "hidden";
        const open = () => {
          // Shown meanwhile: the visit does not wait for that answer.
          if (sizing && hidden) return;
          const size = hidden && fits() ? paneGrid() : null;
          if (!size) {
            connect();
            return;
          }
          // Nobody sees the shell redraw now. Refused: drawn as it is.
          sizing = true;
          void sendResize(
            ptyId,
            size,
            props.documentNonce ?? "",
            props.session,
            true,
          )
            .catch(() => undefined)
            .then(() => {
              sizing = false;
              if (!disposed && !source && !exited && !paused() && reconnectTimer === null)
                connect();
            });
        };
        onVisibility = () => {
          if (disposed) return;
          if (paused()) {
            cancelReconnect();
            source?.close();
            source = null;
          } else if (!source && !exited) {
            cancelReconnect();
            open();
          }
        };
        document.addEventListener("visibilitychange", onVisibility);
        syncStream = onVisibility;
        unsubscribeContext = subscribeRemoteContext(() => {
          if (!disposed) dispose();
        });
        // Asked for first: the renderer is built while the host answers.
        if (!paused()) open();
        renderer = new WebGlCellRenderer();
        renderer.configure(initial, schedule, failed);
        renderer.attach(hostEl);
        unsubDamage = model.subscribeDamage(schedule);
        schedule();
      } catch (error) {
        if (disposed) return;
        // `connect` assigned it, which the type checker does not see.
        (source as EventSource | null)?.close();
        source = null;
        ended = true;
        setStatus("error");
        setMessage(error instanceof Error ? error.message : String(error));
      }
    })();
    return dispose;
  }

  const post = (bytes: Uint8Array, paste = false) => {
    if (hidden || !props.typing || props.allowInput?.(bytes, paste) === false) return;
    void sendInput(
      props.ptyId,
      bytes,
      props.documentNonce ?? "",
      props.session,
    ).catch(() => undefined);
  };

  /** Anything but the soft keyboard's own text, which mirrors its field. */
  const sendBytes = (bytes: Uint8Array, paste = false) => {
    softKeyboard?.reset();
    post(bytes, paste);
  };

  // The Ctrl+V whose paste event is due: the program gets the key when the
  // clipboard holds no text.
  let pasteKey: KeyboardEvent | null = null;

  const handleKeyDown = (event: KeyboardEvent) => {
    pasteKey = null;
    const isMac = isMacPlatform();
    if (ignoredForIme(event, { ...IME_CONTEXT, isMac })) return;
    const clipboard = clipboardShortcut(event, { isMac });
    const smart = isSmartCopy(event, {
      isMac,
      smartCopyPaste: () => props.smartCopyPaste ?? true,
      hasSelection: () => Boolean(selectedText()),
    });
    if (clipboard === "copy" || smart) {
      event.preventDefault();
      void copySelection().then((copied) => {
        if (copied === null) toast.error("Could not copy to the clipboard");
        else if (copied && smart) {
          selectionRef?.clear();
          modelRef?.setSelection(null);
        }
      });
      return;
    }
    if (clipboard === "paste") {
      if (event.ctrlKey && !event.shiftKey) pasteKey = event;
      return;
    }
    const model = modelRef;
    if (!props.typing || !model) return;
    const bytes = encodeKeydown(model, event, mods());
    if (!bytes) return;
    event.preventDefault();
    setMods(NO_MODS);
    sendBytes(bytes);
  };

  const sendKey = (code: RowKeyCode) => {
    const model = modelRef;
    if (model) sendBytes(encodeRowKey(model, code, mods()));
    setMods(NO_MODS);
  };
  const sendChar = (char: string) => {
    sendBytes(applyStickyMods(new TextEncoder().encode(char), mods()));
    setMods(NO_MODS);
  };

  const isLatched = () => mods().ctrl || mods().alt || mods().shift;

  const attachInput = (el: HTMLTextAreaElement) => {
    const coarse =
      typeof matchMedia === "function" &&
      matchMedia("(pointer: coarse)").matches;
    softKeyboard = attachSoftKeyboard(el, {
      keepText: coarse,
      streamComposition: coarse && !isMacPlatform(),
      latched: isLatched,
      onEdit: (backspaces, text) => {
        const model = modelRef;
        if (!model) return;
        const latched = mods();
        const once = isLatched();
        const back = encodeRowKey(model, "Backspace", text ? NO_MODS : latched);
        const bytes = Array.from({ length: backspaces }, () => [...back]).flat();
        if (text)
          bytes.push(
            ...applyStickyMods(new TextEncoder().encode(text), latched),
          );
        post(Uint8Array.from(bytes));
        if (!once) return;
        // The field holds the letter, the line does not.
        softKeyboard?.reset();
        setMods(NO_MODS);
      },
      onEnter: () => sendKey("Enter"),
      onPaste: (text) => {
        if (modelRef) sendBytes(encodePaste(modelRef, text), true);
      },
    });
  };

  const handlePaste = (event: ClipboardEvent) => {
    const model = modelRef;
    const text = event.clipboardData?.getData("text") ?? "";
    const key = pasteKey;
    pasteKey = null;
    if (!props.typing || !model) return;
    if (!text) {
      const bytes = key && encodeKeydown(model, key);
      if (!bytes) return;
      event.preventDefault();
      sendBytes(bytes);
      return;
    }
    event.preventDefault();
    sendBytes(encodePaste(model, text), true);
  };

  /** A wheel turn or a swipe, positive toward newer output, as the desktop routes it. */
  const scroll = (point: MousePoint, delta: number, deltaMode = 0) => {
    const model = modelRef;
    if (!model || !input) return;
    const modes = model.modes();
    const route =
      props.typing && !hidden
        ? wheelRoute({
            mouseTracking: modes.mouseTracking,
            shiftKey: point.shiftKey,
            alternateScreen: modes.alternateScreen,
            alternateScroll: model.mode(MODE_ALTERNATE_SCROLL),
          })
        : "scrollback";
    // Ctrl+wheel and a trackpad pinch zoom the page.
    if (route !== "scrollback" && point.ctrlKey) return;
    const cell = {
      width: cellWidth * fitScale(),
      height: cellHeight * fitScale(),
    };
    const count = wheelMotion.push(
      route,
      wheelUnits(
        route,
        wheelLines(
          delta,
          deltaMode,
          cell.height,
          model.rows,
          DEFAULT_SCROLL_SPEED,
        ),
      ),
      route === "scrollback" ? undefined : MAX_WHEEL_REPORTS_PER_EVENT,
    );
    if (count === 0) return;
    if (route === "scrollback") {
      if (model.scrollBy(count))
        setScrolledBack(model.scrollPosition().offset > 0);
      return;
    }
    const up = count < 0;
    const times = Math.abs(count);
    const bytes =
      route === "arrows"
        ? new TextEncoder().encode(
            cursorKeySequence(
              up ? "up" : "down",
              model.mode(MODE_CURSOR_KEYS),
            ).repeat(times),
          )
        : wheelReports(
            { model, pointerTarget: input, cellSize: () => cell },
            point,
            up,
            times,
          );
    // As a paste: refused during a tab switch, it must not hold back what is
    // typed next.
    if (bytes) sendBytes(bytes, true);
  };

  const selectedText = () => {
    const model = modelRef;
    if (!model) return null;
    selectionRef?.reconcile();
    const sel = selectionRef ? selectionRef.value : model.trackedSelection();
    return sel ? model.selectionText(sel) : null;
  };

  const copySelection = async () => {
    const text = selectedText();
    if (!text) return false;
    try {
      await writeClipboardText(text);
      return true;
    } catch {
      // Clipboard unavailable; selection stays.
      return null;
    }
  };

  const copyWithFeedback = async () => {
    const copied = await copySelection();
    if (copied === false) toast.info("Select text in the terminal first");
    else if (copied === null) toast.error("Could not copy to the clipboard");
    else toast.success("Copied");
  };

  createEffect(
    () => [fitScale(), natural().height] as const,
    () => {
      if (viewport) setAwayFromBottom(isAwayFromBottom(viewport));
    },
  );

  const pinchDistance = (touches: TouchList) =>
    Math.hypot(
      touches[0]!.clientX - touches[1]!.clientX,
      touches[0]!.clientY - touches[1]!.clientY,
    );

  return (
    <div
      data-terminal-drop-leaf={props.leafId}
      class="relative flex h-full min-h-0 w-full flex-col"
      style={
        fits() ? { "padding-bottom": "env(safe-area-inset-bottom)" } : undefined
      }
    >
      <div class="relative min-h-0 flex-1">
        <div
          ref={viewport}
          class={[
            fits() ? "h-full overflow-hidden" : "h-full overflow-auto",
            !props.app && "bg-black",
          ]}
          style={{
            "touch-action": "pan-x",
            background: props.app ? background() : undefined,
          }}
          onPointerDown={fits() ? () => setActive((n) => n + 1) : undefined}
          onWheel={(event) => {
            const el = event.currentTarget;
            // A browser turns Shift+wheel into sideways motion.
            const dy =
              event.shiftKey && !event.deltaY ? event.deltaX : event.deltaY;
            if (!viewportCanScroll(dy, el)) scroll(event, dy, event.deltaMode);
          }}
          onScroll={(event) => {
            const el = event.currentTarget;
            setAwayFromBottom(isAwayFromBottom(el));
            const model = modelRef;
            if (model && cellWidth) {
              following = cursorInView(
                cursorSpan(model, cellWidth, fitScale()),
                el,
              );
            }
          }}
          onTouchStart={(event) => {
            swipe =
              event.touches.length === 1
                ? { y: event.touches[0]!.clientY }
                : null;
            if (event.touches.length === 2 && !fits()) {
              pinch = { distance: pinchDistance(event.touches), zoom: zoom() };
            }
          }}
          onTouchMove={(event) => {
            if (selectionRef?.isTouchSelecting()) {
              event.preventDefault();
              return;
            }
            if (swipe && event.touches.length === 1) {
              const { clientX, clientY: y } = event.touches[0]!;
              const dy = swipe.y - y;
              swipe.y = y;
              const el = event.currentTarget;
              if (viewportCanScroll(dy, el)) el.scrollTop += dy;
              else
                scroll(
                  {
                    clientX,
                    clientY: y,
                    altKey: false,
                    ctrlKey: false,
                    shiftKey: false,
                  },
                  dy,
                );
              return;
            }
            if (!pinch || event.touches.length !== 2 || !pinch.distance) return;
            setZoom(
              clampZoom(
                (pinch.zoom * pinchDistance(event.touches)) / pinch.distance,
              ),
            );
          }}
          onTouchEnd={(event) => {
            if (event.touches.length < 2) pinch = null;
            if (event.touches.length === 0) swipe = null;
          }}
        >
          <div
            ref={(el) => {
              gridBox = el;
            }}
            class="relative"
            style={
              {
                width: natural().width
                  ? `${natural().width * fitScale()}px`
                  : undefined,
                height: natural().height
                  ? `${natural().height * fitScale()}px`
                  : undefined,
              } as never
            }
          >
            <div
              class="relative"
              style={{
                width: natural().width ? `${natural().width}px` : undefined,
                height: natural().height ? `${natural().height}px` : undefined,
                transform: `scale(${fitScale()})`,
                "transform-origin": "top left",
              }}
            >
              <div ref={setHostEl} class="absolute inset-0 overflow-hidden" />
              <Show when={blockSurface()}>
                {(surface) => (
                  <RemoteBlockOverlay
                    controller={surface().controller}
                    frame={blockFrame()}
                    cellHeight={surface().cellHeight}
                  />
                )}
              </Show>
              <textarea
                ref={(el) => {
                  input = el;
                  attachInput(el);
                  if (props.leafId != null && !props.hidden)
                    setRemotePtyFocus(props.leafId, () => el.focus());
                }}
                readonly={!props.typing}
                aria-label="Terminal input"
                autocapitalize="none"
                autocomplete="off"
                autocorrect="off"
                spellcheck={false}
                onKeyDown={handleKeyDown}
                onPaste={handlePaste}
                class="absolute inset-0 size-full resize-none bg-transparent p-0 text-transparent caret-transparent outline-none"
              />
            </div>
          </div>
        </div>
        {/* Phone touch copy: kept outside the scaled grid, at normal CSS size. */}
        <Show when={hasSelection()}>
          <button
            type="button"
            aria-label="Copy selection"
            class="hit-area absolute right-2 top-2 z-10 inline-flex h-7 min-w-11 items-center justify-center rounded-md bg-card px-2.5 text-xs text-foreground shadow"
            onClick={() => void copyWithFeedback()}
          >
            Copy
          </button>
        </Show>
        <Show when={awayFromBottom() || scrolledBack()}>
          <button
            type="button"
            aria-label="Jump to bottom"
            title="Jump to bottom"
            class="hit-area absolute bottom-3 right-4 z-10 flex size-7 items-center justify-center rounded-md border border-border bg-card/90 text-foreground shadow-sm hover:bg-accent"
            onClick={() => {
              if (viewport) viewport.scrollTop = viewport.scrollHeight;
              wheelMotion.reset();
              if (modelRef?.scrollToBottom()) setScrolledBack(false);
            }}
          >
            ↓
          </button>
        </Show>
      </div>

      <div
        role="status"
        class="pointer-events-none absolute inset-x-0 top-0 flex justify-center p-2"
      >
        <Show
          when={
            !props.ended &&
            (status() === "loading" ? slowOpening() : status() !== "live")
          }
        >
          <span class="rounded-md bg-black/70 px-2 py-1 text-xs text-white">
            {status() === "loading"
              ? "Opening terminal…"
              : status() === "reconnecting"
                ? "Reconnecting…"
                : status() === "closed"
                  ? "This terminal has exited."
                  : (message() ?? "The terminal could not be shown.")}
          </span>
        </Show>
      </div>

      <Show when={props.typingBar ?? props.typing}>
        <TypingBar
          onKey={sendKey}
          onChar={sendChar}
          onText={(text) => {
            const model = modelRef;
            if (model) sendBytes(encodePaste(model, text), true);
          }}
          onInterrupt={() => {
            sendBytes(Uint8Array.of(3));
            setMods(NO_MODS);
          }}
          mods={mods()}
          onMods={setMods}
          keysOnly={props.app}
          onPaste={async () => {
            const clipboard = navigator.clipboard as Clipboard | undefined;
            if (!clipboard?.readText) {
              toast.info("Use the keyboard or a long press to paste");
              return;
            }
            let text = "";
            try {
              text = await clipboard.readText();
            } catch {
              toast.info("Use the keyboard or a long press to paste");
              return;
            }
            const model = modelRef;
            if (!text) toast.info("Nothing to paste");
            else if (model) sendBytes(encodePaste(model, text), true);
          }}
          onCopy={() => void copyWithFeedback()}
        />
      </Show>

      <Show when={!fits()}>
        <div
          class="flex items-center justify-end gap-1 border-t border-border bg-card px-2 py-1 text-xs"
          style={{
            "padding-bottom": "max(0.25rem, env(safe-area-inset-bottom))",
          }}
        >
          <button
            type="button"
            onClick={() => setZoom((v) => clampZoom(v - 0.1))}
            class="rounded-md px-2 py-1 hover:bg-accent"
            aria-label="Zoom out"
            data-remote-touch-target=""
          >
            −
          </button>
          <button
            type="button"
            onClick={() => setZoom(1)}
            class="rounded-md px-2 py-1 tabular-nums hover:bg-accent"
            data-remote-touch-target=""
          >
            {Math.round(zoom() * 100)}%
          </button>
          <button
            type="button"
            onClick={() => setZoom((v) => clampZoom(v + 0.1))}
            class="rounded-md px-2 py-1 hover:bg-accent"
            aria-label="Zoom in"
            data-remote-touch-target=""
          >
            +
          </button>
        </div>
      </Show>
    </div>
  );
}

type RemoteTabsApi = typeof import("@/web/tabs");
type ScopedTabs = ReturnType<RemoteTabsApi["createTabsSnapshot"]>;

/**
 * Remote terminal: matched by `(spaceId, tabId)` against the live scoped tabs
 * snapshot, never by title. No PTY yet says "Connecting..."; one that is gone
 * keeps its last screen while shown, with a line that says what happened;
 * input/resize follow the grant matrix.
 */
export function RemoteTerminalView(props: {
  tabId: number;
  leafId: number;
  visible: boolean;
  allowInput?: (bytes: Uint8Array, paste?: boolean) => boolean;
  focused: boolean;
  spaceId: () => string | null;
  scopedTabs?: Pick<ScopedTabs, "snapshot">;
  context: RemoteContext | null;
  grant: RemoteContext["grant"];
  typingBar?: boolean;
  cursorStyle?: "block" | "underline" | "bar";
  cursorBlink?: boolean;
  smartCopyPaste?: boolean;
  /** Place among the hidden panes to draw ahead of a visit; none: not at all. */
  warmRank?: number;
  /** Draw ahead only while fewer hidden panes than this are kept. */
  warmLimit?: number;
  /** Its Space was just chosen: draw it now, while the host switches. */
  warmNow?: boolean;
  /** A restored pane no window has opened yet: asks the host to open it. */
  onPending?: (tabId: number) => void;
  /** Why this pane's terminal is gone, when it was a worker's. */
  workerEnd?: WorkerEnd;
  onOpenTask?: (runId: string) => void;
  onClose?: () => void;
  /** Where the shown Space's files are; without it links are not opened. */
  env?: () => WorkspaceEnv | undefined;
}) {
  // The PTY this pane last showed; it stays open while the pane is hidden.
  const [kept, setKept] = createSignal<number | null>(null);
  const ptyOf = (tab: RemoteTab | undefined) =>
    tab?.panes?.find((entry) => entry.leafId === props.leafId)?.ptyId ?? null;
  const gone = (tab: RemoteTab | undefined) =>
    tab?.panes?.find((entry) => entry.leafId === props.leafId)?.ended === true;
  const findTab = () => {
    const id = props.spaceId();
    if (!id) return undefined;
    return props.scopedTabs
      ?.snapshot()
      ?.tabs.find(
        (entry) =>
          entry.kind === "terminal" &&
          entry.spaceId === id &&
          entry.id === props.tabId,
      );
  };
  const liveTab = createMemo<RemoteTab | undefined>(() => {
    if (!props.visible && kept() === null) return undefined;
    const tab = findTab();
    return props.visible || ptyOf(tab) === kept() ? tab : undefined;
  });
  // A split can show multiple leaves. Never substitute the active PTY of
  // another leaf while this one is pending or hidden.
  const ptyId = createMemo((last?: number | null): number | null => {
    const tab = liveTab();
    const live = ptyOf(tab);
    // The screen of a terminal that ended stays while it is shown.
    return live ?? (gone(tab) ? (last ?? null) : null);
  });
  const openLink = (hit: TerminalLinkHit) => {
    const spaceId = props.spaceId();
    const env = props.env?.();
    const shown = ptyId();
    if (!spaceId || !env || !props.visible) return;
    const isCurrent = () =>
      props.visible && props.spaceId() === spaceId && ptyId() === shown;
    // shortcut: the tab's folder, not the folder of this pane of a split; take
    // the pane's when the host sends one per pane.
    const cwd = liveTab()?.cwd ?? null;
    void import("@/features/terminal/openTerminalLink").then(
      ({ openTerminalLink }) =>
        openTerminalLink(hit, { cwd, focus: () => {}, isCurrent }, spaceId, env),
    );
  };
  const [exited, setExited] = createSignal<number | null>(null);
  const over = () =>
    gone(liveTab()) || (ptyId() !== null && exited() === ptyId());
  // The host tells the reason a moment later, or closes the tab.
  const slowOver = createSlow(over);
  const ended = () => over() && (!!props.workerEnd || slowOver());
  const endedLine = () => (
    <Show when={ended()}>
      <EndedTerminal
        end={props.workerEnd}
        onOpenTask={props.onOpenTask}
        onClose={props.onClose}
      />
    </Show>
  );
  createEffect(
    () => [ptyId(), props.visible] as const,
    ([id, visible]) => {
      if (visible || id === null) setKept(id);
      if (visible && id !== null) setSeen(id);
    },
  );
  // The PTY this pane was shown or drawn ahead with: not drawn ahead again.
  const [seen, setSeen] = createSignal<number | null>(null);
  const [warming, setWarming] = createSignal(false);
  let warmed = false;
  let endWarm: ((drawn: boolean) => void) | null = null;
  let queued: WarmPane | null = null;
  /** Drawn before and still kept: a new drawing does not close it. */
  let redrawing = false;
  const unseenPty = createMemo(() => {
    if (props.visible || props.warmRank === undefined) return null;
    const id = ptyOf(findTab());
    return id === seen() ? null : id;
  });
  createEffect(unseenPty, (id) => {
    if (id === null) return;
    const end = (drawn: boolean) => {
      setSeen(id);
      setWarming(false);
      if (!drawn && !redrawing) setKept(null);
      finishWarm(pane);
    };
    const pane: WarmPane = {
      rank: () => untrack(() => props.warmRank ?? 0),
      limit: () =>
        untrack(() =>
          kept() === id ? Infinity : (props.warmLimit ?? MAX_HIDDEN),
        ),
      start: () => {
        redrawing = untrack(kept) === id;
        // One the owner chose counts as visited: it is not the first to go.
        warmed = !untrack(() => props.warmNow);
        setKept(id);
        setWarming(true);
      },
      stop: () => {
        setWarming(false);
        // The owner opened this very pane: its stream goes on.
        if (!redrawing && !untrack(() => props.visible)) setKept(null);
      },
      giveUp: () => end(false),
    };
    endWarm = end;
    queued = pane;
    const withdraw = offerWarm(pane);
    return () => {
      endWarm = null;
      queued = null;
      withdraw();
    };
  });
  createEffect(
    () => props.warmNow === true && unseenPty() !== null,
    (now) => {
      if (now && queued) hurryWarm(queued);
    },
  );
  let onScreen: ReturnType<typeof showPane> | null = null;
  createEffect(
    () => props.visible && ptyId() !== null,
    (shown) => {
      if (!shown) return;
      warmed = false;
      const pane = showPane();
      onScreen = pane;
      return () => {
        onScreen = null;
        pane.gone();
      };
    },
  );
  // A memo, so another pane's switch does not count as hiding this one again.
  const hiddenPty = createMemo(() => (props.visible ? null : ptyId()));
  createEffect(
    hiddenPty,
    (id) => {
      if (id === null) return;
      return keepHidden(() => setKept(null), warmed);
    },
  );
  // A split moves the pane: the same terminal must not register again, because
  // letting go of it drops its model and with it "ready for text".
  const registered = createMemo(
    () => [props.visible ? ptyId() : null, props.leafId] as const,
    { equals: (a, b) => a[0] === b[0] && a[1] === b[1] },
  );
  createEffect(
    registered,
    ([id, leaf]) => {
      const ctx = props.context;
      if (id == null || leaf == null) return;
      return registerRemotePty(leaf, {
        ptyId: id,
        documentNonce: ctx?.documentNonce ?? "",
        session: ctx?.session.id,
      });
    },
  );
  return (
    <Show
      when={liveTab()}
      fallback={
        props.visible && <Connecting />
      }
    >
      <Show
        when={ptyId() !== null}
        fallback={
          <Show
            when={over()}
            fallback={
              <Connecting
                onMount={() => {
                  const id = liveTab()?.id;
                  if (id !== undefined) props.onPending?.(id);
                }}
              />
            }
          >
            <div class="flex h-full flex-col justify-end">{endedLine()}</div>
          </Show>
        }
      >
        <Show when={ptyId()} keyed>
          {(id) => (
            <div class="flex h-full min-h-0 flex-col">
              <div class="min-h-0 flex-1">
                <Loading>
                  <RemoteTerminal
                    ptyId={id}
                    leafId={props.leafId}
                    allowInput={props.allowInput}
                    focused={props.focused}
                    hidden={!props.visible}
                    warm={warming()}
                    onStream={(state) => {
                      onScreen?.drawn(state === "drawn");
                      if (warming() && state !== "opening")
                        endWarm?.(state === "drawn");
                    }}
                    onExit={() => setExited(id)}
                    ended={over()}
                    onStale={() => setSeen(null)}
                    blocks={liveTab()?.mode === "blocks"}
                    typing={props.grant.input && !over()}
                    typingBar={props.typingBar && !over()}
                    canResize={props.grant.input}
                    documentNonce={props.context?.documentNonce ?? ""}
                    session={props.context?.session.id}
                    app
                    cursorStyle={props.cursorStyle}
                    cursorBlink={props.cursorBlink}
                    smartCopyPaste={props.smartCopyPaste}
                    onOpenLink={openLink}
                  />
                </Loading>
              </div>
              {endedLine()}
            </div>
          )}
        </Show>
      </Show>
    </Show>
  );
}
