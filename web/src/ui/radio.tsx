import { cn } from "@/core/utils";
import type { JSX } from "@solidjs/web";
import { omit } from "solid-js";

export function Radio(props: Omit<JSX.IntrinsicElements["input"], "type">) {
  return (
    <input
      {...omit(props, "class")}
      type="radio"
      class={cn(
        "size-4 shrink-0 appearance-none rounded-full border border-input bg-input/50 align-middle outline-none checked:border-[5px] checked:border-primary checked:bg-background focus-visible:ring-3 focus-visible:ring-ring/30 disabled:cursor-not-allowed disabled:opacity-50 forced-colors:appearance-auto",
        props.class,
      )}
    />
  );
}
