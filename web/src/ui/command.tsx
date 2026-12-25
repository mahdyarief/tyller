import { cn } from "@/core/utils";
import { Icon } from "@/ui/Icon";
import type { JSX } from "@solidjs/web";
import { SearchIcon } from "@hugeicons/core-free-icons";
import { omit } from "solid-js";

export const commandHeadingClass =
  "px-3 py-2 text-xs font-medium text-muted-foreground";
export const commandItemClass =
  "relative flex w-full cursor-default items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs pointer-coarse:py-2 font-medium outline-hidden select-none [&_svg]:size-3.5 [&_svg]:shrink-0";

/** The search field on top of a list of commands, branches or hosts. */
export function CommandInput(props: JSX.IntrinsicElements["input"]) {
  return (
    <div class="p-1 pb-0">
      <div class="flex h-7 w-full items-center rounded-md border border-transparent bg-input/50 pl-2.5">
        <Icon
          icon={SearchIcon}
          strokeWidth={2}
          class="size-3.5 shrink-0 opacity-50"
        />
        <input
          {...omit(props, "class")}
          class={cn("w-full min-w-0 bg-transparent pl-1.5 text-xs outline-hidden", props.class)}
        />
      </div>
    </div>
  );
}
