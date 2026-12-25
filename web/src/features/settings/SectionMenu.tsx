import { Button } from "@/ui/button";
import { Icon } from "@/ui/Icon";
import { MenuActions } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { onSettled } from "solid-js";
import type { SettingsTab } from "./SettingsWindow";

/** The sections of Settings as one menu button, for phone width. */
export function SectionMenu(props: {
  tabs: readonly SettingsTab[];
  active: SettingsTab;
  onSelect: (tab: SettingsTab) => void;
  /** Take the focus, as the overlay does with its tabs. */
  focus: boolean;
}) {
  let button!: HTMLButtonElement;
  onSettled(() => {
    if (props.focus) button.focus();
  });
  return (
    <DropdownMenu
      label="Settings"
      class="[--menu-content-min-width:14rem]"
      trigger={(trigger) => (
        <Button
          ref={button}
          type="button"
          variant="ghost"
          title="Settings sections"
          id={`tab-${props.active.id}`}
          aria-haspopup="menu"
          aria-expanded={trigger.open() ? "true" : "false"}
          aria-controls={trigger.open() ? trigger.id : undefined}
          onKeyDown={trigger.onKeyDown}
          onClick={trigger.toggle}
        >
          <Icon icon={props.active.icon} size={14} strokeWidth={1.75} />
          {props.active.label}
          <Icon icon={ArrowDown01Icon} size={12} strokeWidth={2} />
        </Button>
      )}
    >
      {() => (
        <MenuActions
          actions={() =>
            props.tabs.map((tab) => ({
              label: tab.label,
              icon: tab.icon,
              checked: tab === props.active,
              select: () => props.onSelect(tab),
            }))
          }
        />
      )}
    </DropdownMenu>
  );
}
