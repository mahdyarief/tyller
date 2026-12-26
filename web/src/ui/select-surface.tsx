import { cn } from "@/core/utils";
import { Icon } from "@/ui/icon";
import { Tick02Icon } from "@hugeicons/core-free-icons";
import * as SelectPrimitive from "@kobalte/core/select";
import type { SelectOption } from "@/ui/select";

export function SelectSurface(props: {
  id: string;
  label: string;
  options: SelectOption<string>[];
  selected: SelectOption<string>;
  itemClass?: string;
  anchor: HTMLButtonElement;
  onClose: () => void;
  onChange: (value: string) => void;
}) {
  return (
    <SelectPrimitive.Root<SelectOption<string>>
      data-slot="select"
      // No box: it would add a gap beside the button in a row.
      class="contents"
      open
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
      getAnchorRect={() => props.anchor.getBoundingClientRect()}
      options={props.options}
      value={props.selected}
      optionValue="value"
      optionTextValue="label"
      optionDisabled={(option) => option.disabled ?? false}
      onChange={(option) => {
        if (option) props.onChange(option.value);
      }}
      allowDuplicateSelectionEvents={false}
      disallowEmptySelection
      modal
      placement="bottom"
      gutter={4}
      sameWidth={false}
      itemComponent={(item) => (
        <SelectPrimitive.Item
          data-slot="select-item"
          item={item.item}
          // The present choice makes no selection event, so it closes the list here.
          // allowDuplicateSelectionEvents would also close it when options refresh.
          onClick={() => {
            if (item.item.key === props.selected.value) props.onClose();
          }}
          onKeyDown={(event) => {
            if (
              ["Enter", " "].includes(event.key) &&
              item.item.key === props.selected.value
            ) {
              event.preventDefault();
              props.onClose();
            }
          }}
          class={cn(
            "relative flex w-full cursor-default items-center gap-2.5 rounded-md py-1.5 pr-8 pl-2.5 text-xs pointer-coarse:py-2 font-medium outline-hidden select-none focus:bg-accent focus:text-accent-foreground data-highlighted:bg-accent data-highlighted:text-accent-foreground data-disabled:pointer-events-none data-disabled:opacity-50",
            item.item.rawValue.separatorBefore &&
              "mt-3 before:pointer-events-none before:absolute before:inset-x-[-6px] before:-top-1.5 before:h-px before:bg-border pointer-coarse:mt-2 pointer-coarse:before:-top-1",
            props.itemClass,
          )}
        >
          <SelectPrimitive.ItemIndicator class="pointer-events-none absolute right-2 flex size-4 items-center justify-center">
            <Icon icon={Tick02Icon} size={14} strokeWidth={2} />
          </SelectPrimitive.ItemIndicator>
          {item.item.rawValue.icon?.()}
          <SelectPrimitive.ItemLabel class="min-w-0 break-words">
            {item.item.rawValue.label}
          </SelectPrimitive.ItemLabel>
        </SelectPrimitive.Item>
      )}
    >
      <SelectPrimitive.Portal>
        <SelectPrimitive.Content
          data-slot="select-content"
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            props.anchor.focus({ preventScroll: true });
          }}
          class="relative z-50 min-w-36 max-w-(--kb-popper-content-available-width) origin-(--kb-select-content-transform-origin) overflow-hidden rounded-lg bg-popover text-popover-foreground shadow-lg ring-1 ring-foreground/5 duration-100 dark:ring-foreground/10 data-expanded:animate-in data-expanded:fade-in-0 data-expanded:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95"
        >
          <SelectPrimitive.Listbox
            id={props.id}
            aria-label={props.label}
            class="max-h-(--kb-popper-content-available-height) overflow-x-hidden overflow-y-auto overscroll-contain p-1.5 outline-none pointer-coarse:p-1"
          />
        </SelectPrimitive.Content>
      </SelectPrimitive.Portal>
    </SelectPrimitive.Root>
  );
}
