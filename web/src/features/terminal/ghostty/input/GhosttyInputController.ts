import type { ImeAnchor } from "@/features/terminal/ghostty/input/ImeAnchor";
import { TerminalInputProxy } from "@/features/terminal/ghostty/input/TerminalInputProxy";
import type { TerminalMouse } from "@/features/terminal/ghostty/input/TerminalMouse";
import { TerminalNativeSelection } from "@/features/terminal/ghostty/input/TerminalNativeSelection";
import {
  type PasteSnapshot,
  terminalPasteSnapshot,
} from "@/features/terminal/lib/terminalClipboard";
import type { Key } from "@tyller/ghostty-core/protocol";
import { eventImage } from "../../lib/eventImage";
import { ClipboardPasteKey } from "./ClipboardPasteKey";
import {
  BEFORE_INPUT_BYTES,
  consume,
  DUPLICATE_INPUT_WINDOW_MS,
  type GhosttyInputControllerOptions,
  type InputSource,
} from "./inputTypes";
import { KeyReporter } from "./KeyReporter";
import { ignoredForIme, type KeyContext, routeKeyDown } from "./keyRouting";
import { optionActsAsMeta } from "./macOptionAsAlt";
import { PasteQueue } from "./PasteQueue";
import { encodeTerminalPaste } from "./terminalInputEncoding";
import { WheelInput } from "./WheelInput";

export type { GhosttyInputControllerOptions } from "./inputTypes";

export class GhosttyInputController {
  private readonly encoder = new TextEncoder();
  private readonly isMac: boolean;
  private readonly proxy: TerminalInputProxy;
  private imeAnchor: ImeAnchor | null = null;
  private mouse: TerminalMouse | null = null;
  private readonly nativeSelection: TerminalNativeSelection | null;
  readonly copyNativeSelection?: (clear?: boolean) => boolean;
  private readonly keyContext: KeyContext;
  private readonly keys: KeyReporter;
  private readonly pastes = new PasteQueue();
  private readonly pasteKey: ClipboardPasteKey;
  private readonly wheel: WheelInput;
  private composing = false;
  private optionKeys = 0;
  private lastData = "";
  private lastSource: InputSource | null = null;
  private lastDataAt = 0;
  private disposed = false;

  constructor(private readonly options: GhosttyInputControllerOptions) {
    const userAgent =
      typeof navigator === "undefined" ? "" : navigator.userAgent;
    this.isMac = options.isMac ?? /Mac|iPhone|iPad/.test(userAgent);
    const isWindows =
      options.isWindows ?? (!this.isMac && /Windows/.test(userAgent));
    this.keyContext = {
      isMac: this.isMac,
      isWindows,
      optionIsMeta: () =>
        optionActsAsMeta(options.macOptionAsAlt?.() ?? "off", this.optionKeys),
      composing: () => this.composing,
      alternateScreen: () => options.model.modes().alternateScreen,
      kittyFlags: () => options.model.kittyKeyboardFlags?.() ?? 0,
      smartCopyPaste: () => options.smartCopyPaste?.() ?? true,
      hasSelection: () => Boolean(options.getSelection?.()),
    };
    this.keys = new KeyReporter(options, this.keyContext, this.pastes);
    this.pasteKey = new ClipboardPasteKey(
      options,
      this.pastes,
      this.keys,
      this.deliverPaste,
    );
    this.wheel = new WheelInput(
      options,
      (sequence) => this.emitText(sequence, "keydown", false),
      (event, up, times) => this.mouse?.wheel(event, up, times),
    );
    this.proxy = new TerminalInputProxy(options.input, {
      placeholder: options.inputPlaceholder ?? this.isMac,
    });
    // Only the native model needs an asynchronous read beyond the viewport.
    this.copyNativeSelection =
      options.model.selectionTextAsync && options.onCopy;
    this.nativeSelection = options.getSelection
      ? new TerminalNativeSelection({
          proxy: this.proxy,
          input: options.input,
          target: options.pointerTarget,
          getSelection: options.getSelection,
          hasNativeSelection:
            this.copyNativeSelection &&
            (() => !!options.model.trackedSelection?.()),
          copySelection: () => options.onCopy(),
          mouseTracking: () => options.model.modes().mouseTracking,
          isMac: this.isMac,
        })
      : null;
    for (const [target, type, listener, listenerOptions] of this.listeners())
      target.addEventListener(type, listener, listenerOptions);
    this.loadCold(
      "IME anchor",
      () => import("./ImeAnchor"),
      ({ ImeAnchor }) => {
        this.imeAnchor = new ImeAnchor(options.input.style, () =>
          this.cursorCell(),
        );
      },
    );
    this.loadCold(
      "mouse reporting",
      () => import("./TerminalMouse"),
      ({ TerminalMouse }) => {
        this.mouse = new TerminalMouse({
          model: options.model,
          pointerTarget: options.pointerTarget,
          cellSize: options.cellSize,
          gridShiftY: options.gridShiftY,
          send: (report) => {
            if (!this.disposed) options.onData(report);
          },
        });
      },
    );
  }

