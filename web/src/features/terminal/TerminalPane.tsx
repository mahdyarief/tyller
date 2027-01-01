import type { BeginEditorNavigation } from "@/features/panes";
import { ghosttyBlocks } from "@/features/terminal/ghostty/blockSessionRegistry";
import { ghosttyBlockGeometry } from "@/features/terminal/ghostty/ghosttySession";
import type { TerminalSearchController } from "@/features/terminal/search/TerminalSearchController";
import { Icon } from "@/ui/icon";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import {
  createEffect,
  createSignal,
  Loading,
  lazy,
  onSettled,
  Show,
  untrack,
} from "solid-js";
import { createTerminalSession } from "./createTerminalSession";
import { EndedTerminal, type WorkerEnd } from "./EndedTerminal";
import { watchDesktopActivity } from "./lib/desktopActivity";
import { desktopViewer, viewerBounds } from "./lib/desktopViewer";
import { createTerminalActivity } from "./lib/terminalActivity";
import { TerminalActivity } from "./TerminalActivity";

const AccessibleOutput = lazy(() => import("./TerminalAccessibleOutput"));
const BlockOverlay = lazy(() => import("./TerminalBlockOverlay"));

export type TerminalPaneHandle = {
  writeAtPrompt(data: string, stillFocused?: () => boolean): Promise<boolean>;
  focus(): void;
  getSelection(): string | null;
  scrollToBottom(): boolean;
  writeShellKey(data: string): void;
};

export type TerminalPaneProps = {
  leafId: number;
  tabId: number;
  dropTarget?: boolean;
  visible: boolean;
  focused?: boolean;
  initialCwd?: string;
  /** Explicit shell for this pane; absent means the setting's shell. */
  shell?: string | null;
  blocks?: boolean;
  registerHandle?(leafId: number, handle: TerminalPaneHandle | null): void;
  controlId?: number;
  onPty?: (id: number | undefined) => void;
  onSearchReady?(leafId: number, controller: TerminalSearchController): void;
  onExit?(leafId: number, code: number): void;
  onCwd?(leafId: number, cwd: string): void;
  /** Dev-server address detected in this pane's output (row 188). */
  onDevServer?(event: {
    leafId: number;
    ptyInstance: number | null;
    url: string;
    port: number;
  }): void;
  beginEditorNavigation?: BeginEditorNavigation;
  /** Why this pane's terminal is gone, when it was a worker's. */
  workerEnd?: WorkerEnd;
  onOpenTask?(runId: string): void;
  onClose?(): void;
};

/** The host or the page no longer has a live terminal for this pane. */
const LOST =
  /^(Terminal pane is disconnected|target is no longer live|no trusted owner for pane)$/;

