import { Icon } from "@/ui/icon";
import { ArrowExpand01Icon, ArrowShrink01Icon } from "@hugeicons/core-free-icons";
import type { JSX } from "@solidjs/web";

export function MaximizeButton(props: {
  maximized: boolean;
  class?: JSX.ClassValue;
  onClick(): void;
}) {
  const name = () => (props.maximized ? "Restore panes" : "Maximize pane");
  return (
    <button
      type="button"
      aria-label={name()}
      title={name()}
      class={[
        "grid size-6 shrink-0 place-items-center rounded-md text-koma-dim outline-none transition-colors hover:bg-koma-hover hover:text-koma-fg focus-visible:ring-2 focus-visible:ring-koma-accent/60",
        props.class,
      ]}
      onClick={() => props.onClick()}
    >
      <Icon
        icon={props.maximized ? ArrowShrink01Icon : ArrowExpand01Icon}
        size={13}
        strokeWidth={1.75}
      />
    </button>
  );
}
