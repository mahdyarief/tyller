import { ensureMonoFontsLoaded } from "@/core/fonts";
import { ghosttyBlocks } from "@/features/terminal/ghostty/blockSessionRegistry";
import { loadSessionRenderer } from "@/features/terminal/ghostty/loadSessionRenderer";
import {
  fontSpecKey,
  measureTerminalFont,
  readTerminalGpuTheme,
  rgbToInt,
  type TerminalFontSpec,
} from "./gpu/terminalVisuals";
import { TextTerminalSurface } from "./TextTerminalSurface";
import type { WebGlTerminalSurface } from "./webgl/WebGlTerminalSurface";
import { applyBlockInputMode, createGhosttyInput, focusSessionSurface } from "./ghosttySessionInput";
import {
  type GhosttySession,
  type GhosttySessionPreferences,
  type GhosttySurface,
  type GhosttySurfaceBaseOptions,
  isWebGlUnavailable,
  logSurfaceError,
  sessionFailure,
  toError,
} from "./ghosttySessionTypes";

export function updateCursorOptions(
  session: GhosttySession,
  cursorBlink: GhosttySessionPreferences["terminalCursorBlink"],
  cursorStyle: GhosttySessionPreferences["terminalCursorStyle"],
): void {
  const options = session.surfaceOptions;
  if (
    !options ||
    (options.cursorBlink === cursorBlink && options.cursorStyle === cursorStyle)
  )
    return;
  session.surface?.setCursorOptions(cursorBlink, cursorStyle);
  session.surfaceOptions = { ...options, cursorBlink, cursorStyle };
}

export function applyThemeToSession(session: GhosttySession): void {
  if (!session.model || !session.surface) return;
  const theme = readTerminalGpuTheme();
  session.model.setColors(
    rgbToInt(theme.foreground),
    rgbToInt(theme.background),
    rgbToInt(theme.cursor),
    theme.palette.map(rgbToInt),
  );
  session.surface.setTheme(theme);
  void session.pty?.setColors(theme).catch(() => {});
  if (session.surfaceOptions)
    session.surfaceOptions = { ...session.surfaceOptions, theme };
}

export function attachGhosttySurface(
  session: GhosttySession,
  surface: GhosttySurface,
  isCurrent: () => boolean,
): void {
  if (!session.container) return;
  surface.attach(session.container);
  surface.setVisible(true);
  surface.setFocused(session.focused);
  applyBlockInputMode(session, isCurrent, surface);
  if (session.focused) focusSessionSurface(session, surface, isCurrent);
}

export function createWebGlFallbackSurface(
  session: GhosttySession,
  generation: number,
  options: GhosttySurfaceBaseOptions,
  Surface: typeof WebGlTerminalSurface,
): WebGlTerminalSurface {
  const surface = new Surface({
    ...options,
    onError: (error) => {
      queueMicrotask(() => {
        if (
          !session.disposed &&
          generation === session.generation &&
          session.surface === surface
        ) {
          reportRendererFailure(session, error);
        }
      });
    },
  });
  return surface;
}

export async function recoverGhosttyRenderer(
  session: GhosttySession,
  generation: number,
  isCurrent: () => boolean,
  cause?: Error,
): Promise<void> {
  const failedSurface = session.surface;
  const options = session.surfaceOptions;
  if (
    session.disposed ||
    generation !== session.generation ||
    !options ||
    !session.model ||
    (cause && failedSurface?.backend !== "ghostty-webgpu")
  )
    return;
  try {
    if (!(await replaceGhosttySurface(session, generation, options, isCurrent))) return;
  } catch (error) {
    if (
      session.disposed ||
      generation !== session.generation ||
      session.surface !== failedSurface
    )
      return;
    const failure = toError(error);
    reportRendererFailure(
      session,
      cause
        ? new Error(
            `WebGPU failed (${cause.message}); WebGL fallback failed (${failure.message})`,
          )
        : failure,
    );
    return;
  }
  if (cause)
    console.warn(
      "[tyller] WebGPU renderer failed; preserved the live Ghostty model, PTY, and scrollback with WebGL:",
      cause.message,
    );
}

export async function replaceGhosttySurface(
  session: GhosttySession,
  generation: number,
  options: GhosttySurfaceBaseOptions,
  isCurrent: () => boolean,
): Promise<GhosttySurface | null> {
  session.cancelFocusRetry?.();
  return loadSessionRenderer(
    session,
    generation,
    () =>
      Promise.all([
        import("@/features/terminal/ghostty/webgl/WebGlTerminalSurface"),
        import("./replaceSessionSurface"),
      ]),
    ([renderer, { replaceSessionSurface }]) => {
      const currentOptions = session.surfaceOptions ?? options;
      const fallbackFailure: { error: Error | null } = { error: null };
      const replacement = replaceSessionSurface(
        session,
        () => {
          try {
            return createWebGlFallbackSurface(
              session,
              generation,
              currentOptions,
              renderer.WebGlTerminalSurface,
            );
          } catch (error) {
            fallbackFailure.error = toError(error);
            if (!isWebGlUnavailable(fallbackFailure.error))
              throw fallbackFailure.error;
            return new TextTerminalSurface(currentOptions);
          }
        },
        (surface) => {
          if (session.visible && session.container)
            attachGhosttySurface(session, surface, isCurrent);
        },
        (surface) => createGhosttyInput(session, currentOptions.model, surface),
      );
      session.rendererError =
        replacement instanceof TextTerminalSurface
          ? (fallbackFailure.error?.message ??
            "WebGL2 is unavailable in this webview")
          : null;
      session.callbacks.onError?.(sessionFailure(session));
      session.callbacks.onSearchReady?.(replacement.searchController());
      return replacement;
    },
  );
}

export function reportRendererFailure(session: GhosttySession, error: Error): void {
  if (session.disposed) return;
  session.cancelFocusRetry?.();
  logSurfaceError(session.surface?.backend ?? session.backend, error);
  session.rendererError = error.message;
  session.surface?.setVisible(false);
  session.surface?.detach();
  session.callbacks.onError?.(sessionFailure(session));
}

export async function updateSessionFont(
  session: GhosttySession,
  font: TerminalFontSpec,
): Promise<void> {
  if (fontSpecKey(session.font) === fontSpecKey(font)) return;
  session.font = font;
  if (session.surface && !session.disposed)
    await applySessionFont(session, font);
}

export async function applySessionFont(
  session: GhosttySession,
  font: TerminalFontSpec,
): Promise<void> {
  const generation = session.generation;
  await ensureMonoFontsLoaded();
  await document.fonts.ready;
  const metrics = await measureTerminalFont(font);
  if (
    generation !== session.generation ||
    session.disposed ||
    !session.surface ||
    fontSpecKey(session.font) !== fontSpecKey(font)
  ) {
    return;
  }
  session.surface.setFontMetrics(metrics);
  ghosttyBlocks(session.leafId)?.changed();
  if (session.surfaceOptions)
    session.surfaceOptions = { ...session.surfaceOptions, metrics };
}
