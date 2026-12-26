import { cn } from "@/core/utils";
import { FileIcon } from "@/ui/file-icon";
import { Icon } from "@/ui/Icon";
import { MenuScope } from "@/ui/menu-scope";
import { ArrowRight01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
import {
  type Accessor,
  type ComponentProps,
  createUniqueId,
  type Element,
  For,
  Match,
  Show,
  Switch,
  useContext,
} from "solid-js";

type MenuItemProps = {
  onSelect?: () => void;
  title?: string;
  disabled?: boolean;
  keepOpen?: boolean;
  checked?: boolean;
  kind?: "checkbox" | "radio";
  shortcut?: string;
  destructive?: boolean;
  label?: string;
  class?: string;
  inset?: boolean;
  children: Element;
};

const itemStyle =
  "group/menu-item relative flex w-full cursor-default items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs pointer-coarse:py-2 font-medium outline-hidden select-none focus:bg-accent focus:text-accent-foreground not-data-[variant=destructive]:focus:**:text-accent-foreground data-inset:pl-9.5 data-[variant=destructive]:text-destructive data-[variant=destructive]:focus:bg-destructive/10 data-[variant=destructive]:focus:text-destructive dark:data-[variant=destructive]:focus:bg-destructive/20 data-disabled:pointer-events-none data-disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-3.5 data-[variant=destructive]:*:[svg]:text-destructive";

/** Menus opened from the status bar: rows, labels and icons the size of its
 * own text, in a list that scrolls. Goes on the menu and on each submenu. */
export const statusMenuClass =
  "tyller-visible-scrollbar [--menu-content-max-height:20rem] [&_[data-slot^=menu-]]:gap-1.5 [&_[data-slot^=menu-]]:text-[11px] [&_svg]:size-3";

export function MenuItem(props: MenuItemProps) {
  const scope = useContext(MenuScope);
  return (
    // biome-ignore lint/a11y/useAriaPropsSupportedByRole: aria-checked is set only for checkable roles.
    <button
      type="button"
      role={props.kind ? `menuitem${props.kind}` : "menuitem"}
      data-slot={props.kind ? `menu-${props.kind}-item` : "menu-item"}
      data-menu-text={props.label}
      data-disabled={props.disabled ? "" : undefined}
      data-inset={props.inset ? "" : undefined}
      data-variant={props.destructive ? "destructive" : "default"}
      aria-checked={props.kind ? (props.checked ? "true" : "false") : undefined}
      aria-disabled={props.disabled ? "true" : undefined}
      disabled={props.disabled}
      title={props.title}
      tabindex={-1}
      class={cn(itemStyle, props.kind && "pr-8", props.class)}
      onClick={() => {
        if (props.disabled) return;
        if (!props.keepOpen) scope?.close();
        props.onSelect?.();
      }}
    >
      {props.children}
      <Show when={props.kind && props.checked}>
        <span
          aria-hidden="true"
          class="pointer-events-none absolute right-2 flex items-center justify-center"
        >
          <Icon icon={Tick02Icon} strokeWidth={2} />
        </span>
      </Show>
      <Show when={props.shortcut}>
        <span
          aria-hidden="true"
          class="ml-auto shrink-0 text-xs tracking-widest whitespace-nowrap text-muted-foreground group-focus/menu-item:text-accent-foreground"
        >
          {props.shortcut}
        </span>
      </Show>
    </button>
  );
}

export function MenuLabel(props: {
  children: Element;
  class?: string;
  inset?: boolean;
}) {
  return (
    <div
      data-slot="menu-label"
      data-inset={props.inset ? "" : undefined}
      class={cn(
        "px-2.5 py-1.5 text-xs text-muted-foreground data-inset:pl-9.5",
        props.class,
      )}
    >
      {props.children}
    </div>
  );
}

export function MenuSeparator(props: { class?: string }) {
  return (
    <hr
      data-slot="menu-separator"
      class={cn("-mx-1.5 my-1.5 h-px border-0 bg-border/50 pointer-coarse:my-1", props.class)}
    />
  );
}

function MenuSubmenu(props: {
  label: string;
  content?: () => Element;
  children: Element;
  icon?: ComponentProps<typeof Icon>["icon"];
  shortcut?: string;
  disabled?: boolean;
  select?: () => void;
  class?: string;
  submenuClass?: string;
}) {
  const scope = useContext(MenuScope);
  const id = createUniqueId();
  let trigger!: HTMLButtonElement;
  const submenu = {
    get trigger() {
      return trigger;
    },
    id,
    children: () => props.children,
    get class() {
      return props.submenuClass;
    },
  };
  const open = () => scope?.submenu() === submenu;
  return (
    <button
      id={`${id}-trigger`}
      type="button"
      role="menuitem"
      data-slot="menu-sub-trigger"
      data-menu-text={props.label}
      data-disabled={props.disabled ? "" : undefined}
      data-open={open() ? "" : undefined}
      aria-haspopup="menu"
      aria-expanded={open() ? "true" : "false"}
      aria-controls={open() ? id : undefined}
      tabindex={-1}
      disabled={props.disabled}
      class={cn(
        itemStyle,
        "data-open:bg-accent data-open:text-accent-foreground",
        props.class,
      )}
      onClick={() => {
        if (props.select && !props.disabled) {
          props.select();
          scope?.close();
          return;
        }
        scope?.openSubmenu(submenu, true);
      }}
      ref={(el) => {
        trigger = el;
        el.addEventListener(
          "keydown",
          (event) => {
            if (props.disabled) return;
            const key = (event as KeyboardEvent).key;
            if (
              props.select &&
              (key === "Enter" || key === " ")
            ) {
              event.preventDefault();
              event.stopImmediatePropagation();
              props.select();
              scope?.close();
              return;
            }
            if (key === "ArrowRight") {
              event.preventDefault();
              event.stopImmediatePropagation();
              scope?.openSubmenu(submenu, true);
            }
          },
          true,
        );
      }}
      onPointerMove={(event) => {
        if (event.pointerType !== "touch" && !props.disabled)
          scope?.openSubmenu(submenu, false);
      }}
    >
      <Show when={props.icon}>
        {(icon) => <Icon icon={icon()} strokeWidth={1.75} />}
      </Show>
      <span class="min-w-0 flex-1 truncate text-left">
        {props.content?.() ?? props.label}
      </span>
      <Show when={props.shortcut}>
        <span
          aria-hidden="true"
          class="ml-auto shrink-0 text-xs tracking-widest whitespace-nowrap text-muted-foreground"
        >
          {props.shortcut}
        </span>
      </Show>
      <Icon
        icon={ArrowRight01Icon}
        strokeWidth={2}
        class={props.shortcut ? undefined : "ml-auto"}
      />
    </button>
  );
}

export type MenuAction = {
  label: string;
  /** Shown in place of `label` on an item with a submenu. */
  content?: () => Element;
  title?: string;
  id?: string;
  detail?: string;
  file?: string;
  checked?: boolean;
  keepOpen?: boolean;
  select?: () => void;
  disabled?: boolean;
  icon?: ComponentProps<typeof Icon>["icon"];
  endIcon?: ComponentProps<typeof Icon>["icon"];
  kind?: "separator" | "label" | "checkbox" | "radio";
  shortcut?: string;
  destructive?: boolean;
  submenu?: readonly MenuAction[];
  class?: string;
  submenuClass?: string;
};

export function MenuActions(props: {
  actions: Accessor<readonly MenuAction[]>;
  itemClass?: string;
}) {
  return (
    <For each={props.actions()} keyed={(action) => action.id ?? action.label}>
      {(action) => (
        <Switch
          fallback={
            <MenuItem
              class={cn(props.itemClass, action().class)}
              label={action().label}
              title={action().title}
              onSelect={action().select}
              disabled={action().disabled}
              kind={
                action().kind === "checkbox"
                  ? "checkbox"
                  : action().kind === "radio" || action().checked !== undefined
                    ? "radio"
                    : undefined
              }
              checked={action().checked}
              keepOpen={action().keepOpen}
              shortcut={action().shortcut}
              destructive={action().destructive}
            >
              <Show when={action().icon}>
                {(icon) => <Icon icon={icon()} strokeWidth={1.75} />}
              </Show>
              <Show when={action().file}>
                {(file) => (
                  <FileIcon
                    name={file()}
                    class="size-3.5 shrink-0 object-contain"
                  />
                )}
              </Show>
              <span class="flex flex-1 flex-col">
                {action().label}
                <Show when={action().detail}>
                  <span class="text-[10px] italic text-muted-foreground">
                    {action().detail}
                  </span>
                </Show>
              </span>
              <Show when={action().endIcon}>
                {(icon) => (
                  <Icon class="ml-auto" icon={icon()} strokeWidth={1.75} />
                )}
              </Show>
            </MenuItem>
          }
        >
          <Match when={action().kind === "separator"}>
            <MenuSeparator class={action().class} />
          </Match>
          <Match when={action().kind === "label"}>
            <MenuLabel class={action().class}>{action().label}</MenuLabel>
          </Match>
          <Match when={action().submenu}>
            <MenuSubmenu
              label={action().label}
              content={action().content}
              icon={action().icon}
              shortcut={action().shortcut}
              disabled={action().disabled}
              select={action().select}
              class={cn(props.itemClass, action().class)}
              submenuClass={action().submenuClass}
            >
              <MenuActions
                actions={() => action().submenu ?? []}
                itemClass={props.itemClass}
              />
            </MenuSubmenu>
          </Match>
        </Switch>
      )}
    </For>
  );
}