export function TerminalPane(props: TerminalPaneProps) {
  const [container, setContainer] = createSignal<HTMLDivElement>();
  let pane!: HTMLDivElement;
  const { leafId, tabId, blocks, initialCwd, shell } = untrack(() => ({
    leafId: props.leafId,
    tabId: props.tabId,
    blocks: props.blocks ?? false,
    initialCwd: props.initialCwd,
    shell: props.shell,
  }));
  const focused = () => props.focused ?? true;
  const rendererFallback = () =>
    session.error()?.kind === "renderer" &&
    /webgl2 is unavailable in this webview/i.test(
      session.error()?.message ?? "",
    );
  const [exited, setExited] = createSignal(false);
  const lost = () => {
    const error = session.error();
    return error?.kind === "startup" && LOST.test(error.message);
  };
  // An exit closes most tabs at once: only one that stays says so.
  const [stays, setStays] = createSignal(false);
  createEffect(exited, (value) => {
    if (!value) return;
    const timer = setTimeout(() => setStays(true), 500);
    return () => {
      clearTimeout(timer);
      setStays(false);
    };
  });
  const ended = () => lost() || (exited() && (!!props.workerEnd || stays()));
  const activity = createTerminalActivity();
  watchDesktopActivity(() => props.controlId, activity);
  const session = createTerminalSession({
    onTitle: activity.reportTitle,
    leafId,
    tabId,
    blocks,
    initialCwd,
    beginEditorNavigation: props.beginEditorNavigation,
    shell,
    container,
    visible: () => props.visible,
    focused,
    onPty: props.onPty,
    onSearchReady: (controller) => props.onSearchReady?.(leafId, controller),
    onExit: (code) => {
      setExited(true);
      props.onExit?.(leafId, code);
    },
    onCwd: (cwd) => props.onCwd?.(leafId, cwd),
    onDevServer: (event) => props.onDevServer?.(event),
  });

  onSettled(() => {
    props.registerHandle?.(leafId, session);
    return () => props.registerHandle?.(leafId, null);
  });
  onSettled(() => {
    if (!blocks) return;
    let down: { id: number; x: number; y: number } | undefined;
    const pointerDown = (event: PointerEvent) => {
      down =
        event.button === 0 &&
        event.detail <= 1 &&
        !event.shiftKey &&
        !event.altKey &&
        !event.metaKey &&
        !event.ctrlKey &&
        event.target instanceof Node &&
        container()?.contains(event.target)
          ? { id: event.pointerId, x: event.clientX, y: event.clientY }
          : undefined;
    };
    const clearDown = () => {
      down = undefined;
    };
    // Pointer events need not supply a click count. The compatibility
    // mousedown still distinguishes word and line selection.
    const mouseDown = (event: MouseEvent) => {
      if (event.detail > 1) clearDown();
    };
    const pointerUp = (event: PointerEvent) => {
      const origin = down;
      clearDown();
      if (
        !(event.target instanceof Node) ||
        !container()?.contains(event.target)
      ) {
        return;
      }
      const state = ghosttyBlocks(leafId);
      if (
        origin?.id === event.pointerId &&
        Math.hypot(event.clientX - origin.x, event.clientY - origin.y) <= 4 &&
        state?.model &&
        !state.model.trackedSelection?.()
      ) {
        const geometry = ghosttyBlockGeometry(leafId);
        if (geometry && geometry.height > 0) {
          const row = Math.floor(
            (event.clientY - geometry.top) / geometry.height,
          );
          if (row >= 0 && row < state.model.rows) {
            state.controller?.selectAtLine(
              state.model.bufferLineAtViewportRow(row),
            );
          }
        }
      }
      if (state?.getMode() === "prompt") state.focus?.();
    };
    pane.addEventListener("pointerdown", pointerDown, true);
    pane.addEventListener("mousedown", mouseDown, true);
    pane.addEventListener("pointerup", pointerUp);
    pane.addEventListener("pointercancel", clearDown);
    pane.addEventListener("lostpointercapture", clearDown);
    return () => {
      pane.removeEventListener("pointerdown", pointerDown, true);
      pane.removeEventListener("mousedown", mouseDown, true);
      pane.removeEventListener("pointerup", pointerUp);
      pane.removeEventListener("pointercancel", clearDown);
      pane.removeEventListener("lostpointercapture", clearDown);
    };
  });

  return (
    <div
      ref={pane}
      class={`zoom-exempt relative h-full w-full ${desktopViewer(props.controlId) ? "overflow-auto" : "overflow-hidden"}`}
      style={{
        visibility: props.visible ? "visible" : "hidden",
        "pointer-events": props.visible ? "auto" : "none",
      }}
      data-control-pty={props.visible ? props.controlId : undefined}
      data-terminal-backend={session.backend}
      data-terminal-drop-leaf={props.visible ? leafId : undefined}
    >
      <div
        ref={setContainer}
        style={viewerBounds(props.controlId)}
        class={
          ended() ? "absolute inset-x-0 top-0 bottom-11" : "absolute inset-0"
        }
      />
      <Show when={props.visible && !ended()}>
        <TerminalActivity activity={activity} focused={focused()} />
      </Show>
      <Show when={desktopViewer(props.controlId)}>
        <span
          role="status"
          class="pointer-events-none absolute right-1 top-1 z-10 rounded bg-background/90 px-2 py-1 text-xs text-muted-foreground"
        >
          Controlled on another device
        </span>
      </Show>
      <Show when={ended()}>
        <div class="absolute inset-x-0 bottom-0 z-10">
          <EndedTerminal
            end={props.workerEnd}
            onOpenTask={props.onOpenTask}
            onClose={props.onClose}
          />
        </div>
      </Show>
      <Show
        when={
          session.screenReader() || rendererFallback() ? session.model() : null
        }
      >
        {(model) => (
          <Loading>
            <AccessibleOutput
              model={model()}
              visible={props.visible}
              focused={focused()}
              onExit={session.focus}
              forceVisible={rendererFallback()}
            />
          </Loading>
        )}
      </Show>
      {blocks && (
        <Loading>
          <BlockOverlay leafId={leafId} visible={props.visible} />
        </Loading>
      )}
      <Show when={props.visible && props.dropTarget}>
        <div class="pointer-events-none absolute inset-2 grid place-items-center rounded-lg border border-primary/45 bg-background/70 text-xs font-medium text-foreground shadow-lg backdrop-blur-sm">
          Drop file path here
        </div>
      </Show>
      <Show
        when={
          props.visible &&
          session.model() &&
          session.scrolledUp() &&
          !session.error()
        }
      >
        <button
          type="button"
          aria-label="Jump to bottom"
          title="Jump to bottom"
          class="absolute right-[18px] bottom-3 z-10 flex size-7 items-center justify-center rounded-md border border-border bg-background/90 text-foreground shadow-md backdrop-blur-sm hover:bg-accent focus-visible:outline-2"
          onClick={() => session.jumpToBottom()}
        >
          <Icon icon={ArrowDown01Icon} size={14} strokeWidth={2} />
        </button>
      </Show>
      <Show when={!lost() && session.error()}>
        {(error) => (
          <div
            role="alert"
            class={
              rendererFallback()
                ? "absolute inset-x-0 top-0 z-20 flex flex-col items-center gap-2 border-b border-border bg-background/95 p-3 text-center text-xs"
                : "absolute inset-0 z-10 flex flex-col items-center justify-center gap-3 bg-background p-6 text-center text-sm"
            }
          >
            <strong>
              {error().kind === "renderer"
                ? "Unable to display terminal"
                : "Unable to start terminal"}
            </strong>
            <p class="max-w-md break-words text-muted-foreground">
              {error().message}
            </p>
            <Show when={error().kind === "renderer" && !rendererFallback()}>
              <p class="text-muted-foreground">
                Your terminal session is preserved. Retry to restore its
                display.
              </p>
            </Show>
            <Show when={rendererFallback()}>
              <p class="text-muted-foreground">
                The terminal session and input controller are still active.
                Focus terminal input to keep typing; output below follows the
                live session.
              </p>
              <button
                type="button"
                class="rounded-md border h-7 px-2.5 text-xs hover:bg-accent focus-visible:outline-2"
                onClick={session.focus}
              >
                Focus terminal input
              </button>
            </Show>
            <Show when={!rendererFallback()}>
              <button
                type="button"
                class="rounded-md border h-7 px-2.5 text-xs hover:bg-accent focus-visible:outline-2"
                onClick={session.retry}
              >
                {error().kind === "renderer" ? "Retry display" : "Retry"}
              </button>
            </Show>
          </div>
        )}
      </Show>
    </div>
  );
}
