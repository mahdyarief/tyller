import { Thinking, carry, level } from "./Thinking";
import { LoadingStatus } from "@/ui/loading-status";
import type {
  ChatAgent_Serialize as Agent,
  ChatChoice_Serialize as Choice,
  ChatReason, ChatReply_Serialize, ChatModel_Serialize as ChatModel,
} from "@/core/bindings";
import { installRecovery } from "./installRecovery";
import { Button } from "@/ui/button";
import { Popover } from "@/ui/popover";
import { ChoiceList, ReadyDot } from "./ChoiceList";
import { Icon } from "@/ui/icon";
import { ArrowUp01Icon } from "@hugeicons/core-free-icons";
import { createSignal, createMemo, onCleanup, Show, untrack } from "solid-js";

const reasons: Record<Exclude<ChatReason, "installChanged">, string> = {
  disabled: "Disabled for this Space",
  viewOnly: "View only",
  readOnly: "Read only",
  agentDisabled: "Disabled in Settings",
  loginRequired: "Sign in with the CLI first",
  launcherUnavailable: "Launcher unavailable",
  bridgeUnavailable: "Restart Tyller",
  settingsUnavailable: "Check Settings",
};

const sandbox: Record<string, string> = {
  kilo: "Kilo uses free models on its public model gateway without login. Providers may train on your prompts.",
  antigravity: "agy uses its own file login and Google Cloud Code and OAuth only. No shared server or system keyring.",
  commandcode: "CommandCode uses pinned Node, read-only package files, its own login and api.commandcode.ai only.",
  openclaude: "OpenClaude uses pinned Node and read-only package files, the active CLI provider or the default Anthropic login.",
};

export function choiceLabel(agents: Agent[], choice: Choice) {
  const agent = agents.find((a) => a.id === choice.agentId);
  return `${agent?.label ?? choice.agentId} · ${agent?.models.find((m) => m.id === choice.modelId)?.label ?? choice.modelId ?? "CLI default"}${choice.effort ? " " + level(choice.effort) : ""}`;
}

