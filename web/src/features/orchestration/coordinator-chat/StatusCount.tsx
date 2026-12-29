import { Button } from "@/ui/button";
import type { JSX } from "@solidjs/web";

/** One count on the line under the Space name. It opens its list. */
export function StatusCount(props: {
  /** The full name, when the line shows a shorter one. */
  name?: string;
  id: string;
  open: boolean;
  class?: string;
  toggle: (event: MouseEvent & { currentTarget: HTMLButtonElement }) => void;
  children: JSX.Element;
}) {
  return (
    // The touch area reaches down into the empty gap, away from the buttons above the line.
    <Button size="sm" variant="ghost" aria-label={props.name} aria-haspopup="dialog"
      aria-expanded={props.open ? "true" : "false"} aria-controls={props.open ? props.id : undefined}
      class={`flex h-3.5 min-w-0 border-0 px-0 text-[11px] font-normal after:translate-y-2.5 ${props.class ?? "shrink text-koma-dim"}`}
      onClick={props.toggle}>
      <span class="truncate">{props.children}</span>
    </Button>
  );
}
