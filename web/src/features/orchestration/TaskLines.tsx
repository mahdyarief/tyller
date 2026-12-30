import { Button } from "@/ui/button";
import { type Element, Show } from "solid-js";
import { ClampedText } from "./ClampedText";

/** The one thing to do on a task. A short label; the full wording is its name. */
export type Step = {
  label: string;
  name?: string;
  why?: string;
  busy?: boolean;
  run: () => void;
};

/** The colour of a reason. */
export const TONES = {
  failed: "text-[color-mix(in_srgb,var(--destructive)_65%,var(--foreground))]",
  attention: "text-amber-900 dark:text-amber-200",
  plain: "text-koma-fg/80",
  dim: "text-koma-dim",
};

/** Meta, one reason and one small action, the same on every task card. Without a reason the action sits beside the meta. */
export function TaskLines(props: {
  meta: Element;
  reason?: string;
  /** What else is to say, under it. */
  more?: string;
  tone?: keyof typeof TONES;
  /** Shows all of the reason instead of its first line. */
  full?: boolean;
  /** Reads a new reason out. */
  live?: boolean;
  step?: Step;
}) {
  return (
    <div class="agents-task-lines">
      <div
        data-task-meta
        class="flex min-w-0 items-center gap-1.5 text-xs text-koma-dim"
      >
        {props.meta}
      </div>
      <Show when={props.reason}>
        {(reason) => (
          <div
            data-task-note
            role={props.live ? "status" : undefined}
            class={`min-w-0 ${TONES[props.tone ?? "plain"]}`}
          >
            <Show
              when={props.full}
              fallback={
                <p class="truncate" title={reason()}>
                  {reason()}
                </p>
              }
            >
              <ClampedText
                class={`text-[13px] leading-5 font-medium ${props.tone === "failed" ? "" : "text-koma-fg"}`}
                text={reason()}
              />
              <Show when={props.more}>
                {(more) => (
                  <p class="whitespace-pre-line text-koma-dim [overflow-wrap:anywhere]">
                    {more()}
                  </p>
                )}
              </Show>
            </Show>
          </div>
        )}
      </Show>
      <Show when={props.step}>
        {(step) => (
          <Button
            data-step
            size="xs"
            variant="ghost"
            class="bg-primary/10 px-2 text-primary hover:bg-primary/20 hover:text-primary dark:hover:bg-primary/20"
            disabled={step().busy}
            aria-label={step().name}
            title={
              [step().name, step().why].filter(Boolean).join(". ") || undefined
            }
            onClick={() => step().run()}
          >
            {step().label}
          </Button>
        )}
      </Show>
    </div>
  );
}
