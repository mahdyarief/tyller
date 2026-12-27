import { useTopic } from "@/core/state";
import type { Settings_Serialize } from "@/core/commands";
import { Button } from "@/ui/button";
import { Select } from "@/ui/select";
import type { JSX } from "@solidjs/web";
import { createEffect, createSignal, For, Show } from "solid-js";
import { errorText } from "./approveGroup";

export function AskFirstRule() {
  const settings = useTopic("settings") as { value?: Settings_Serialize };
  const auto = () => settings.value?.autoApproveWorkerRequests;
  return (
    <span class="break-words">
      {auto() === true
        ? "Eligible workers in clean local worktrees start without asking. To approve each worker, turn off Auto-approve worker requests in Settings."
        : auto() === false
          ? "You approve each worker before it starts."
          : "Check Auto-approve worker requests in Settings. When enabled, eligible workers in clean local worktrees start without asking."}
    </span>
  );
}

const APPROVALS = [
  { value: "ask", label: "Ask permission" },
  { value: "always", label: "Always allow" },
] as const;

export function ApprovalMode(props: {
  compact?: boolean;
  approval?: string;
  canSetApproval?: boolean;
  onChange: (mode: "ask" | "always") => Promise<void>;
}): JSX.Element {
  const [pending, setPending] = createSignal(false);
  const [error, setError] = createSignal("");
  const [optimistic, setOptimistic] = createSignal<"ask" | "always">();
  const value = () =>
    optimistic() ?? (props.approval === "always" ? "always" : "ask");
  createEffect(
    () => props.approval,
    () => {
      setOptimistic(undefined);
    },
  );
  const readOnly = () => props.canSetApproval !== true;
  function change(next: "ask" | "always") {
    if (pending() || readOnly() || next === value()) return;
    const previous = value();
    setError("");
    setOptimistic(next);
    setPending(true);
    void (async () => {
      try {
        await props.onChange(next);
      } catch (e) {
        setOptimistic(previous);
        setError(errorText(e));
      } finally {
        setPending(false);
      }
    })();
  }
  return (
    <Show when={props.approval !== undefined}>
      <div class={props.compact ? "flex min-w-0 flex-col gap-1 border-y border-koma-border py-2" : "flex min-w-0 flex-col gap-1"}>
        <div class="flex min-w-0 items-center gap-2">
          <span class="min-w-0 flex-1">Worker approval</span>
          <Show
            when={props.compact}
            fallback={
              <Select
                label="Worker approval"
                class="min-w-0 max-w-full"
                value={value()}
                options={APPROVALS}
                disabled={readOnly() || pending()}
                onChange={change}
              />
            }
          >
            <div role="group" aria-label="Worker approval" class="flex gap-1">
              <For each={APPROVALS}>
                {(option) => (
                  <Button
                    size="sm"
                    variant={value() === option.value ? "secondary" : "ghost"}
                    class="px-1.5 max-sm:min-h-11"
                    aria-pressed={value() === option.value ? "true" : "false"}
                    disabled={readOnly() || pending()}
                    onClick={() => change(option.value)}
                  >
                    {option.value === "ask" ? "Ask first" : option.label}
                  </Button>
                )}
              </For>
            </div>
          </Show>
        </div>
        <Show when={value() === "ask"}>
          <p class="text-koma-dim"><AskFirstRule /></p>
        </Show>
        <Show when={value() === "always"}>
          <p class="break-words text-koma-dim">
            {props.compact
              ? "No prompt. Up to 4 workers at your cost."
              : "Workers start without asking, at most 4 at once, at your cost."}
          </p>
        </Show>
        <Show when={error()}>
          <p role="alert" class="select-text break-words text-destructive">
            {error()}
          </p>
        </Show>
      </div>
    </Show>
  );
}
