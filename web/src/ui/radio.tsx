import type { JSX } from "@solidjs/web";
import { omit } from "solid-js";

export function Radio(props: Omit<JSX.IntrinsicElements["input"], "type">) {
  return (
    <input
      {...omit(props, "class")}
      type="radio"
      data-slot="radio"
      class={props.class}
    />
  );
}
