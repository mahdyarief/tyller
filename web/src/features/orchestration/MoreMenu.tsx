import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { DropdownMenu } from "@/ui/menu-popup";
import { MoreHorizontalIcon } from "@hugeicons/core-free-icons";
import type { Element } from "solid-js";
import { MenuOpenWatcher } from "./TaskStatus";

/** Everything a task card offers besides its one action. */
export function MoreMenu(props: {
  title: string;
  disabled?: boolean;
  onOpenChange?: (open: boolean) => void;
  children: () => Element;
}) {
  return (
    <DropdownMenu
      label={`More: ${props.title}`}
      align="end"
      trigger={({ id, triggerId, open, toggle, onKeyDown }) => (
        <>
          <MenuOpenWatcher
            open={open}
            onChange={(value) => props.onOpenChange?.(value)}
          />
          {/* Above the touch area of the action under it. */}
          <Button
            id={triggerId}
            variant="ghost"
            size="icon-sm"
            class="z-1 max-sm:size-11 pointer-coarse:size-11"
            title={`More: ${props.title}`}
            aria-haspopup="menu"
            aria-expanded={open() ? "true" : "false"}
            aria-controls={open() ? id : undefined}
            aria-label={`More: ${props.title}`}
            data-continue=""
            disabled={props.disabled}
            onClick={toggle}
            onKeyDown={onKeyDown}
          >
            <Icon icon={MoreHorizontalIcon} size={16} strokeWidth={1.5} />
          </Button>
        </>
      )}
    >
      {() => props.children()}
    </DropdownMenu>
  );
}