  /**
   * Cold paths load apart from the keyboard: only composing users need the
   * anchor and only programs that track the mouse need the reports. Each loads
   * on its own, is retried once and reported once if it still fails; the
   * keyboard works without them.
   */
  private loadCold<T>(
    name: string,
    load: () => Promise<T>,
    use: (module: T) => void,
    retry = true,
  ): void {
    void load().then(
      (module) => {
        if (!this.disposed) use(module);
      },
      (error: unknown) => {
        if (this.disposed) return;
        if (retry) this.loadCold(name, load, use, false);
        else console.warn(`Tyller: ${name} failed to load`, error);
      },
    );
  }

  paste(text: PasteSnapshot): void {
    if (this.disposed || !text) return;
    this.lastData = "";
    this.nativeSelection?.reset();
    if (this.options.onPaste?.(text)) return;
    if (!this.deferPaste(text, this.deliverPaste) && typeof text === "string")
      this.deliverPaste(text);
  }

  // Leave synchronous pastes to the caller, including CodeMirror in block mode.
  deferPaste(text: PasteSnapshot, insert: (value: string) => void): boolean {
    if (typeof text !== "string") {
      this.pastes.read((fresh) => {
        if (fresh) insert(fresh);
      }, text);
      return true;
    }
    if (this.pastes.size === 0) return false;
    this.pastes.add({ deliver: () => insert(text), cancel: () => {} });
    this.pastes.drain();
    return true;
  }

