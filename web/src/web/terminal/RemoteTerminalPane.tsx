import { toast } from "@/ui/toast";
import { createEffect, Show } from "solid-js";
import { encodePaste } from "./input";
import { NO_MODS } from "./namedKey";
import { startFeed } from "./paneConnect";
import { createPaneInput } from "./paneInput";
import { createPaneState, type RemoteTerminalProps } from "./paneState";
import { RemoteBlockOverlay } from "./RemoteBlockOverlay";
import { setRemotePtyFocus } from "./remoteFileDrop";
import { TypingBar } from "./TypingBar";
import {
  clampZoom,
  cursorInView,
  cursorSpan,
  isAwayFromBottom,
  viewportCanScroll,
} from "./view";

/**
 * One terminal as the browser sees it. Ported from React RemoteTerminal.
 * Replies are suppressed during snapshot/replay: the model has no reply
 * sink while the feed is replaying, and live replies go nowhere (the
 * controller has no sink either) — output is display-only here.
 */
export function RemoteTerminal(props: RemoteTerminalProps) {
  const pane = createPaneState(props);
  const {
    fits,
    background,
    setActive,
    setAwayFromBottom,
    fitScale,
    zoom,
    setZoom,
    natural,
    setHostEl,
    blockSurface,
    blockFrame,
    hasSelection,
    awayFromBottom,
    scrolledBack,
    wheelMotion,
    setScrolledBack,
    status,
    slowOpening,
    message,
    setMods,
    mods,
    refs,
    hostEl,
    restarts,
  } = pane;

  createEffect(
    () => [hostEl(), props.ptyId, restarts()] as const,
    ([hostEl, ptyId]) => {
      if (!hostEl) return;
      return startFeed(pane, hostEl, ptyId, tap);
    },
  );

  const {
    tap,
    scroll,
    attachInput,
    handleKeyDown,
    handlePaste,
    copyWithFeedback,
    sendKey,
    sendChar,
    sendBytes,
  } = createPaneInput(pane);

  const pinchDistance = (touches: TouchList) =>
    Math.hypot(
      touches[0]!.clientX - touches[1]!.clientX,
      touches[0]!.clientY - touches[1]!.clientY,
    );

  return (
    <div
      data-control-pty={props.hidden ? undefined : props.ptyId}
      data-terminal-drop-leaf={props.leafId}
      class="relative flex h-full min-h-0 w-full flex-col"
      style={
        fits() ? { "padding-bottom": "env(safe-area-inset-bottom)" } : undefined
      }
    >
      <div class="relative min-h-0 flex-1">
        <div
          ref={(element) => {
            refs.viewport = element;
          }}
          class={[
            fits() ? "h-full overflow-hidden" : "h-full overflow-auto",
            !props.app && "bg-black",
          ]}
          style={{
            "touch-action": "pan-x",
            background: props.app ? background() : undefined,
          }}
          // A fit request temporarily unscales the grid. Hit-test a touch
          // against the displayed cells before requesting another fit.
          onPointerDown={(event) => {
            if (fits() && event.pointerType !== "touch") setActive((n) => n + 1);
          }}
          onPointerUp={(event) => {
            if (fits() && event.pointerType === "touch") setActive((n) => n + 1);
          }}
          onWheel={(event) => {
            const el = event.currentTarget;
            // A browser turns Shift+wheel into sideways motion.
            const dy =
              event.shiftKey && !event.deltaY ? event.deltaX : event.deltaY;
            if (!viewportCanScroll(dy, el)) scroll(event, dy, event.deltaMode);
          }}
          onScroll={(event) => {
            const el = event.currentTarget;
            setAwayFromBottom(isAwayFromBottom(el));
            const model = refs.modelRef;
            if (model && refs.cellWidth) {
              refs.following = cursorInView(
                cursorSpan(model, refs.cellWidth, fitScale()),
                el,
              );
            }
          }}
          onTouchStart={(event) => {
            refs.swipe =
              event.touches.length === 1
                ? { y: event.touches[0]!.clientY }
                : null;
            if (event.touches.length === 2 && !fits()) {
              refs.pinch = { distance: pinchDistance(event.touches), zoom: zoom() };
            }
          }}
          onTouchMove={(event) => {
            if (refs.selectionRef?.isTouchSelecting()) {
              event.preventDefault();
              return;
            }
            if (refs.swipe && event.touches.length === 1) {
              const { clientX, clientY: y } = event.touches[0]!;
              const dy = refs.swipe.y - y;
              refs.swipe.y = y;
              const el = event.currentTarget;
              if (viewportCanScroll(dy, el)) el.scrollTop += dy;
              else
                scroll(
                  {
                    clientX,
                    clientY: y,
                    altKey: false,
                    ctrlKey: false,
                    shiftKey: false,
                  },
                  dy,
                );
              return;
            }
            if (!refs.pinch || event.touches.length !== 2 || !refs.pinch.distance) return;
            setZoom(
              clampZoom(
                (refs.pinch.zoom * pinchDistance(event.touches)) / refs.pinch.distance,
              ),
            );
          }}
          onTouchEnd={(event) => {
            if (event.touches.length < 2) refs.pinch = null;
            if (event.touches.length === 0) refs.swipe = null;
          }}
        >
          <div
            ref={(el) => {
              refs.gridBox = el;
            }}
            class="relative"
            style={
              {
                width: natural().width
                  ? `${natural().width * fitScale()}px`
                  : undefined,
                height: natural().height
                  ? `${natural().height * fitScale()}px`
                  : undefined,
              } as never
            }
          >
            <div
              class="relative"
              style={{
                width: natural().width ? `${natural().width}px` : undefined,
                height: natural().height ? `${natural().height}px` : undefined,
                transform: `scale(${fitScale()})`,
                "transform-origin": "top left",
              }}
            >
              <div ref={setHostEl} class="absolute inset-0 overflow-hidden" />
              <Show when={blockSurface()}>
                {(surface) => (
                  <RemoteBlockOverlay
                    controller={surface().controller}
                    frame={blockFrame()}
                    cellHeight={surface().cellHeight}
                  />
                )}
              </Show>
              <textarea
                ref={(el) => {
                  refs.input = el;
                  attachInput(el);
                  if (props.leafId != null && !props.hidden)
                    setRemotePtyFocus(props.leafId, () => el.focus());
                }}
                readonly={!props.typing}
                aria-label="Terminal input"
                autocapitalize="none"
                autocomplete="off"
                autocorrect="off"
                spellcheck={false}
                onKeyDown={handleKeyDown}
                onPaste={handlePaste}
                class="absolute inset-0 size-full resize-none bg-transparent p-0 text-transparent caret-transparent outline-none"
              />
            </div>
          </div>
        </div>
        {/* Phone touch copy: kept outside the scaled grid, at normal CSS size. */}
        <Show when={hasSelection()}>
          <button
            type="button"
            aria-label="Copy selection"
            class="hit-area absolute right-2 top-2 z-10 inline-flex h-7 min-w-11 items-center justify-center rounded-md bg-card px-2.5 text-xs text-foreground shadow"
            onClick={() => void copyWithFeedback()}
          >
            Copy
          </button>
        </Show>
        <Show when={awayFromBottom() || scrolledBack()}>
          <button
            type="button"
            aria-label="Jump to bottom"
            title="Jump to bottom"
            class="hit-area absolute bottom-3 right-4 z-10 flex size-7 items-center justify-center rounded-md border border-border bg-card/90 text-foreground shadow-sm hover:bg-accent"
            onClick={() => {
              if (refs.viewport) refs.viewport.scrollTop = refs.viewport.scrollHeight;
              wheelMotion.reset();
              if (refs.modelRef?.scrollToBottom()) setScrolledBack(false);
            }}
          >
            ↓
          </button>
        </Show>
      </div>

      <div
        role="status"
        class="pointer-events-none absolute inset-x-0 top-0 flex justify-center p-2"
      >
        <Show
          when={
            !props.ended &&
            (status() === "loading" ? slowOpening() : status() !== "live")
          }
        >
          <span class="rounded-md bg-black/70 px-2 py-1 text-xs text-white">
            {status() === "loading"
              ? "Opening terminal…"
              : status() === "reconnecting"
                ? "Reconnecting…"
                : status() === "closed"
                  ? "This terminal has exited."
                  : (message() ?? "The terminal could not be shown.")}
          </span>
        </Show>
      </div>

      <Show when={props.typingBar ?? props.typing}>
        <TypingBar
          onKey={sendKey}
          onChar={sendChar}
          onText={(text) => {
            const model = refs.modelRef;
            if (model) sendBytes(encodePaste(model, text), true);
          }}
          onInterrupt={() => {
            sendBytes(Uint8Array.of(3));
            setMods(NO_MODS);
          }}
          mods={mods()}
          onMods={setMods}
          keysOnly={props.app}
          onPaste={async () => {
            const clipboard = navigator.clipboard as Clipboard | undefined;
            if (!clipboard?.readText) {
              toast.info("Use the keyboard or a long press to paste");
              return;
            }
            let text = "";
            try {
              text = await clipboard.readText();
            } catch {
              toast.info("Use the keyboard or a long press to paste");
              return;
            }
            const model = refs.modelRef;
            if (!text) toast.info("Nothing to paste");
            else if (model) sendBytes(encodePaste(model, text), true);
          }}
          onCopy={() => void copyWithFeedback()}
        />
      </Show>

      <Show when={!props.canResize || pane.control() === "other"}>
        <div
          class="flex items-center justify-end gap-1 border-t border-border bg-card px-2 py-1 text-xs"
          style={{
            "padding-bottom": "max(0.25rem, env(safe-area-inset-bottom))",
          }}
        >
          <Show when={pane.control() === "other"}>
            <span role="status" class="mr-auto text-muted-foreground">Controlled on another device</span>
          </Show>
          <button
            type="button"
            onClick={() => setZoom((v) => clampZoom(v - 0.1))}
            class="rounded-md px-2 py-1 hover:bg-accent"
            aria-label="Zoom out"
            data-remote-touch-target=""
          >
            −
          </button>
          <button
            type="button"
            onClick={() => setZoom(1)}
            class="rounded-md px-2 py-1 tabular-nums hover:bg-accent"
            data-remote-touch-target=""
          >
            {Math.round(zoom() * 100)}%
          </button>
          <button
            type="button"
            onClick={() => setZoom((v) => clampZoom(v + 0.1))}
            class="rounded-md px-2 py-1 hover:bg-accent"
            aria-label="Zoom in"
            data-remote-touch-target=""
          >
            +
          </button>
        </div>
      </Show>
    </div>
  );
}
