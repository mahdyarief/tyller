import type {
  ChatAgent_Serialize as Agent,
  ChatChoice_Serialize as Choice,
  ChatReason,
} from "@/core/bindings";
import { Button } from "@/ui/button";
import { Popover } from "@/ui/popover";
import { Select } from "@/ui/select";
import { createSignal, For, Show } from "solid-js";

const reasons: Record<ChatReason, string> = {
  disabled: "Disabled for this Space",
  viewOnly: "View only",
  readOnly: "Read only",
  agentDisabled: "Disabled in Settings",
  launcherUnavailable: "Launcher unavailable",
  bridgeUnavailable: "Restart Tyller",
  settingsUnavailable: "Check Settings",
};

export function choiceLabel(agents: Agent[], choice: Choice) {
  const agent = agents.find((a) => a.id === choice.agentId);
  return `${agent?.label ?? choice.agentId} · ${agent?.models.find((m) => m.id === choice.modelId)?.label ?? choice.modelId ?? "CLI default"}`;
}

export function AgentPicker(props: {
  agents: Agent[];
  remembered: ReadonlyMap<Choice["agentId"], Choice>;
  active: Choice;
  next: Choice | null;
  busy: boolean;
  disabled: boolean;
  legacyLabel?: string;
  reviewLater: boolean;
  select: (choice: Choice) => void;
  refresh: () => void;
}) {
  const current = () => props.next ?? props.active;
  const [draft, setDraft] = createSignal<Choice>(current());
  const agent = () => props.agents.find((a) => a.id === draft().agentId);
  const label = () =>
    (props.next ? "Next message · " : "") +
    choiceLabel(props.agents, current());
  const switching = () => draft().agentId !== props.active.agentId;
  const models = () => {
    const options = [
      { value: "", label: "CLI default" },
      ...(agent()?.models ?? []).map((m) => ({ value: m.id, label: m.label })),
    ];
    const id = draft().modelId;
    if (id && !options.some((m) => m.value === id))
      options.push({ value: id, label: id });
    return options;
  };
  return (
    <Popover
      label="Agent and model"
      side="top"
      class="w-88 max-w-[calc(100vw-1rem)] gap-3 text-xs"
      onOpen={() => setDraft(current())}
      trigger={(trigger) => (
        <Button
          variant="outline"
          class="max-w-full max-sm:min-h-11"
          aria-label={props.legacyLabel}
          title={label()}
          aria-expanded={trigger.open() ? "true" : "false"}
          aria-haspopup="dialog"
          aria-controls={trigger.open() ? trigger.id : undefined}
          disabled={props.disabled}
          onClick={trigger.toggle}
        >
          <span class="truncate">{label()}</span>
          <span aria-hidden="true">⌃</span>
        </Button>
      )}
    >
      {(close) => (
        <>
          <strong>Agent and model</strong>
          <p class="text-koma-dim">
            Applies to your next message. Current work continues.
          </p>
          <span>Agent</span>
          <Select
            label="Agent"
            class="w-full max-sm:h-11"
            value={draft().agentId}
            options={props.agents.map((a) => ({
              value: a.id,
              label: a.label,
              disabled: !a.available,
            }))}
            onChange={(agentId) => {
              const saved = [props.next, props.active].find(
                (c) => c?.agentId === agentId,
              );
              const previous = saved ?? props.remembered.get(agentId);
              const models = props.agents.find((a) => a.id === agentId)?.models;
              setDraft({
                agentId,
                modelId:
                  saved || models?.some((m) => m.id === previous?.modelId)
                    ? (previous?.modelId ?? null)
                    : null,
              });
            }}
          />
          <For each={props.agents.filter((a) => !a.available)}>
            {(a) => (
              <p class="text-koma-dim">
                {a.label} · {a.reason ? reasons[a.reason] : "Unavailable"}
              </p>
            )}
          </For>
          <span>Model</span>
          <Select
            label="Model"
            class="w-full max-sm:h-11"
            disabled={!agent()?.available}
            value={draft().modelId ?? ""}
            options={models()}
            onChange={(id) => setDraft({ ...draft(), modelId: id || null })}
          />
          <Show when={!agent()?.models.length}>
            <Button variant="ghost" onClick={props.refresh}>
              Refresh models
            </Button>
          </Show>
          <div class="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" onClick={close}>
              Cancel
            </Button>
            <Button
              disabled={props.disabled || !agent()?.available}
              onClick={() => {
                close();
                props.select(draft());
              }}
            >
              {switching() && !props.busy
                ? "Review context"
                : props.reviewLater
                  ? "Review after this reply"
                  : "Use for next message"}
            </Button>
          </div>
        </>
      )}
    </Popover>
  );
}
