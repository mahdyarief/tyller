import { cn } from "@/core/utils";
import { Icon } from "@/ui/icon";
import { MinusSignIcon, Tick02Icon } from "@hugeicons/core-free-icons";
import { omit, Show } from "solid-js";
import {
  type CheckedState,
  createCheckControl,
  type NativeCheckProps,
} from "./check-control";

type Props = NativeCheckProps & {
  checked?: CheckedState;
  defaultChecked?: CheckedState;
  onCheckedChange?: (checked: boolean) => void;
};

export function Checkbox(props: Props) {
  const rest = omit(
    props,
    "checked",
    "defaultChecked",
    "onCheckedChange",
    "class",
    "ref",
  );
  const control = createCheckControl(props);
  const state = () =>
    control.checked() === "indeterminate"
      ? "indeterminate"
      : control.checked()
        ? "checked"
        : "unchecked";
  return (
    <span
      data-slot="checkbox"
      data-state={state()}
      data-disabled={props.disabled ? "" : undefined}
      aria-invalid={props["aria-invalid"]}
      class={cn(
        "group peer",
        props.class,
      )}
    >
      <Show when={control.checked()}>
        <span
          aria-hidden="true"
          data-slot="checkbox-indicator"
          class="grid place-content-center text-current transition-none [&>svg]:size-3.5"
        >
          <Icon
            icon={Tick02Icon}
            strokeWidth={2}
            class="hidden group-data-[state=checked]:block"
          />
          <Icon
            icon={MinusSignIcon}
            strokeWidth={2.5}
            class="hidden group-data-[state=indeterminate]:block"
          />
        </span>
      </Show>
      <input
        {...rest}
        type="checkbox"
        ref={[props.ref, (element) => control.setInput(element)]}
        onChange={control.change}
      />
    </span>
  );
}
