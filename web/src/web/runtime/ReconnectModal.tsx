import { Button } from "@/ui/button";
import { DialogSurface } from "@/ui/dialog-surface";
import { render } from "@solidjs/web";

function ReconnectModal(props: { reload: () => void; previous: Element | null }) {
  // The runtime needs the dialog even when the server cannot serve lazy chunks.
  return (
    <DialogSurface
      alert
      title={
        <>
          <span aria-hidden="true" class="mb-5 flex flex-col items-center gap-4">
            {/* The boot logo's original paths from docs/brand/tyller.svg. */}
            <svg class="reconnect-mark size-11" viewBox="0 0 1024 1024" aria-hidden="true">
              <rect width="1024" height="1024" rx="230" fill="#1e1e1e" />
              <g fill="none" stroke="#e2e2e2" stroke-width="92" stroke-linecap="round">
                <path d="M227 724 527 524" opacity=".4" />
                <path d="M227 324 527 524" />
                <path d="M647 724H797" />
                <circle cx="527" cy="524" r="38" fill="#e2e2e2" />
              </g>
            </svg>
            <span class="reconnect-bar text-muted-foreground" />
          </span>
          Reconnecting to Tyller...
        </>
      }
      titleClass="w-full text-center font-[family-name:'Inter_Variable',sans-serif] text-base font-semibold tracking-tight"
      description={
        <span class="block text-center text-sm leading-5 text-balance">
          Your terminals keep running. This closes by itself when the connection
          is back.
        </span>
      }
      overlayClass="bg-black/50 duration-180 ease-out supports-backdrop-filter:backdrop-blur-[10px]"
      class="max-w-[calc(100%-2rem)] justify-items-center rounded-[max(1.25rem,calc(var(--radius)*2.6))] border border-border p-7 font-[family-name:'Inter_Variable',sans-serif] shadow-xl shadow-black/25 ring-0 duration-180 ease-out sm:max-w-[384px] sm:p-8 motion-safe:data-expanded:zoom-in-96"
      restoreFocus={props.previous}
      onDismiss={() => undefined}
      onEscapeKeyDown={(event) => event.preventDefault()}
    >
      <Button
        type="button"
        data-dialog-initial-focus
        class="min-h-[44px] rounded-xl px-6 text-sm"
        onClick={props.reload}
      >
        Reload now
      </Button>
    </DialogSurface>
  );
}

export function createReconnectModal(reload = () => window.location.reload()) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let close: (() => void) | undefined;

  // Register before the app's window-level shortcuts. The modal has one
  // focus target, so only its native keyboard activation needs a default.
  window.addEventListener("keydown", (event) => {
    if (!close) return;
    event.stopImmediatePropagation();
    if (event.key !== "Enter" && event.key !== " ") event.preventDefault();
  }, true);

  return (visible: boolean) => {
    if (!visible) {
      clearTimeout(timer);
      timer = undefined;
      close?.();
      close = undefined;
      return;
    }
    if (timer !== undefined || close) return;
    timer = setTimeout(() => {
      timer = undefined;
      const previous = document.activeElement;
      const root = document.getElementById("root");
      const wasInert = root?.inert ?? false;
      if (root) root.inert = true;
      const dispose = render(
        () => <ReconnectModal previous={previous} reload={reload} />,
        document.createElement("div"),
      );
      close = () => {
        if (root) root.inert = wasInert;
        dispose();
      };
    }, 1000);
  };
}