export function AgentPicker(props: {
  fullAccess?: boolean;
  triggerRef?: (button: HTMLButtonElement) => void;
  agents: Agent[];
  active: Choice;
  next: Choice | null;
  busy: boolean;
  disabled: boolean;
  select: (choice: Choice) => void;
  discover: (id: string, model?: string) => Promise<ChatReply_Serialize>;
}) {
  const current = () => props.next ?? props.active;
  const [draft, setDraft] = createSignal<Choice>(untrack(current));
  const agent = () => props.agents.find((a) => a.id === draft().agentId);
  const label = () =>
    (props.next ? "Next message · " : "") +
    choiceLabel(props.agents, current());
  const selected = () => props.agents.find(a => a.id === current().agentId);
  const options = createMemo(() => props.agents.map(a => ({
    value: a.id, label: a.label,
    reason: a.available ? undefined
      : props.fullAccess && a.reason === "launcherUnavailable" ? "Install the CLI on the host or check its PATH."
      : a.reason === "installChanged" ? `Installation changed. ${installRecovery(a.id)}`
      : a.id === "antigravity" && a.reason === "loginRequired" ? "Requires an agy file login. System keyring unavailable here."
      : sandbox[a.id] && a.reason === "launcherUnavailable" ? "Check the pinned install and Linux x64 sandbox"
      : a.id === "opencode" && a.reason === "launcherUnavailable"
      ? "Requires OpenCode 2.6.7 and a Linux x64 sandbox with private procfs"
      : a.reason ? reasons[a.reason] : "Unavailable",
  })));
  const switching = () => draft().agentId !== props.active.agentId;
  const [catalog, setCatalog] = createSignal<ChatModel[]>([]);
  const [loading, setLoading] = createSignal(false);
  const [unavailable, setUnavailable] = createSignal(false);
  let sequence = 0;
  onCleanup(() => { sequence++; });

  function model(id = draft().modelId, rows = catalog()) {
    return rows.find(m => id ? m.id === id : m.defaultModel);
  }
  async function load(agentId: string, pick?: Choice): Promise<void> {
    const token = ++sequence;
    const descriptor = props.agents.find((a) => a.id === agentId);
    const saved = pick ?? [props.next, props.active].find((c) => c?.agentId === agentId);
    setDraft(saved ?? { agentId, modelId: null });
    setCatalog(descriptor?.models ?? []);
    setUnavailable(false);
    setLoading(!!descriptor?.available);
    if (!descriptor?.available) return;
    try {
      const result = await props.discover(agentId, pick?.modelId ?? undefined);
      if (token !== sequence) return;
      if (result.kind !== "models" || result.engine !== agentId || result.reason)
        throw Error();
      setCatalog(result.models);
      const modelId = saved ? saved.modelId : result.remembered;
      const row = model(modelId, result.models);
      if (modelId && row?.probe && !pick) return load(agentId, { ...saved, agentId, modelId });
      if (row) setDraft({ agentId, modelId, effort: carry(row, saved?.effort) });
      else if (modelId) setUnavailable(true);
    } catch {
      if (token !== sequence) return;
      setCatalog([]);
      setUnavailable(true);
    } finally {
      if (token === sequence) setLoading(false);
    }
  }
  function choose(modelId: string) {
    const row = model(modelId);
    const next = { ...draft(), modelId: modelId || null };
    if (row?.probe) void load(next.agentId, next);
    else setDraft({ ...next, effort: carry(row, next.effort) });
  }
  const missingFreeModel = () => draft().agentId === "kilo" && !loading() && !catalog().length;
  const models = createMemo(() => {
    if (missingFreeModel()) return [];
    const options = [
      { value: "", label: "CLI default" },
      ...catalog().map((m) => ({ value: m.id, label: m.label })),
    ];
    const id = draft().modelId;
    if (id && !options.some((m) => m.value === id))
      options.push({ value: id, label: id });
    return options;
  });
  return (
    <Popover
      label="Agent and model"
      side="top"
      class="w-88 max-w-[calc(100vw-1rem)] gap-1 p-1.5 text-xs"
      initialFocus="button[aria-pressed=true]:enabled"
      onOpen={() => void load(current().agentId)}
      trigger={(trigger) => (
        <Button
          variant="ghost"
          class="min-w-0 max-w-60 bg-koma-panel px-2 max-sm:min-h-11 max-sm:max-w-full"
          ref={button => props.triggerRef?.(button)}
          title={label()}
          aria-expanded={trigger.open() ? "true" : "false"}
          aria-haspopup="dialog"
          aria-controls={trigger.open() ? trigger.id : undefined}
          disabled={props.disabled}
          onClick={trigger.toggle}
        >
          <span class="sr-only">{label()}</span>
          <ReadyDot ready={!!selected()?.available} />
          <span aria-hidden="true" class="truncate">
            {props.next ? "Next · " : ""}{selected()?.label ?? current().agentId}
          </span>
          <span aria-hidden="true" class="truncate text-koma-dim max-sm:hidden">
            · {selected()?.models.find(m => m.id === current().modelId)?.label ?? current().modelId ?? "CLI default"}
            {current().effort && " " + level(current().effort)}
          </span>
          <Icon aria-hidden="true" icon={ArrowUp01Icon} size={12} />
        </Button>
      )}
    >
      {(close) => (
        <>
          <strong class="px-2.5 pt-1 [@media(max-height:480px)]:sr-only">Agent and model</strong>
          <p class="px-2.5 text-koma-dim [@media(max-height:480px)]:sr-only">Applies to your next message. Current work continues.</p>
          <ChoiceList label="Agent" value={draft().agentId} options={options()}
            change={(id) => void load(id)} />
          <Show when={!props.fullAccess && agent()?.available && draft().agentId === "opencode"}>
            <p class="px-2.5 text-koma-dim">Uses OpenCode’s public models without your local profile.</p>
          </Show>
          <Show when={!props.fullAccess && agent()?.available && sandbox[draft().agentId]}>
            {(note) => <p class="px-2.5 text-koma-dim">{note()}</p>}
          </Show>
          <div class="border-t border-border">
            <Show keyed when={draft().agentId}>
              {(_agentId) => (
                <ChoiceList label="Model" disabled={loading() || !agent()?.available}
                  value={draft().modelId ?? ""} options={models()}
                  change={choose} />
              )}
            </Show>
          </div>
          <Show when={!loading() && !!model()?.efforts?.length && model()} keyed>
            {(row) => <Thinking model={row} value={draft().effort}
              change={effort => setDraft({ ...draft(), effort })} />}
          </Show>
          <Show when={loading()}><LoadingStatus label="Loading models…" /></Show>
          <Show when={missingFreeModel()}>
            <p role="status">No anonymous Kilo model available. Refresh models.</p>
          </Show>
          <Show when={unavailable() && !missingFreeModel()}>
            <p role="status">Model unavailable. Choose CLI default or refresh.</p>
          </Show>
          <Show when={!loading() && agent()?.available && (!catalog().length || unavailable())}>
            <Button variant="ghost" onClick={() => void load(draft().agentId)}>
              Refresh models
            </Button>
          </Show>
          <div class="sticky bottom-0 flex shrink-0 flex-wrap justify-end gap-2 bg-popover">
            <Button variant="ghost" onClick={close}>
              Cancel
            </Button>
            <Button
              disabled={props.disabled || loading() || missingFreeModel() || !agent()?.available || (!!draft().modelId && !catalog().some(m => m.id === draft().modelId))}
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
