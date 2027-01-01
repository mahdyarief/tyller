import { cn } from "@/core/utils";
import { omit } from "solid-js";
import { createCheckControl, type NativeCheckProps } from "./check-control";

type Props = NativeCheckProps & {
  checked?: boolean;
  defaultChecked?: boolean;
  onCheckedChange?: (checked: boolean) => void;
  size?: "sm" | "default";
};

export function Switch(props: Props) {
  const rest = omit(
    props,
    "checked",
    "defaultChecked",
    "onCheckedChange",
    "class",
    "ref",
    "size",
  );
  const control = createCheckControl(props);
  const state = () => (control.checked() ? "checked" : "unchecked");
  return (
    <span
      data-slot="switch"
      data-size={props.size ?? "default"}
      data-checked={control.checked() === true ? "" : undefined}
      data-unchecked={control.checked() === true ? undefined : ""}
      data-state={state()}
      data-disabled={props.disabled ? "" : undefined}
      aria-invalid={props["aria-invalid"]}
      class={cn(
        "peer group/switch",
        props.class,
      )}
    >
      <span
        data-slot="switch-thumb"
        aria-hidden="true"
        data-checked={control.checked() === true ? "" : undefined}
        data-unchecked={control.checked() === true ? undefined : ""}
        data-state={state()}
      />
      <input
        {...rest}
        type="checkbox"
        role={props.role ?? "switch"}
        aria-checked={control.checked() === true ? "true" : "false"}
        ref={[props.ref, (element) => control.setInput(element)]}
        onChange={control.change}
      />
    </span>
  );
}
