import type {
  ChatAgent_Serialize as Agent,
  ChatChoice_Serialize as Choice,
  ChatReason, ChatReply_Serialize, ChatModel,
} from "@/core/bindings";
import { Button } from "@/ui/button";
import { Popover } from "@/ui/popover";
import { Select } from "@/ui/select";
import { createSignal, For, onCleanup, Show } from "solid-js";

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
  triggerRef?: (button: HTMLButtonElement) => void;
  agents: Agent[];
  active: Choice;
  next: Choice | null;
  busy: boolean;
  disabled: boolean;
  select: (choice: Choice) => void;
  discover: (id: string) => Promise<ChatReply_Serialize>;
}) {
  const current = () => props.next ?? props.active;
  const [draft, setDraft] = createSignal<Choice>(current());
  const agent = () => props.agents.find((a) => a.id === draft().agentId);
  const label = () =>
    (props.next ? "Next message · " : "") +
    choiceLabel(props.agents, current());
  const switching = () => draft().agentId !== props.active.agentId;
  const [catalog, setCatalog] = createSignal<ChatModel[]>([]);
  const [loading, setLoading] = createSignal(false);
  const [unavailable, setUnavailable] = createSignal(false);
  let sequence = 0;
  onCleanup(() => { sequence++; });

  async function load(agentId: string) {
    const token = ++sequence;
    const descriptor = props.agents.find((a) => a.id === agentId);
    const saved = [props.next, props.active].find((c) => c?.agentId === agentId);
    setDraft(saved ?? { agentId, modelId: null });
    setCatalog(descriptor?.models ?? []);
    setUnavailable(false);
    setLoading(!!descriptor?.available);
    if (!descriptor?.available) return;
    try {
      const result = await props.discover(agentId);
      if (token !== sequence) return;
      if (result.kind !== "models" || result.engine !== agentId || result.reason)
        throw Error();
      setCatalog(result.models);
      const modelId = saved ? saved.modelId : result.remembered;
      if (modelId && result.models.some((m) => m.id === modelId))
        setDraft({ agentId, modelId });
      else if (modelId) setUnavailable(true);
    } catch {
      if (token !== sequence) return;
      setCatalog([]);
      setUnavailable(true);
    } finally {
      if (token === sequence) setLoading(false);
    }
  }
  const models = () => {
    const options = [
      { value: "", label: "CLI default" },
      ...catalog().map((m) => ({ value: m.id, label: m.label })),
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
      onOpen={() => void load(current().agentId)}
      trigger={(trigger) => (
        <Button
          variant="outline"
          class="max-w-full max-sm:min-h-11"
          ref={button => props.triggerRef?.(button)}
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
            onChange={(agentId) => void load(agentId)}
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
            disabled={loading() || !agent()?.available}
            value={draft().modelId ?? ""}
            options={models()}
            onChange={(id) => setDraft({ ...draft(), modelId: id || null })}
          />
          <Show when={loading()}><p role="status">Loading models…</p></Show>
          <Show when={unavailable()}>
            <p role="status">Model unavailable. Choose CLI default or refresh.</p>
          </Show>
          <Show when={!loading() && agent()?.available && (!catalog().length || unavailable())}>
            <Button variant="ghost" onClick={() => void load(draft().agentId)}>
              Refresh models
            </Button>
          </Show>
          <div class="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" onClick={close}>
              Cancel
            </Button>
            <Button
              disabled={props.disabled || loading() || !agent()?.available || (!!draft().modelId && !catalog().some(m => m.id === draft().modelId))}
              onClick={() => {
                close();
                props.select(draft());
              }}
            >
              {switching() && !props.busy
                ? "Review context"
                : "Use for next message"}
            </Button>
          </div>
        </>
      )}
    </Popover>
  );
}