  private readonly deliverPaste = (text: string): void => {
    if (this.options.model.nativeInput) {
      this.options.model.scrollToBottom();
      this.options.model.nativeInput({ kind: "paste", text });
      return;
    }
    this.emitText(
      encodeTerminalPaste(text, this.options.model.modes().bracketedPaste),
      "paste",
      false,
    );
  };

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.cancelPendingPastes();
    this.pasteKey.dispose();
    this.imeAnchor?.end();
    this.mouse?.dispose();
    this.nativeSelection?.dispose();
    this.proxy.dispose();
    this.keys.dispose();
    for (const [target, type, listener] of this.listeners())
      target.removeEventListener(type, listener);
  }

  private listeners(): [
    EventTarget,
    string,
    EventListener,
    AddEventListenerOptions?,
  ][] {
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
      [
        pointerTarget,
        "wheel",
        this.wheel.handle as EventListener,
        { passive: false },
      ],
    ];
  }

  /** Which Option keys are held (1 left, 2 right): a key event does not say. */
  private trackOptionKeys(event: KeyboardEvent, down: boolean): void {
    const bit =
      event.code === "AltLeft" ? 1 : event.code === "AltRight" ? 2 : 0;
    if (bit)
      this.optionKeys = down ? this.optionKeys | bit : this.optionKeys & ~bit;
    if (!event.altKey) this.optionKeys = 0;
  }

  private readonly handleKeyDown = (event: KeyboardEvent): void => {
    this.nativeSelection?.reset();
    this.trackOptionKeys(event, true);
    if (ignoredForIme(event, this.keyContext)) return;

    let route = routeKeyDown(event, this.keyContext);
    if (route.kind === "paste") {
      // Not consumed: the browser pastes into the input, and `handlePaste`
      // sends the text on, with no prompt.
      if (this.options.nativePaste?.()) return;
      this.lastData = "";
      consume(event);
      this.pasteKey.press(event, route);
      return;
    }
    if (route.kind === "copy") {
      if (this.options.onCopy(route.clear)) {
        consume(event);
        return;
      }
      route = routeKeyDown(event, this.keyContext, true);
    }

    if (this.options.onKeyDown?.(event)) {
      consume(event);
      return;
    }

    switch (route.kind) {
      case "bytes":
        consume(event);
        if (route.text === "\x03") this.cancelPendingPastes();
        this.emitText(route.text, "keydown");
        return;
      case "text":
        consume(event);
        this.emitText(
          route.text,
          "keydown",
          true,
          true,
          true,
          route.key === null ? undefined : { event, key: route.key },
        );
        return;
      case "key": {
        if (this.pastes.size && (!event.ctrlKey || event.key === "Enter")) {
          consume(event);
          const { key, utf8 } = route;
          this.pastes.after(() => {
            if (this.keys.sendNativeKeyDown(event, key, utf8)) return;
            const bytes = this.keys.encodeKeyDown(event, key, utf8);
            if (bytes.length) this.options.onData(bytes);
          });
          return;
        }
        if (this.keys.sendNativeKeyDown(event, route.key, route.utf8)) {
          consume(event);
          return;
        }
        const encoded = this.keys.encodeKeyDown(event, route.key, route.utf8);
        if (encoded.byteLength > 0) {
          consume(event);
          this.keys.cancelPastesOnInterrupt(event, encoded);
          this.options.model.scrollToBottom();
          this.options.onData(encoded);
        }
        return;
      }
      default:
        return;
    }
  };

  cancelPendingPastes(): void {
    this.pastes.cancel();
  }

  private readonly handleKeyUp = (event: KeyboardEvent): void => {
    this.trackOptionKeys(event, false);
    if (event.key === this.lastData) this.lastData = "";
    this.pasteKey.released(event);
    this.keys.handleKeyUp(event);
    if (this.pastes.size && this.keyContext.kittyFlags())
      this.pastes.after(() => this.keys.handleKeyUp(event), false);
  };

  private readonly handleTextInput = (event: InputEvent): void => {
    if (this.composing || event.isComposing) return;
    const { inputType } = event;
    if (event.type === "input") {
      // Some macOS input methods commit text without beforeinput, then
      // send a keyCode 229 keydown that belongs to the IME.
      if (this.isMac && inputType === "insertText" && event.data)
        this.emitText(event.data, "input", true, true, true);
      return;
    }
    if (inputType === "insertFromPaste") {
      this.handlePaste(event);
      return;
    }
    const text =
      inputType === "insertText" || inputType === "insertReplacementText";
    const data = text
      ? event.data
      : (BEFORE_INPUT_BYTES.get(inputType) ?? null);
    if (!data) return;
    consume(event);
    this.emitText(data, "beforeinput", true, true, text);
    this.proxy.arm();
  };

  private readonly handleCompositionStart = (): void => {
    this.lastData = "";
    this.composing = true;
    this.imeAnchor?.begin();
  };

  private readonly handleCompositionEnd = (event: CompositionEvent): void => {
    this.composing = false;
    this.imeAnchor?.end();
    if (event.data) this.emitText(event.data, "composition", true, true, true);
    this.proxy.arm();
  };

  private readonly handlePaste = (event: ClipboardEvent | InputEvent): void => {
    if (event.defaultPrevented) return;
    const text = terminalPasteSnapshot(
      "clipboardData" in event
        ? event.clipboardData?.getData("text/plain")
        : (event.data ?? event.dataTransfer?.getData("text/plain")),
    );
    const file = eventImage("clipboardData" in event ? event.clipboardData : event.dataTransfer);
    if (file && text === "" && this.options.onPasteImage) {
      consume(event);
      this.paste(this.options.onPasteImage(Promise.resolve(""), file));
      return;
    }
    if (!text) return;
    consume(event);
    this.paste(text);
  };

  private readonly handleFocus = (): void => {
    if (this.options.model.nativeInput)
      this.options.model.nativeInput({ kind: "focus", focused: true });
    else if (this.options.model.modes().focusReporting) {
      this.emitText("\x1b[I", "keydown", false, false);
    }
  };

  private readonly handleBlur = (): void => {
    this.lastData = "";
    if (this.options.onPasteImage) this.cancelPendingPastes();
    this.pasteKey.releaseAll();
    this.keys.releaseAll();
    this.mouse?.releaseButtons();
    this.optionKeys = 0;
    this.composing = false;
    this.imeAnchor?.end();
    this.wheel.reset();
    if (this.options.model.nativeInput)
      this.options.model.nativeInput({ kind: "focus", focused: false });
    else if (this.options.model.modes().focusReporting) {
      this.emitText("\x1b[O", "keydown", false, false);
    }
  };

  private cursorCell(): {
    left: number;
    top: number;
    width: number;
    height: number;
  } | null {
    const cell = this.options.cellSize();
    if (!(cell.width > 0 && cell.height > 0)) return null;
    const cursor = this.options.model.cursor();
    return {
      left: cursor.x * cell.width,
      top: cursor.y * cell.height - (this.options.gridShiftY?.() ?? 0),
      width: cell.width,
      height: cell.height,
    };
  }

  private emitText(
    data: string,
    source: InputSource,
    deduplicate = true,
    scrollToBottom = true,
    editableText = false,
    keyed?: { event: KeyboardEvent; key: Key },
  ): void {
    if (this.disposed) return;
    const now = performance.now();
    // A key or composition may echo through beforeinput and then input.
    // A fresh keydown always starts a new edit, even for the same character.
    if (
      deduplicate &&
      (source === "beforeinput" || source === "input") &&
      this.lastSource !== "input" &&
      this.lastSource !== source &&
      data === this.lastData &&
      now - this.lastDataAt < DUPLICATE_INPUT_WINDOW_MS
    ) {
      this.lastSource = source;
      return;
    }
    // A paste is an independent edit. Never retain it as a possible key echo.
    this.lastData = deduplicate ? data : "";
    this.lastSource = source;
    this.lastDataAt = now;
    if (editableText && this.options.onText?.(data)) return;
    if (source !== "paste" && this.pastes.size) {
      this.pastes.after(() => this.sendText(data, source, scrollToBottom, keyed));
      return;
    }
    this.sendText(data, source, scrollToBottom, keyed);
  }

  private sendText(data: string, source: InputSource, scrollToBottom: boolean,
    keyed?: {event: KeyboardEvent; key: Key}) {
    if (
      keyed &&
      this.keys.sendNativeKeyDown(keyed.event, keyed.key, undefined, data)
    )
      return;
    if (scrollToBottom) this.options.model.scrollToBottom();
    let bytes = keyed
      ? this.keys.encodeKeyDown(keyed.event, keyed.key)
      : this.encoder.encode(data);
    // Typed text is never dropped because the encoder had no form for the key.
    if (keyed && bytes.byteLength === 0) bytes = this.encoder.encode(data);
    if (bytes.byteLength > 0) {
      if (source === "paste") this.options.onData(bytes, true);
      else this.options.onData(bytes);
    }
  }
}
