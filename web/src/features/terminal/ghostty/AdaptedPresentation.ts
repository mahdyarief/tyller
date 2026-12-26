import type { GhosttyTerminalEvent } from "@tyller/ghostty-core/protocol";
import { PromptPresentationGate } from "./core/PromptPresentationGate";
import { ResizePromptHold } from "./core/ResizePromptHold";
import { SynchronizedOutputPresentationGate } from "./core/SynchronizedOutputPresentationGate";

/** Tells renderers about damage, except while a prompt or a synchronized update is half drawn. */
export class AdaptedPresentation {
  readonly #listeners = new Set<() => void>();
  readonly #prompt = new PromptPresentationGate(() => this.notify());
  readonly #resizeHold = new ResizePromptHold(() => this.notify());
  readonly #synchronizedOutput = new SynchronizedOutputPresentationGate(() =>
    this.notify(),
  );
  #writeDepth = 0;
  #pending = false;

  get suppressed(): boolean {
    return (
      this.#prompt.suppressed ||
      this.#resizeHold.suppressed ||
      this.#synchronizedOutput.suppressed
    );
  }

  get promptErased(): boolean {
    return this.#resizeHold.promptErased;
  }

  subscribe(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  /** A frame took the damage; the next change notifies again. */
  delivered(): void {
    this.#pending = false;
  }

  /**
   * A write can end one prompt or synchronized update and start the next.
   * Wait for the final state before waking a renderer.
   */
  writeStarted(): void {
    this.#writeDepth++;
  }

  writeEnded(): void {
    this.#writeDepth--;
  }

  observe(event: GhosttyTerminalEvent): void {
    if (event.type === "synchronized-output-reset")
      this.#synchronizedOutput.observe(false);
    this.#prompt.observe(event);
    this.#resizeHold.observe(event);
  }

  observeSynchronizedOutput(active: boolean): void {
    this.#synchronizedOutput.observe(active);
  }

  resized(alternateScreen: boolean): void {
    this.#resizeHold.resized(alternateScreen);
  }

  clearListeners(): void {
    this.#listeners.clear();
  }

  dispose(): void {
    this.#prompt.dispose();
    this.#resizeHold.dispose();
    this.#synchronizedOutput.dispose();
  }

  notify(): void {
    if (
      this.#writeDepth > 0 ||
      this.#pending ||
      this.#listeners.size === 0 ||
      this.suppressed
    ) {
      return;
    }
    this.#pending = true;
    for (const listener of this.#listeners) listener();
  }
}
