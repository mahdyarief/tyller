import type { TerminalSurface } from "@/features/terminal/backend/contracts";
import type { WebGlTerminalSurfaceOptions } from "./webgl/WebGlTerminalSurface";
import { GhosttySearchController } from "./search/GhosttySearchController";

/** Input and session lifecycle for the model-backed text-only renderer fallback. */
export class TextTerminalSurface implements TerminalSurface {
  readonly backend: TerminalSurface["backend"];
  readonly isTextFallback = true;
  private readonly root = document.createElement("div");
  private readonly input = document.createElement("textarea");
  private readonly search: GhosttySearchController;
  private host: HTMLElement | null = null;
  private focused = false;
  private visible = true;
  private disposed = false;

  constructor(
    private readonly options: Omit<WebGlTerminalSurfaceOptions, "onError">,
  ) {
    this.backend = options.model.backend;
    this.root.className = "absolute inset-0 overflow-hidden";
    this.root.dataset.tyllerTerminalSurface = "";
    this.root.dataset.tyllerGhosttySurface = "text-fallback";
    this.input.setAttribute("aria-label", "Terminal input");
    this.input.setAttribute("autocapitalize", "off");
    this.input.setAttribute("autocomplete", "off");
    this.input.setAttribute("spellcheck", "false");
    this.input.style.cssText =
      "position:absolute;left:0;top:0;width:1px;height:1px;opacity:0;resize:none;pointer-events:none;";
    this.root.append(this.input);
    this.search = new GhosttySearchController(options.model, () => {});
  }

  attach(host: HTMLElement): void {
    if (this.disposed) return;
    this.host = host;
    if (this.root.parentElement !== host) host.append(this.root);
    if (this.focused) this.input.focus({ preventScroll: true });
  }

  detach(): void {
    this.root.remove();
    this.host = null;
  }

  focus(): void {
    this.focused = true;
    if (this.visible) this.input.focus({ preventScroll: true });
  }

  setFocused(focused: boolean): void {
    this.focused = focused;
    if (focused && this.visible) this.focus();
    else if (!focused && document.activeElement === this.input)
      this.input.blur();
  }

  setVisible(visible: boolean): void {
    this.visible = visible;
    this.root.style.visibility = visible ? "visible" : "hidden";
    if (!visible && document.activeElement === this.input) this.input.blur();
    else if (visible && this.focused) this.focus();
  }

  getSelection(): string | null {
    const selection = window.getSelection();
    const anchor = selection?.anchorNode;
    const pane = this.host?.parentElement;
    return anchor && pane?.contains(anchor) && selection.toString()
      ? selection.toString()
      : null;
  }

  getSelectionAsync(): Promise<string> | null {
    const selection = this.getSelection();
    return selection ? Promise.resolve(selection) : null;
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.search.dispose();
    this.detach();
    this.input.remove();
  }

  setCursorOptions(
    _blink: boolean,
    _style: "block" | "underline" | "bar",
  ): void {}
  setTheme(_theme: WebGlTerminalSurfaceOptions["theme"]): void {}
  setFontMetrics(_metrics: WebGlTerminalSurfaceOptions["metrics"]): void {}
  cellSize() {
    return {
      width: this.options.metrics.cellWidth,
      height: this.options.metrics.cellHeight,
    };
  }
  gridShiftY(): number {
    return 0;
  }
  setCursorEnabled(_enabled: boolean): void {}
  inputElement(): HTMLTextAreaElement {
    return this.input;
  }
  eventTarget(): HTMLElement {
    return this.root;
  }
  requestFrame(): void {}
  searchController(): GhosttySearchController {
    return this.search;
  }
}
