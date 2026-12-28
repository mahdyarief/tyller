import { Icon } from "@/ui/icon";
import { cn } from "@/core/utils";
import { ArrowRight01Icon } from "@hugeicons/core-free-icons";
import type { JSX } from "@solidjs/web";
import { omit, type Element } from "solid-js";

export function Disclosure(props: JSX.IntrinsicElements["details"] & {
  summary: Element;
  summaryClass?: string;
  summaryLabel?: string;
}) {
  return (
    <details {...omit(props, "summary", "summaryClass", "summaryLabel", "children")}>
      <summary
        aria-label={props.summaryLabel}
        class={cn(
          "flex cursor-pointer list-none items-center gap-1.5 rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden [details[open]>&>svg]:rotate-90",
          props.summaryClass,
        )}
      >
        <Icon icon={ArrowRight01Icon} size={13} strokeWidth={2} class="shrink-0 text-muted-foreground" />
        <span class="min-w-0 flex-1">{props.summary}</span>
      </summary>
      {props.children}
    </details>
  );
}
