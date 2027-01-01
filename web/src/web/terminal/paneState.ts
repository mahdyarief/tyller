import type { TerminalActivityState } from "@/features/terminal/remote";
import type { AdaptedGhosttyTerminalModel } from "@/features/terminal/ghostty/AdaptedGhosttyTerminalModel";
import type { TerminalLinkHit } from "@/features/terminal/ghostty/core/terminalLinks";
import type { GhosttyBlocks } from "@/features/terminal/ghostty/GhosttyBlocks";
import { fitTerminalViewport } from "@/features/terminal/ghostty/gpu/terminalFit";
import type {
  TerminalFontMetrics,
  TerminalFontSpec,
} from "@/features/terminal/ghostty/gpu/terminalVisuals";
import { WheelAccumulator } from "@/features/terminal/ghostty/input/terminalWheel";
import type { TerminalSelectionController } from "@/features/terminal/ghostty/selection/TerminalSelectionController";
import { createEffect, createMemo, createSignal, untrack } from "solid-js";
import { sendResize } from "../api";
import { createSlow } from "./Connecting";
import type { RemoteTerminalFeed } from "./feed";
import { NO_MODS, type StickyMods } from "./namedKey";
import type { RemoteOutput } from "./output";
import { setRemotePtyFocus, setRemotePtyModel } from "./remoteFileDrop";
import type { SoftKeyboard } from "./softKeyboard";
import {
  fittedScale,
  type GridSize,
  parseStoredZoom,
  readingScale,
  resizeToSend,
  ZOOM_KEY,
} from "./view";

/** The longest wait for the shell to take this pane's size. */
const FIT_MS = 400;

type Status = "loading" | "live" | "reconnecting" | "closed" | "error";

export type RemoteTerminalProps = {
  activity?: TerminalActivityState;
  agentActive?: boolean;
  onOutput?: (output: RemoteOutput | null) => void;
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
  font?: TerminalFontSpec;
  scrollback?: number;
  cursorStyle?: "block" | "underline" | "bar";
  cursorBlink?: boolean;
  /** The desktop's setting: Ctrl+C copies a selection. Defaults true. */
  smartCopyPaste?: boolean;
  /** Ctrl/Cmd+click on a link or a path, as in the desktop window. */
  onOpenLink?: (hit: TerminalLinkHit) => void;
};

/** What the parts of a pane share and write to; none of it is reactive. */
interface PaneRefs {
  viewport: HTMLDivElement | undefined;
  input: HTMLTextAreaElement | undefined;
  softKeyboard: SoftKeyboard | undefined;
  modelRef: AdaptedGhosttyTerminalModel | null;
  gridBox: HTMLDivElement | undefined;
  selectionRef: TerminalSelectionController | null;
  syncStream: (() => void) | null;
  // Nothing draws or streams any more; showing the pane opens it anew.
  ended: boolean;
  hidden: boolean;
  warm: boolean;
  cellWidth: number;
  cellHeight: number;
  swipe: { y: number } | null;
  following: boolean;
  lastSent: GridSize | null;
  // The present stream told the shell's size; `arrived`: just now.
  sizeKnown: boolean;
  arrived: boolean;
  fitTimer: ReturnType<typeof setTimeout> | undefined;
  feedRef: RemoteTerminalFeed | null;
  remeasure?: () => void;
  redraw: (() => void) | null;
  // `metrics` at once: a signal shows a new value only after the task.
  fontRef: TerminalFontMetrics | null;
  pinch: { distance: number; zoom: number } | null;
}

