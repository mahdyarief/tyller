import type { ImeAnchor } from "@/features/terminal/ghostty/input/ImeAnchor";
import type { TerminalMouse } from "@/features/terminal/ghostty/input/TerminalMouse";
import { TerminalInputProxy } from "@/features/terminal/ghostty/input/TerminalInputProxy";
import { TerminalNativeSelection } from "@/features/terminal/ghostty/input/TerminalNativeSelection";
import { type PasteSnapshot, terminalPasteSnapshot } from "@/features/terminal/lib/terminalClipboard";
import { Key, KeyAction, type KeyEvent } from "@tyller/ghostty-core/protocol";
import {
  buildKeyEvent, canonicalKittyPress, ignoredForIme, KITTY_REPORT_EVENT_TYPES,
  type KeyContext, keyModifiers, routeKeyDown,
} from "./keyRouting";
import { optionActsAsMeta } from "./macOptionAsAlt";
import {
  cursorKeySequence, DEFAULT_SCROLL_SPEED, MAX_WHEEL_REPORTS_PER_EVENT,
  MODE_ALTERNATE_SCROLL, MODE_CURSOR_KEYS, WheelAccumulator, wheelLines, wheelRoute, wheelUnits,
} from "./terminalWheel";
import {
  BEFORE_INPUT_BYTES, DUPLICATE_INPUT_WINDOW_MS, type GhosttyInputControllerOptions,
  type InputSource, consume,
} from "./inputTypes";
import { TerminalPasteQueue } from "./pasteQueue";

export type { GhosttyInputControllerOptions };

export class GhosttyInputController {
  private readonly encoder = new TextEncoder();
  private readonly isMac: boolean;
  private readonly proxy: TerminalInputProxy;
  private imeAnchor: ImeAnchor | null = null;
  private mouse: TerminalMouse | null = null;
  private readonly nativeSelection: TerminalNativeSelection | null;
  readonly copyNativeSelection?: (clear?: boolean) => boolean;
  private readonly keyContext: KeyContext;
  private readonly pressedKeys = new Map<string, KeyEvent>();
  private readonly pastes: TerminalPasteQueue;
  private readonly wheel = new WheelAccumulator();
  private composing = false;
  private optionKeys = 0;
  private lastData = "";
  private lastSource: InputSource | null = null;
  private lastDataAt = 0;
  private disposed = false;

  constructor(private readonly options: GhosttyInputControllerOptions) {
    const userAgent = typeof navigator === "undefined" ? "" : navigator.userAgent;
    this.isMac = options.isMac ?? /Mac|iPhone|iPad/.test(userAgent);
    const isWindows = options.isWindows ?? (!this.isMac && /Windows/.test(userAgent));
    this.keyContext = {
      isMac: this.isMac,
      isWindows,
      optionIsMeta: () => optionActsAsMeta(options.macOptionAsAlt?.() ?? "off", this.optionKeys),
      composing: () => this.composing,
      alternateScreen: () => options.model.modes().alternateScreen,
      kittyFlags: () => this.kittyFlags(),
      smartCopyPaste: () => options.smartCopyPaste?.() ?? true,
      hasSelection: () => Boolean(options.getSelection?.()),
    };
    this.pastes = new TerminalPasteQueue({
      model: options.model,
      pressedKeys: this.pressedKeys,
      isDisposed: () => this.disposed,
      kittyFlags: () => this.kittyFlags(),
      onData: options.onData,
      onPaste: options.onPaste,
      onPasteImage: options.onPasteImage,
      agentActive: options.agentActive,
      emitText: (data, source, deduplicate) => this.emitText(data, source, deduplicate, false),
      clearLastData: () => { this.lastData = ""; },
      resetNativeSelection: () => { this.nativeSelection?.reset(); },
    });
    this.proxy = new TerminalInputProxy(options.input, { placeholder: options.inputPlaceholder ?? this.isMac });
    this.copyNativeSelection = options.model.selectionTextAsync && options.onCopy;
    this.nativeSelection = options.getSelection
      ? new TerminalNativeSelection({
          proxy: this.proxy, input: options.input, target: options.pointerTarget,
          getSelection: options.getSelection,
          hasNativeSelection: this.copyNativeSelection && (() => !!options.model.trackedSelection?.()),
          copySelection: () => options.onCopy(),
          mouseTracking: () => options.model.modes().mouseTracking,
          isMac: this.isMac,
        })
      : null;
    for (const [target, type, listener, listenerOptions] of this.listeners()) target.addEventListener(type, listener, listenerOptions);
    this.loadCold("IME anchor", () => import("./ImeAnchor"), ({ ImeAnchor }) => {
      this.imeAnchor = new ImeAnchor(options.input.style, () => this.cursorCell());
    });
    this.loadCold("mouse reporting", () => import("./TerminalMouse"), ({ TerminalMouse }) => {
      this.mouse = new TerminalMouse({
        model: options.model, pointerTarget: options.pointerTarget, cellSize: options.cellSize,
        gridShiftY: options.gridShiftY, send: (report) => { if (!this.disposed) options.onData(report); },
      });
    });
  }

