import { Button, buttonVariants } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { IconButton } from "@/ui/icon-button";
import { MenuLabel } from "@/ui/menu-items";
import { floatingSurface } from "@/ui/popover-styles";
import {
  ArrowDown01Icon,
  MoreHorizontalIcon,
} from "@hugeicons/core-free-icons";
import * as Menu from "@kobalte/core/dropdown-menu";
import * as Popover from "@kobalte/core/popover";
import { createSignal, Show } from "solid-js";
import type { Shown } from "./boardState";
import SpaceTiles from "./SpaceTiles";

// These surfaces need their own modal focus scope inside the Board dialog.
export function SpaceFilter(props: {
  boards: readonly Shown[];
  filter: string;
  label: string;
  now: number;
  choose: (id: string) => void;
}) {
  const [open, setOpen] = createSignal(false);
  return (
    <Popover.Root
      modal
      placement="bottom-start"
      gutter={4}
      open={open()}
      onOpenChange={setOpen}
    >
      <Popover.Trigger
        as={Button}
        variant="secondary"
        class="board-filter h-auto max-w-full shrink py-1.5 whitespace-normal"
        aria-label={`Filter by Space: ${props.label}`}
      >
        <span class="min-w-0 text-left">{props.label}</span>
        <Icon icon={ArrowDown01Icon} aria-hidden="true" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          aria-label="Filter by Space"
          class={`${floatingSurface} w-72 max-w-[calc(100vw-1rem)] max-h-(--kb-popper-content-available-height) overflow-auto p-1 motion-reduce:animate-none`}
        >
          <SpaceTiles
            boards={props.boards}
            filter={props.filter}
            now={props.now}
            choose={(id) => {
              props.choose(id);
              setOpen(false);
            }}
          />
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

const itemStyle = buttonVariants({
  variant: "ghost",
  class:
    "h-auto w-full justify-start py-2 whitespace-normal [--hit-height:100%] data-highlighted:bg-accent max-md:min-h-8 max-md:py-1 pointer-coarse:min-h-8 pointer-coarse:py-1",
});

export function BoardActions(props: {
  canAdd: boolean;
  idle: boolean;
  manage: (dialog: "transfer" | "cleanup") => void;
}) {
  return (
    <Menu.Root modal placement="bottom-end" gutter={4}>
      <Menu.Trigger
        as={IconButton}
        icon={MoreHorizontalIcon}
        label="More actions"
      />
      <Menu.Portal>
        {/* Let the menu focus the first/last item chosen by the opening key. */}
        <Menu.Content
          onOpenAutoFocus={(event) => event.preventDefault()}
          aria-label="More actions"
          class={`${floatingSurface} min-w-44 max-w-[calc(100vw-1rem)] max-h-(--kb-popper-content-available-height) overflow-auto p-1 motion-reduce:animate-none`}
        >
          <Show when={props.idle}>
            <MenuLabel>Coordinator idle</MenuLabel>
          </Show>
          <Menu.Item
            class={itemStyle}
            onSelect={() => props.manage("transfer")}
          >
            Export or import
          </Menu.Item>
          <Show when={props.canAdd}>
            <Menu.Item
              class={itemStyle}
              onSelect={() => props.manage("cleanup")}
            >
              Clean up
            </Menu.Item>
          </Show>
        </Menu.Content>
      </Menu.Portal>
    </Menu.Root>
  );
}
