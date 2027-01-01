import { Disclosure } from "@/ui/disclosure";
import { createSignal, For, Show } from "solid-js";
import { ChatProse } from "./ChatMarkdown";
import type { replySteps } from "./steps";

type Part = ReturnType<typeof replySteps>["parts"][number];

function Step(props: { part: Part }) {
  const text = () => "text" in props.part ? props.part.text : undefined;
  const actions = () => "actions" in props.part ? props.part.actions : [];
  return (
    <li class="min-w-0">
      <Show when={text()} fallback={
        <span class="flex flex-wrap gap-x-1.5">
          <For each={actions()}>
            {(step, index) => <span>
              <Show when={index() > 0}><span aria-hidden="true">› </span></Show>
              {step.label}{step.count > 1 ? ` ×${step.count}` : ""}
            </span>}
          </For>
        </span>
      }>
        {(value) => <div class="text-koma-fg/80"><ChatProse text={value()} /></div>}
      </Show>
    </li>
  );
}

/** What led to the answer, closed until the person opens it. */
export function StepsRow(props: { count: number; parts: Part[]; duration?: string | false }) {
  const [open, setOpen] = createSignal(false);
  const steps = () => {
    if (!props.count) return "Earlier updates";
    return props.count === 1 ? "1 step" : `${props.count} steps`;
  };
  const summary = () => <>
    <span>{steps()}</span>
    <Show when={props.duration}>{(time) => <span> · {time()}</span>}</Show>
  </>;
  return (
    <Disclosure
      class="text-xs text-koma-dim"
      onToggle={(e) => setOpen(e.currentTarget.open)}
      summaryClass="w-fit py-1 pr-2 hover:text-koma-fg focus-visible:ring-inset max-sm:min-h-11"
      summary={summary()}
    >
      <Show when={open()}>
        <ol class="mt-0.5 mb-2 ml-1.5 flex flex-col gap-2 border-l border-koma-border pl-3">
          <For each={props.parts} keyed={false}>{(part) => <Step part={part()} />}</For>
        </ol>
      </Show>
    </Disclosure>
  );
}