  private loadCold<T>(name: string, load: () => Promise<T>, use: (module: T) => void, retry = true): void {
    void load().then(
      (module) => { if (!this.disposed) use(module); },
      (error: unknown) => {
        if (this.disposed) return;
        if (retry) this.loadCold(name, load, use, false);
        else console.warn(`Tyller: ${name} failed to load`, error);
      },
    );
  }

  paste(text: PasteSnapshot): void { this.pastes.paste(text); }
  deferPaste(text: PasteSnapshot, insert: (value: string) => void): boolean { return this.pastes.deferPaste(text, insert); }
  cancelPendingPastes(): void { this.pastes.cancelAll(); }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.pastes.dispose();
    this.imeAnchor?.end();
    this.mouse?.dispose();
    this.nativeSelection?.dispose();
    this.proxy.dispose();
    this.pressedKeys.clear();
    for (const [target, type, listener] of this.listeners()) target.removeEventListener(type, listener);
  }

  private listeners(): [EventTarget, string, EventListener, AddEventListenerOptions?][] {
    const { input, pointerTarget } = this.options;
    return [
      [input, "keydown", this.handleKeyDown as EventListener],
      [input, "keyup", this.handleKeyUp as EventListener],
      [input, "beforeinput", this.handleTextInput as EventListener],
      [input, "input", this.handleTextInput as EventListener],
      [input, "compositionstart", this.handleCompositionStart],
      [input, "compositionend", this.handleCompositionEnd as EventListener],
      [input, "paste", this.handlePaste as EventListener],
      [input, "focus", this.handleFocus],
      [input, "blur", this.handleBlur],
      [pointerTarget, "wheel", this.handleWheel as EventListener, { passive: false }],
    ];
  }

  private kittyFlags(): number { return this.options.model.kittyKeyboardFlags?.() ?? 0; }

  private trackOptionKeys(event: KeyboardEvent, down: boolean): void {
    const bit = event.code === "AltLeft" ? 1 : event.code === "AltRight" ? 2 : 0;
    if (bit) this.optionKeys = down ? this.optionKeys | bit : this.optionKeys & ~bit;
    if (!event.altKey) this.optionKeys = 0;
  }

  private readonly handleKeyDown = (event: KeyboardEvent): void => {
    this.nativeSelection?.reset();
    this.trackOptionKeys(event, true);
    if (ignoredForIme(event, this.keyContext)) return;
    let route = routeKeyDown(event, this.keyContext);
    if (route.kind === "paste") {
      if (this.options.nativePaste?.()) return;
      this.lastData = "";
      consume(event);
      this.pastes.pasteFromClipboard(event, route);
      return;
    }
    if (route.kind === "copy") {
      if (this.options.onCopy(route.clear)) { consume(event); return; }
      route = routeKeyDown(event, this.keyContext, true);
    }
    if (this.options.onKeyDown?.(event)) { consume(event); return; }
    switch (route.kind) {
      case "bytes":
        consume(event);
        if (route.text === "\x03") this.cancelPendingPastes();
        this.emitText(route.text, "keydown");
        return;
      case "text":
        consume(event);
        this.emitText(route.text, "keydown", true, true, true, route.key === null ? undefined : { event, key: route.key });
        return;
      case "key": {
        if (this.sendNativeKeyDown(event, route.key, route.utf8)) { consume(event); return; }
        const encoded = this.encodeKeyDown(event, route.key, route.utf8);
        if (encoded.byteLength > 0) {
          consume(event);
          this.pastes.cancelOnInterrupt(event, encoded);
          this.options.model.scrollToBottom();
          this.options.onData(encoded);
        }
        return;
      }
      default: return;
    }
  };

  private sendNativeKeyDown(event: KeyboardEvent, key: Key, utf8?: string, fallback?: string): boolean {
    const model = this.options.model;
    if (!model.nativeInput) return false;
    const action = event.repeat ? KeyAction.REPEAT : KeyAction.PRESS;
    const data = buildKeyEvent(event, key, action, this.kittyFlags(), utf8);
    model.scrollToBottom();
    if (!model.nativeInput({ kind: "key", ...data, fallback })) return true;
    this.pastes.cancelOnInterrupt(event);
    if (this.kittyFlags() & KITTY_REPORT_EVENT_TYPES) this.pressedKeys.set(event.code, data);
    return true;
  }

  private encodeKeyDown(event: KeyboardEvent, key: Key, utf8?: string): Uint8Array {
    const flags = this.kittyFlags();
    const action = event.repeat ? KeyAction.REPEAT : KeyAction.PRESS;
    const data = buildKeyEvent(event, key, action, flags, utf8);
    let encoded = this.options.model.encodeKey(data);
    if (encoded.byteLength === 0) return encoded;
    if (encoded[0] === 0x1b) this.pressedKeys.set(event.code, data);
    if (action === KeyAction.PRESS && (flags & KITTY_REPORT_EVENT_TYPES) !== 0) encoded = canonicalKittyPress(encoded);
    return encoded;
  }

  private readonly handleKeyUp = (event: KeyboardEvent): void => {
    this.trackOptionKeys(event, false);
    if (event.key === this.lastData) this.lastData = "";
    const waiting = this.pastes.pasteKeys.get(event.code);
    if (waiting && !waiting.released) { waiting.released = true; waiting.mods = keyModifiers(event, this.kittyFlags()); }
    const pressed = this.pressedKeys.get(event.code);
    if (!pressed) return;
    this.pressedKeys.delete(event.code);
    const handled = ignoredForIme(event, this.keyContext);
    if (this.options.model.nativeInput) {
      this.options.model.nativeInput({ kind: "key", ...pressed, action: KeyAction.RELEASE, mods: keyModifiers(event, this.kittyFlags()) });
      if (!handled) consume(event);
      return;
    }
    const encoded = this.options.model.encodeKey({ ...pressed, action: KeyAction.RELEASE, mods: keyModifiers(event, this.kittyFlags()) });
    if (encoded.byteLength > 0) { if (!handled) consume(event); this.options.onData(encoded); }
  };

  private releasePressedKeys(): void {
    for (const waiting of this.pastes.pasteKeys.values()) waiting.released = true;
    if (this.pressedKeys.size === 0) return;
    const reports = !!this.options.model.nativeInput || (this.kittyFlags() & KITTY_REPORT_EVENT_TYPES) !== 0;
    const pressed = [...this.pressedKeys.values()];
    this.pressedKeys.clear();
    if (!reports || this.disposed) return;
    for (const key of pressed) {
      if (this.options.model.nativeInput) { this.options.model.nativeInput({ kind: "key", ...key, action: KeyAction.RELEASE }); continue; }
      const encoded = this.options.model.encodeKey({ ...key, action: KeyAction.RELEASE });
      if (encoded.byteLength > 0) this.options.onData(encoded);
    }
  }

  private readonly handleTextInput = (event: InputEvent): void => {
    if (this.composing || event.isComposing) return;
    const { inputType } = event;
    if (event.type === "input") {
      if (this.isMac && inputType === "insertText" && event.data) this.emitText(event.data, "input", true, true, true);
      return;
    }
    if (inputType === "insertFromPaste") { this.handlePaste(event); return; }
    const text = inputType === "insertText" || inputType === "insertReplacementText";
    const data = text ? event.data : (BEFORE_INPUT_BYTES.get(inputType) ?? null);
    if (!data) return;
    consume(event);
    this.emitText(data, "beforeinput", true, true, text);
    this.proxy.arm();
  };

  private readonly handleCompositionStart = (): void => { this.lastData = ""; this.composing = true; this.imeAnchor?.begin(); };
  private readonly handleCompositionEnd = (event: CompositionEvent): void => {
    this.composing = false;
    this.imeAnchor?.end();
    if (event.data) this.emitText(event.data, "composition", true, true, true);
    this.proxy.arm();
  };
  private readonly handlePaste = (event: ClipboardEvent | InputEvent): void => {
    if (event.defaultPrevented) return;
    const text = terminalPasteSnapshot("clipboardData" in event ? event.clipboardData?.getData("text/plain") : (event.data ?? event.dataTransfer?.getData("text/plain")));
    if (!text) return;
    consume(event);
    this.paste(text);
  };
  private readonly handleFocus = (): void => {
    if (this.options.model.nativeInput) this.options.model.nativeInput({ kind: "focus", focused: true });
    else if (this.options.model.modes().focusReporting) this.emitText("\x1b[I", "keydown", false, false);
  };
  private readonly handleBlur = (): void => {
    this.lastData = "";
    this.releasePressedKeys();
    this.mouse?.releaseButtons();
    this.optionKeys = 0;
    this.composing = false;
    this.imeAnchor?.end();
    this.wheel.reset();
    if (this.options.model.nativeInput) this.options.model.nativeInput({ kind: "focus", focused: false });
    else if (this.options.model.modes().focusReporting) this.emitText("\x1b[O", "keydown", false, false);
  };
  private cursorCell(): { left: number; top: number; width: number; height: number } | null {
    const cell = this.options.cellSize();
    if (!(cell.width > 0 && cell.height > 0)) return null;
    const cursor = this.options.model.cursor();
    return { left: cursor.x * cell.width, top: cursor.y * cell.height - (this.options.gridShiftY?.() ?? 0), width: cell.width, height: cell.height };
  }
  private readonly handleWheel = (event: WheelEvent): void => {
    if (!Number.isFinite(event.deltaY) || event.deltaY === 0) return;
    const { model } = this.options;
    const modes = model.modes();
    const route = wheelRoute({ mouseTracking: modes.mouseTracking, shiftKey: event.shiftKey, alternateScreen: modes.alternateScreen, alternateScroll: modes.alternateScreen && model.mode(MODE_ALTERNATE_SCROLL) });
    const lines = wheelLines(event.deltaY, event.deltaMode, this.options.cellSize().height, model.rows, this.options.scrollSpeed?.() ?? DEFAULT_SCROLL_SPEED);
    if (route === "scrollback") {
      if (model.scrollPosition().history === 0) { this.wheel.reset(); return; }
      const whole = this.wheel.push(route, wheelUnits(route, lines));
      if (whole !== 0) model.scrollBy(whole);
      consume(event);
      return;
    }
    consume(event);
    const count = this.wheel.push(route, wheelUnits(route, lines), MAX_WHEEL_REPORTS_PER_EVENT);
    if (count === 0) return;
    const times = Math.abs(count);
    if (route === "arrows") {
      if (model.nativeInput) { model.nativeInput({ kind: "arrows", up: count < 0, times }); return; }
      this.emitText(cursorKeySequence(count < 0 ? "up" : "down", model.mode(MODE_CURSOR_KEYS)).repeat(times), "keydown", false);
      return;
    }
    this.mouse?.wheel(event, count < 0, times);
  };
  private emitText(
    data: string, source: InputSource, deduplicate = true, scrollToBottom = true,
    editableText = false, keyed?: { event: KeyboardEvent; key: Key },
  ): void {
    if (this.disposed) return;
    const now = performance.now();
    if (deduplicate && (source === "beforeinput" || source === "input") && this.lastSource !== "input" && this.lastSource !== source && data === this.lastData && now - this.lastDataAt < DUPLICATE_INPUT_WINDOW_MS) {
      this.lastSource = source;
      return;
    }
    this.lastData = deduplicate ? data : "";
    this.lastSource = source;
    this.lastDataAt = now;
    if (editableText && this.options.onText?.(data)) return;
    if (keyed && this.sendNativeKeyDown(keyed.event, keyed.key, undefined, data)) return;
    if (scrollToBottom) this.options.model.scrollToBottom();
    let bytes = keyed ? this.encodeKeyDown(keyed.event, keyed.key) : this.encoder.encode(data);
    if (keyed && bytes.byteLength === 0) bytes = this.encoder.encode(data);
    if (bytes.byteLength > 0) {
      if (source === "paste") this.options.onData(bytes, true);
      else this.options.onData(bytes);
    }
  }
}
