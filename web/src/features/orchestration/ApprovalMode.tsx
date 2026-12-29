import type { Settings_Serialize } from "@/core/commands";
import { useTopic } from "@/core/state";
import type { JSX } from "@solidjs/web";
import { createEffect, createSignal, Show } from "solid-js";
import { errorText } from "./approveGroup";
import { SettingSelect } from "./SettingSelect";

export function AskFirstRule(props: { short?: boolean }) {
  const settings = useTopic("settings") as { value?: Settings_Serialize };
  const auto = () => settings.value?.autoApproveWorkerRequests;
  const on = () => props.short
    ? "Auto-approve is on in Settings: eligible workers in clean local worktrees start without asking."
    : "Eligible workers in clean local worktrees start without asking. To approve each worker, turn off Auto-approve worker requests in Settings.";
  return (
    <span class="break-words">
      {auto() === true
        ? on()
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
const CHAT_APPROVALS = [{ value: "ask", label: "Ask first" }, APPROVALS[1]] as const;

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
      <SettingSelect
        label="Worker approval"
        value={value()}
        options={props.compact ? CHAT_APPROVALS : APPROVALS}
        disabled={readOnly() || pending()}
        onChange={change}
        note={<Show when={value() === "always"} fallback={<AskFirstRule short={props.compact} />}>
          {props.compact
            ? "No prompt. Up to 4 workers at your cost."
            : "Workers start without asking, at most 4 at once, at your cost."}
        </Show>}
        error={error()}
      />
    </Show>
  );
}
