import { Button } from "@/ui/button";
import type { JSX } from "@solidjs/web";

/** One count in the Space header. It opens its list. */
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
    <Button size="sm" variant="ghost" aria-label={props.name} aria-haspopup="dialog"
      aria-expanded={props.open ? "true" : "false"} aria-controls={props.open ? props.id : undefined}
      class={`flex h-6 -my-1.25 min-w-0 border-0 px-0 text-[11px] font-normal ${props.class ?? "shrink text-koma-dim"}`}
      onClick={props.toggle}>
      <span class="truncate">{props.children}</span>
    </Button>
  );
}
