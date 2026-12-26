import { Button } from "@/ui/button";
import { DialogSurface } from "@/ui/dialog-surface";
import { render } from "@solidjs/web";

function ReconnectModal(props: { reload: () => void; previous: Element | null }) {
  // The runtime needs the dialog even when the server cannot serve lazy chunks.
  return (
    <DialogSurface
      alert
      title="Reconnecting to Tyller..."
      titleClass="text-center"
      class="max-w-[calc(100%-2rem)] justify-items-center sm:max-w-xs"
      restoreFocus={props.previous}
      onDismiss={() => undefined}
      onEscapeKeyDown={(event) => event.preventDefault()}
    >
      <Button
        type="button"
        data-dialog-initial-focus
        class="min-h-[44px] px-4"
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
