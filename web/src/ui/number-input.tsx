import { cn } from "@/core/utils";
import type { JSX } from "@solidjs/web";
import { omit } from "solid-js";
import { Input } from "./input";

/** Right-aligned digits without the browser's step buttons. */
export const NUMBER_INPUT =
  "text-right tabular-nums [appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none";

export function NumberInput(props: Omit<JSX.IntrinsicElements["input"], "type">) {
  return <Input {...omit(props, "class")} type="number" class={cn("w-16", NUMBER_INPUT, props.class)} />;
}
