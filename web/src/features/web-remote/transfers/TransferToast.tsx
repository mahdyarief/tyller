import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";
import { formatTransfer } from "./format";

export type TransferStatus =
  | "uploading"
  | "copying"
  | "done"
  | "error"
  | "cancelled";

export type TransferState = {
  name: string;
  done: number;
  total: number;
  startedAt: number;
  status: TransferStatus;
  message?: string;
};

/** One transfer's progress: name, bytes, speed, time left, and Cancel. */
export function TransferToast(props: {
  name: string;
  done: number;
  total: number;
  startedAt: number;
  now: number;
  status: TransferStatus;
  message?: string;
  onCancel: () => void;
  onDismiss: () => void;
}) {
  const running = () =>
    props.status === "uploading" || props.status === "copying";
  const percent = () =>
    props.total > 0
      ? Math.min(100, Math.round((props.done / props.total) * 100))
      : 0;
  const detail = () =>
    props.status === "copying"
      ? `${formatTransfer({
          done: props.done,
          total: props.total,
          startedAt: props.startedAt,
          now: props.now,
        })} · Copying to the server…`
      : formatTransfer({
          done: props.done,
          total: props.total,
          startedAt: props.startedAt,
          now: props.now,
        });
  return (
    <div
      role="status"
      aria-live="polite"
      class="pointer-events-auto fixed bottom-3 right-3 z-50 w-72 rounded-md border border-border/70 bg-card/95 p-3 text-[12px] text-foreground shadow-lg"
    >
      <div class="flex items-start justify-between gap-2">
        <div class="min-w-0">
          <div class="truncate font-medium" title={props.name}>
            {props.name}
          </div>
          <div class="text-muted-foreground">
            {props.status === "done"
              ? "Done"
              : props.status === "cancelled"
                ? "Cancelled"
                : props.status === "error"
                  ? "Failed"
                  : detail()}
          </div>
        </div>
        <Show
          when={running()}
          fallback={
            <IconButton label="Close" icon={Cancel01Icon} size="icon-xs" onClick={() => props.onDismiss()} />
          }
        >
          <Button variant="ghost" size="xs" onClick={() => props.onCancel()}>
            Cancel
          </Button>
        </Show>
      </div>
      <Show when={running() || props.status === "error"}>
        <div class="mt-2 h-1 overflow-hidden rounded-full bg-muted">
          <div
            class={[
              "h-full rounded-full transition-[width]",
              props.status === "error" ? "bg-destructive" : "bg-primary",
            ].join(" ")}
            style={{ width: `${percent()}%` }}
          />
        </div>
      </Show>
      <Show when={props.message}>
        <div
          class="mt-1 truncate text-[11px] text-muted-foreground"
          title={props.message}
        >
          {props.message}
        </div>
      </Show>
    </div>
  );
}
