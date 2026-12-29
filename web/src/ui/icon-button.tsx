import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { type ComponentProps, omit } from "solid-js";

/** A familiar action without its word. The label is the accessible name and the tooltip. */
export function IconButton(
  props: Omit<ComponentProps<typeof Button>, "title" | "aria-label" | "children"> & {
    label: string;
    icon: ComponentProps<typeof Icon>["icon"];
  },
) {
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon-sm"
      {...omit(props, "label", "icon")}
      aria-label={props.label}
      title={props.label}
    >
      <Icon icon={props.icon} />
    </Button>
  );
}
