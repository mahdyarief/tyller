import type { ChatModel_Serialize as ChatModel } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Slider } from "@/ui/slider";

export function level(value?: string) {
  return value ? value[0].toUpperCase() + value.slice(1) : "Default";
}

export function carry(model?: ChatModel, value?: string) {
  return value && model?.efforts?.includes(value) ? value : value ? model?.defaultEffort : undefined;
}

export function Thinking(props: {
  model: ChatModel;
  value?: string;
  change: (value?: string) => void;
}) {
  const values = () => props.model.efforts ?? [];
  const index = () => Math.max(0, values().indexOf(props.value ?? props.model.defaultEffort ?? ""));
  return (
    <div class="flex min-w-0 items-center gap-2 border-t border-border pl-2.5">
      <span class="w-16 truncate">{level(props.value)}</span>
      <Slider compact label="Thinking level" min={0} max={values().length - 1}
        step={1} revision={0} value={index()}
        formatValue={() => level(props.value)}
        onValueChange={async (i) => {
          props.change(values()[i]);
          return 0;
        }} />
      <Button variant="ghost" class="max-sm:min-h-11" disabled={!props.value}
        aria-label="Reset thinking to Default" onClick={() => props.change()}>
        Default
      </Button>
    </div>
  );
}
