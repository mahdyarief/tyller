import type { PasteSnapshot } from "@/features/terminal/lib/terminalClipboard";
import type { GhosttyTerminalModelApi } from "../ghosttyTerminalModel";
import type { MacOptionAsAlt } from "./macOptionAsAlt";

export const DUPLICATE_INPUT_WINDOW_MS = 75;
export const PASTE_READ_TIMEOUT_MS = 3000;
export const MAX_QUEUED_PASTES = 32;

export type InputSource =
  | "keydown"
  | "beforeinput"
  | "input"
  | "composition"
  | "paste";

export type QueuedPaste = {
  readonly dependent?: boolean;
  readonly cancel: () => void;
  deliver?: () => void | Promise<void>;
};

export type GhosttyInputControllerOptions = {
  readonly model: GhosttyTerminalModelApi;
  readonly input: HTMLTextAreaElement;
  readonly pointerTarget: HTMLElement;
  readonly cellSize: () => { width: number; height: number };
  /** CSS pixels the drawn grid is moved up inside the pointer target; zero when absent. */
  readonly gridShiftY?: () => number;
  readonly onData: (bytes: Uint8Array, paste?: boolean) => void;
  /** `clear`: drop the selection once it is on the clipboard. */
  readonly onCopy: (clear?: boolean) => boolean;
  readonly getSelection?: () => string | null;
  /** Let the prompt capture its target before an asynchronous clipboard read. */
  readonly onPaste?: (text: PasteSnapshot) => boolean;
  readonly onText?: (text: string) => boolean;
  readonly onKeyDown?: (event: KeyboardEvent) => boolean;
  /** Which Option key acts as Alt (Meta); read per key so a preference change applies at once. */
  readonly macOptionAsAlt?: () => MacOptionAsAlt;
  readonly isMac?: boolean;
  readonly isWindows?: boolean;
  /** Selected-placeholder input proxy (a macOS WebKit fix); defaults to `isMac`. */
  readonly inputPlaceholder?: boolean;
  /** Wheel distance multiplier; read per event so a preference change applies at once. */
  readonly scrollSpeed?: () => number;
  /** Tyller: Ctrl+C copies a selection when one exists; off restores SIGINT. Defaults true. */
  readonly smartCopyPaste?: () => boolean;
  /** Browser remote mode: let the browser's own paste event deliver the text. */
  readonly nativePaste?: () => boolean;
  /** Tyller: save a clipboard image where the terminal's programs can read it. */
  readonly onPasteImage?: (text: Promise<string | null>, file?: Blob) => Promise<string | null>;
  /** The active application shares this desktop clipboard. */
  readonly acceptsClipboardImage?: () => boolean;
};

/** What an editing command that reaches the input element means to the PTY. */
export const BEFORE_INPUT_BYTES: ReadonlyMap<string, string> = new Map([
  ["insertLineBreak", "\r"],
  ["insertParagraph", "\r"],
  ["deleteContentBackward", "\x7f"],
  ["deleteContentForward", "\x1b[3~"],
]);

export function consume(event: Event): void {
  event.preventDefault();
  event.stopPropagation();
}
