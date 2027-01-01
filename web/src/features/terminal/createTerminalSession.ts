import type { BeginEditorNavigation } from "@/features/panes";
import { terminalBackendFor } from "@/features/terminal/backend/selection";
import {
  type GhosttySessionFailure,
  ghosttyBackendForLeaf,
  ghosttySessionActions,
  mountGhosttySession,
  writeToGhosttySession,
} from "@/features/terminal/ghostty/ghosttySession";
import type { GhosttyTerminalModelApi } from "@/features/terminal/ghostty/ghosttyTerminalModel";
import type { TerminalSearchController } from "@/features/terminal/search/TerminalSearchController";
import { type Accessor, createEffect, createSignal, untrack } from "solid-js";
import { useTerminalSessionServices } from "./sessionServices";

type Options = {
  leafId: number;
  tabId: number;
  container: Accessor<HTMLDivElement | undefined>;
  visible: Accessor<boolean>;
  focused: Accessor<boolean>;
  initialCwd?: string;
  /** Explicit shell for this pane; absent means the setting's shell. */
  shell?: string | null;
  blocks: boolean;
  beginEditorNavigation?: BeginEditorNavigation;
  onExit?: (code: number) => void;
  onTitle?: (title: string) => void;
  onCwd?: (cwd: string) => void;
  onPty?: (id: number | undefined) => void;
  onSearchReady?: (search: TerminalSearchController) => void;
  /** Dev-server address detected in this pane's output (row 188). */
  onDevServer?: (event: {
    leafId: number;
    ptyInstance: number | null;
    url: string;
    port: number;
  }) => void;
};

export function createTerminalSession(options: Options) {
  const [model, setModel] = createSignal<GhosttyTerminalModelApi | null>(null);
  const [error, setError] = createSignal<GhosttySessionFailure | null>(null);
  const [scrolledUp, setScrolledUp] = createSignal(false);
  const { font, settings, services, themeRevision } =
    useTerminalSessionServices(options.beginEditorNavigation);

  // Choose the renderer once for the life of this leaf.
  const backend =
    ghosttyBackendForLeaf(options.leafId) ??
    untrack(() => terminalBackendFor(settings().terminalRenderer));
  const actions = ghosttySessionActions(options.leafId);
  let mounted: ReturnType<typeof mountGhosttySession> | undefined;

  // The jump-to-bottom button (row 69): track whether the model is scrolled
  // away from the live edge outside the alternate screen.
  createEffect(model, (current) => {
    if (!current) {
      setScrolledUp(false);
      return;
    }
    const update = () =>
      setScrolledUp(
        current.scrollPosition().offset > 0 && !current.modes().alternateScreen,
      );
    update();
    return current.subscribeDamage(update);
  });

  createEffect(options.container, (container) => {
    if (!container) return;
    const attachment = mountGhosttySession({
      leafId: options.leafId,
      tabId: options.tabId,
      backend,
      container,
      // The pane's cwd callback can update workspace state. The initial cwd
      // only applies to a newly created session.
      initialCwd: options.initialCwd,
      shell: options.shell,
      blocks: options.blocks,
      font: font(),
      services,
      callbacks: {
        onModel: setModel,
        onError: setError,
        onPty: options.onPty,
        onSearchReady: options.onSearchReady,
        onExit: options.onExit,
        onCwd: options.onCwd,
        onTitle: options.onTitle,
        onDevServer: options.onDevServer,
      },
    });
    mounted = attachment;
    attachment.setPresentation(options.visible(), options.focused());
    return () => {
      mounted = undefined;
      attachment.dispose();
    };
  });
  createEffect(
    () => [options.visible(), options.focused()] as const,
    ([visible, focused]) => {
      mounted?.setPresentation(visible, focused);
    },
  );
  createEffect(font, (next) => mounted?.setFont(next));
  createEffect(
    () =>
      [settings().terminalCursorBlink, settings().terminalCursorStyle] as const,
    ([blink, style]) => mounted?.setCursorOptions(blink, style),
  );
  createEffect(themeRevision, () => {
    const frame = requestAnimationFrame(actions.applyTheme);
    return () => cancelAnimationFrame(frame);
  });
  return {
    ...actions,
    backend,
    model,
    error,
    scrolledUp,
    jumpToBottom: () => model()?.scrollToBottom() ?? false,
    scrollToBottom: () => model()?.scrollToBottom() ?? false,
    // History keys are shell bytes, not prompt text: bypass the Cc-checked
    // prompt path and enqueue directly (the shell's own chord normally
    // never reaches this port; only a remapped chord does).
    writeShellKey: (data: string) => {
      writeToGhosttySession(options.leafId, data);
    },
    screenReader: () => settings().terminalScreenReader,
  };
}
