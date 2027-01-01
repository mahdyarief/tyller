import { useCoarsePointer } from "@/core/useNarrowViewport";
import { cn } from "@/core/utils";
import { Placement } from "@/ui/popover-styles";
import { TooltipText, tooltipSurface } from "@/ui/tooltip-surface";
import { Content, Portal, Root, Trigger } from "@kobalte/core/tooltip";
import type { Element } from "solid-js";

export function Tooltip(props: {
  label: string;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  side?: "top" | "bottom" | "left" | "right";
  delay?: number;
  class?: string;
  children: (trigger: typeof Trigger) => Element;
}) {
  const coarse = useCoarsePointer();
  return (
    <Root
      open={props.open}
      // A finger has nothing to hover with; a label that a tap opens stays.
      disabled={props.open === undefined && coarse()}
      onOpenChange={props.onOpenChange}
      placement={props.side ?? "top"}
      openDelay={props.delay ?? 0}
      closeDelay={0}
      gutter={6}
    >
      {props.children(Trigger)}
      <Portal>
        <Placement>
          {(placement) => (
            <Content
              data-placement={placement()}
              data-slot="tooltip-content"
              class={cn(tooltipSurface, props.class)}
            >
              <TooltipText text={props.label} />
            </Content>
          )}
        </Placement>
      </Portal>
    </Root>
  );
}
