import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Show } from "solid-js";

export type RevokeTarget = {
  id: string;
  name: string;
  trigger?: HTMLElement;
};

export function RevokeDeviceDialog(props: {
  target: RevokeTarget | null;
  onDismiss(): void;
  onConfirm(id: string): void;
}) {
  return (
    <Show when={props.target}>
      {(target) => (
        <Dialog
          title={`Revoke ${target().name}?`}
          description={`${target().name} will be disconnected immediately and must pair again to reconnect.`}
          class="break-words"
          showCloseButton={false}
          returnFocus={target().trigger}
          onDismiss={props.onDismiss}
        >
          <div class="flex justify-end gap-2">
            <Button
              variant="outline"
              data-dialog-initial-focus
              onClick={props.onDismiss}
            >
              Cancel
            </Button>
            <Button
              variant="destructive"
              onClick={() => props.onConfirm(target().id)}
            >
              Revoke
            </Button>
          </div>
        </Dialog>
      )}
    </Show>
  );
}