/** The signals of one terminal pane, its size and what follows from both. */
export function createPaneState(props: RemoteTerminalProps) {
  const refs: PaneRefs = {
    viewport: undefined,
    input: undefined,
    softKeyboard: undefined,
    modelRef: null,
    gridBox: undefined,
    selectionRef: null,
    syncStream: null,
    ended: false,
    hidden: false,
    warm: false,
    cellWidth: 0,
    cellHeight: 0,
    swipe: null,
    following: true,
    lastSent: null,
    sizeKnown: false,
    arrived: false,
    fitTimer: undefined,
    feedRef: null,
    redraw: null,
    fontRef: null,
    pinch: null,
  };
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
        if (
          document.activeElement !== refs.input &&
          !typing(document.activeElement)
        )
          refs.input?.focus({ preventScroll: true });
      };
      take();
      const frame = requestAnimationFrame(take);
      return () => cancelAnimationFrame(frame);
    },
  );
  const [hostEl, setHostEl] = createSignal<HTMLDivElement | null>(null);
  const [restarts, setRestarts] = createSignal(0);
  const isHidden = createMemo(() => props.hidden === true);
  const wheelMotion = new WheelAccumulator();
  // While the shell gets this pane's size, the last picture stays, unscaled.
  const [fitting, setFitting] = createSignal(true);
  const settleFit = () => {
    clearTimeout(refs.fitTimer);
    refs.feedRef?.unwant();
    setFitting(false);
    refs.redraw?.();
  };
  const paneGrid = (): GridSize | null => {
    const font = refs.fontRef;
    const fitted = font && fitTerminalViewport(box().width, box().height, font);
    return fitted ? { cols: fitted.cols, rows: fitted.rows } : null;
  };
  let beforeFit: { ptyId: number; size: GridSize } | null = null;

  createEffect(
    () => props.font,
    () => refs.remeasure?.(),
  );
  createEffect(
    () => [props.focused, props.hidden],
    () => refs.redraw?.(),
  );
  const cursorModel = (model: AdaptedGhosttyTerminalModel) => {
    if (props.app && props.cursorStyle)
      model.setCursorOptions(props.cursorStyle, props.cursorBlink ?? false);
  };
  createEffect(
    () => [props.cursorStyle, props.cursorBlink, metrics()] as const,
    () => {
      if (refs.modelRef) cursorModel(refs.modelRef);
    },
  );
  const [control, setControl] = createSignal("free");
  const fits = () => props.canResize === true && control() === "mine";
  const activate = () => {
    if (fits()) setActive((n) => n + 1);
    refs.input?.focus({ preventScroll: true });
  };
  const fitScale = () =>
    fits()
      ? fitting()
        ? 1
        : fittedScale(box(), natural())
      : readingScale(box().width, natural().width, zoom());

  createEffect(
    () => refs.viewport !== undefined,
    () => {
      if (!refs.viewport) return;
      const measure = () => {
        const el = refs.viewport!;
        // Not displayed: keep the last real size for the first frame back.
        if (!el.clientWidth && !el.clientHeight) return;
        setBox((prev) =>
          prev.width === el.clientWidth && prev.height === el.clientHeight
            ? prev
            : { width: el.clientWidth, height: el.clientHeight },
        );
      };
      const observer = new ResizeObserver(measure);
      observer.observe(refs.viewport);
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
      [fits() && !isHidden(), metrics(), box(), props.ptyId, active()] as const,
    ([fit, font, bounds, id]) => {
      clearTimeout(refs.fitTimer);
      if (!fit || !font || !bounds.width || !bounds.height || !refs.sizeKnown)
        return;
      const current = () =>
        refs.feedRef && { cols: refs.feedRef.cols, rows: refs.feedRef.rows };
      const target = untrack(paneGrid);
      if (!resizeToSend(target, null, current())) {
        settleFit();
        return;
      }
      setFitting(true);
      // A visit fits at once; a pane being dragged waits until it rests.
      const wait = refs.arrived ? 0 : 150;
      refs.arrived = false;
      const timer = setTimeout(() => {
        const shell = current();
        // A host that does not answer must not hold the picture.
        refs.fitTimer = setTimeout(() => {
          refs.lastSent = null;
          settleFit();
        }, FIT_MS);
        const next = resizeToSend(target, refs.lastSent, current());
        if (!next) return;
        if (shell && beforeFit?.ptyId !== id) {
          beforeFit = { ptyId: id, size: shell };
        }
        refs.lastSent = next;
        void sendResize(
          id,
          next,
          props.documentNonce ?? "",
          props.session,
        ).catch(() => {
          refs.lastSent = null;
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
    if (
      untrack(control) !== "mine" ||
      refs.hidden ||
      before?.ptyId !== props.ptyId
    )
      return;
    void sendResize(
      props.ptyId,
      before.size,
      props.documentNonce ?? "",
      props.session,
    ).catch(() => undefined);
  });

  createEffect(isHidden, (value) => {
    refs.hidden = value;
    if (!refs.hidden && refs.ended) {
      setRestarts((n) => n + 1);
      return;
    }
    if (!refs.hidden && props.leafId != null) {
      // The view drops both while the pane is hidden.
      if (refs.modelRef) setRemotePtyModel(props.leafId, refs.modelRef);
      if (refs.input)
        setRemotePtyFocus(props.leafId, () => refs.input?.focus());
    }
    refs.syncStream?.();
  });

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
      refs.warm = value;
      refs.syncStream?.();
    },
  );
  return {
    props,
    refs,
    hostEl,
    restarts,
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
    fits,
    control,
    setControl,
    paneGrid,
    setActive,
    settleFit,
    mods,
    setMods,
    wheelMotion,
    natural,
    setAwayFromBottom,
    background,
    zoom,
    setZoom,
    setHostEl,
    blockSurface,
    blockFrame,
    hasSelection,
    awayFromBottom,
    scrolledBack,
    status,
    slowOpening,
    message,
  };
}

export type PaneState = ReturnType<typeof createPaneState>;
