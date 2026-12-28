import { createSignal, onCleanup, Show } from "solid-js";
import { Skeleton } from "./skeleton";
import { Spinner } from "./spinner";

export function LoadingStatus(props: {
  label: string;
  shape?: "list" | "document" | "sheet";
}) {
  const [visible, show] = createSignal(false);
  const timer = setTimeout(() => show(true), 200);
  onCleanup(() => clearTimeout(timer));
  return (
    <div role="status" class="text-xs text-muted-foreground">
      <span class={!visible() || props.shape ? "sr-only" : "flex items-center gap-2"}>
        <Show when={visible() && !props.shape}><Spinner aria-hidden="true" role="presentation" /></Show>
        {props.label}
      </span>
      <Show when={visible() && props.shape}>
        <div aria-hidden="true" class="grid gap-2 p-2">
          <Skeleton class={props.shape === "document" ? "h-4 w-1/3" : "h-5"} />
          <Skeleton class="h-3" />
          <Skeleton class={props.shape === "sheet" ? "h-3" : "h-3 w-4/5"} />
        </div>
      </Show>
    </div>
  );
}
