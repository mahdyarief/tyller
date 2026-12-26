import { Icon } from "@/ui/icon";
import type { ComponentProps, JSX } from "@solidjs/web";

export function PaletteIcon(props: {
  icon: ComponentProps<typeof Icon>["icon"];
  class?: string;
}) {
  return (
    <Icon
      icon={props.icon}
      size={16}
      strokeWidth={1.75}
      class={
        props.class ??
        "text-muted-foreground group-aria-selected/command-item:text-foreground"
      }
    />
  );
}

export function Shortcut(props: { class?: string; children: JSX.Element }) {
  return (
    <span
      class={[
        "ml-auto text-xs text-muted-foreground group-aria-selected/command-item:text-foreground",
        props.class || "tracking-widest",
      ]}
    >
      {props.children}
    </span>
  );
}

export function KeyHint(props: { children: JSX.Element; footer?: boolean }) {
  return (
    <kbd
      class={[
        "rounded bg-muted px-1.5 py-0.5 font-mono",
        props.footer ? "text-[10.5px]" : "text-[11px]",
      ]}
    >
      {props.children}
    </kbd>
  );
}
