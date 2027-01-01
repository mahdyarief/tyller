import { OrderedInput } from "@/core/OrderedInput";
import { writeClipboardText } from "@/core/textClipboard";
import {
  clipboardShortcut,
  ignoredForIme,
  isSmartCopy,
  type KeyContext,
} from "@/features/terminal/ghostty/input/keyRouting";
import {
  type MousePoint,
  tapReports,
  wheelReports,
} from "@/features/terminal/ghostty/input/TerminalMouse";
import {
  cursorKeySequence,
  DEFAULT_SCROLL_SPEED,
  MAX_WHEEL_REPORTS_PER_EVENT,
  MODE_ALTERNATE_SCROLL,
  MODE_CURSOR_KEYS,
  wheelLines,
  wheelRoute,
  wheelUnits,
} from "@/features/terminal/ghostty/input/terminalWheel";
import { eventImage } from "@/features/terminal/lib/eventImage";
import { toast } from "@/ui/toast";
import { createEffect } from "solid-js";
import { sendInput } from "../api";
import { encodeKeydown, encodePaste } from "./input";
import {
  applyStickyMods,
  encodeRowKey,
  NO_MODS,
  type RowKeyCode,
} from "./namedKey";
import type { PaneState } from "./paneState";
import { attachSoftKeyboard } from "./softKeyboard";
import { createDevicePaste } from "./terminalImage";
import { isAwayFromBottom } from "./view";

/** The key events an input method owns are the same as on the desktop. */
const IME_CONTEXT: KeyContext = {
  isMac: false,
  isWindows: false,
  optionIsMeta: () => false,
  composing: () => false,
  alternateScreen: () => false,
  kittyFlags: () => 0,
};

function isMacPlatform(): boolean {
  const userAgent =
    typeof navigator === "undefined" ? "" : (navigator.userAgent ?? "");
  return /Mac|iPhone|iPad/.test(userAgent);
}

/** Keys, paste, wheel and copy of one terminal pane. */
export function createPaneInput(pane: PaneState) {
  const {
    props,
    mods,
    setMods,
    fitScale,
    wheelMotion,
    setScrolledBack,
    natural,
    setAwayFromBottom,
    refs,
  } = pane;
  const queue = new OrderedInput(() => toast.error("Pending paste and input cancelled"));
  const deliver = (bytes: Uint8Array, paste = false) => {
    if (refs.hidden || !props.typing || refs.ended || props.allowInput?.(bytes, paste) === false) return false;
    void sendInput(
      props.ptyId,
      bytes,
      props.documentNonce ?? "",
      props.session,
    ).catch(() => undefined);
    return true;
  };
  const post = (bytes: Uint8Array, paste = false) => {
    if (!paste && bytes.length === 1 && bytes[0] === 3) queue.cancel();
    const model = refs.modelRef;
    return queue.after(() => model === refs.modelRef && deliver(bytes, paste));
  };

  /** Anything but the soft keyboard's own text, which mirrors its field. */
  const sendBytes = (bytes: Uint8Array, paste = false) => {
    refs.softKeyboard?.reset();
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
          refs.selectionRef?.clear();
          refs.modelRef?.setSelection(null);
        }
      });
      return;
    }
    if (clipboard === "paste") {
      if (event.ctrlKey) pasteKey = event;
      return;
    }
    const model = refs.modelRef;
    if (!props.typing || !model) return;
    const bytes = encodeKeydown(model, event, mods());
    if (!bytes) return;
    event.preventDefault();
    setMods(NO_MODS);
    sendBytes(bytes);
  };

  const sendKey = (code: RowKeyCode) => {
    const model = refs.modelRef;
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
    refs.softKeyboard = attachSoftKeyboard(el, {
      keepText: coarse,
      streamComposition: coarse && !isMacPlatform(),
      latched: isLatched,
      onEdit: (backspaces, text) => {
        const model = refs.modelRef;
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
        refs.softKeyboard?.reset();
        setMods(NO_MODS);
      },
      onEnter: () => sendKey("Enter"),
      onPaste: (text) => {
        if (refs.modelRef) sendBytes(encodePaste(refs.modelRef, text), true);
      },
    });
  };

  const pasteDevice = createDevicePaste(pane, (bytes, paste) => {
    refs.softKeyboard?.reset();
    return deliver(bytes, paste);
  }, queue);

  const handlePaste = (event: ClipboardEvent) => {
    const model = refs.modelRef;
    const text = event.clipboardData?.getData("text") ?? "";
    const key = pasteKey;
    pasteKey = null;
    if (event.defaultPrevented || !props.typing || !model) return;
    const image = !text && eventImage(event.clipboardData);
    if (image) {
      event.preventDefault();
      void pasteDevice(image);
      return;
    }
    if (!text) {
      // Chromium strips files from a plain-text paste (Ctrl+Shift+V).
      // Only ask for clipboard access when that gesture produced no text.
      if (key?.shiftKey) {
        if (props.app && event.isTrusted && typeof navigator.clipboard?.read === "function") {
          event.preventDefault();
          void pasteDevice();
        }
        return;
      }
      const bytes = key && encodeKeydown(model, key);
      if (!bytes) return;
      event.preventDefault();
      sendBytes(bytes);
      return;
    }
    event.preventDefault();
    sendBytes(encodePaste(model, text), true);
  };

  const cellSize = () => ({
    width: refs.cellWidth * fitScale(),
    height: refs.cellHeight * fitScale(),
  });

  const tap = (event: PointerEvent) => {
    const model = refs.modelRef;
    if (pane.control() === "other" || !model?.modes().mouseTracking || !refs.input || event.shiftKey) return;
    const bytes = tapReports(
      { model, pointerTarget: refs.input, cellSize },
      event,
    );
    if (bytes) sendBytes(bytes, true);
  };

  /** A wheel turn or a swipe, positive toward newer output, as the desktop routes it. */
  const scroll = (point: MousePoint, delta: number, deltaMode = 0) => {
    const model = refs.modelRef;
    if (!model || !refs.input) return;
    const modes = model.modes();
    const route =
      props.typing && !refs.hidden && pane.control() !== "other"
        ? wheelRoute({
            mouseTracking: modes.mouseTracking,
            shiftKey: point.shiftKey,
            alternateScreen: modes.alternateScreen,
            alternateScroll: model.mode(MODE_ALTERNATE_SCROLL),
          })
        : "scrollback";
    // Ctrl+wheel and a trackpad pinch zoom the page.
    if (route !== "scrollback" && point.ctrlKey) return;
    const cell = cellSize();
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
            { model, pointerTarget: refs.input, cellSize: () => cell },
            point,
            up,
            times,
          );
    // As a paste: refused during a tab switch, it must not hold back what is
    // typed next.
    if (bytes) sendBytes(bytes, true);
  };

  const selectedText = () => {
    const model = refs.modelRef;
    if (!model) return null;
    refs.selectionRef?.reconcile();
    const sel = refs.selectionRef ? refs.selectionRef.value : model.trackedSelection();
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
      if (refs.viewport) setAwayFromBottom(isAwayFromBottom(refs.viewport));
    },
  );
  return {
    tap,
    scroll,
    attachInput,
    handleKeyDown,
    handlePaste,
    pasteDevice,
    copyWithFeedback,
    sendKey,
    sendChar,
    sendBytes,
  };
}
