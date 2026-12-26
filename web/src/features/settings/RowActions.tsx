import { useNarrowViewport } from "@/core/useNarrowViewport";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { type MenuAction, MenuActions } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { MoreHorizontalIcon } from "@hugeicons/core-free-icons";
import { type Element, Show } from "solid-js";

/** The buttons of a row; at phone width they are one "…" menu. */
export function RowActions(props: {
  /** What the row is about, for the menu's name. */
  label: string;
  actions: readonly MenuAction[];
  /** The menu at every width. */
  always?: boolean;
  children?: Element;
}) {
  const narrow = useNarrowViewport();
  return (
    <Show when={props.always || narrow()} fallback={props.children}>
      <DropdownMenu
        label={props.label}
        align="end"
        trigger={(trigger) => (
          <Button
            type="button"
            variant="ghost"
            size="icon"
            class="text-muted-foreground not-last:pointer-coarse:mr-3"
            title="More"
            aria-label={`More for ${props.label}`}
            aria-haspopup="menu"
            aria-expanded={trigger.open() ? "true" : "false"}
            aria-controls={trigger.open() ? trigger.id : undefined}
            id={trigger.triggerId}
            onKeyDown={trigger.onKeyDown}
            onClick={trigger.toggle}
          >
            <Icon icon={MoreHorizontalIcon} size={14} strokeWidth={1.75} />
          </Button>
        )}
      >
        {() => (
          <MenuActions
            actions={() =>
              // A finger that misses "Edit" must not land on "Delete".
              props.actions.flatMap((action): MenuAction[] =>
                action.destructive
                  ? [{ label: "Before delete", kind: "separator" }, action]
                  : [action],
              )
            }
          />
        )}
      </DropdownMenu>
    </Show>
  );
}
