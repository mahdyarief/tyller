import { FreebuffInstall } from "./FreebuffInstall";
import type {
  ChatAgent_Serialize as Agent,
  ChatChoice_Serialize as Choice,
  ChatReason, ChatReply_Serialize, ChatModel,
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
  kilo: "Kilo uses only the anonymous free route on its public model gateway, without your local profile. Requires private procfs.",
  antigravity: "agy uses its own file login and Google Cloud Code and OAuth only. No shared server or system keyring.",
  commandcode: "CommandCode uses pinned Node, read-only package files, its own login and api.commandcode.ai only.",
  openclaude: "OpenClaude uses pinned Node and read-only package files, the active CLI provider or the default Anthropic login.",
};

export function choiceLabel(agents: Agent[], choice: Choice) {
  if (choice.agentId === "freebuff") return "Freebuff";
  const agent = agents.find((a) => a.id === choice.agentId);
  return `${agent?.label ?? choice.agentId} · ${agent?.models.find((m) => m.id === choice.modelId)?.label ?? choice.modelId ?? "CLI default"}`;
}

export function AgentPicker(props: {
  triggerRef?: (button: HTMLButtonElement) => void;
  agents: Agent[];
  cliSettings?: () => void;
  refresh?: () => void;
  enableTools?: () => void;
  active: Choice;
  next: Choice | null;
  busy: boolean;
  disabled: boolean;
  select: (choice: Choice) => void;
  discover: (id: string) => Promise<ChatReply_Serialize>;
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
      : a.id === "freebuff" && a.reason === "disabled" ? "Space tools off · Enable"
      : a.id === "freebuff" && a.reason === "agentDisabled" ? "Disabled · Open CLI Agents"
      : a.id === "freebuff" && a.reason === "launcherUnavailable" ? "Not installed · Open CLI Agents"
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

  async function load(agentId: string) {
    const token = ++sequence;
    const descriptor = props.agents.find((a) => a.id === agentId);
    const saved = [props.next, props.active].find((c) => c?.agentId === agentId);
    setDraft(saved ?? { agentId, modelId: null });
    setCatalog(descriptor?.models ?? []);
    setUnavailable(false);
    if (agentId === "freebuff") {
      setLoading(false);
      return;
    }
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
  const missingFreeModel = () => draft().agentId === "kilo" && !loading() && !catalog().length;
  const models = () => {
    if (missingFreeModel()) return [];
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
      side={props.active.agentId === "freebuff" ? "bottom" : "top"}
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
            {props.next ? "Next · " : ""}{selected()?.label ?? current().agentId}{current().agentId === "freebuff" ? "" : " ·"}
          </span>
          <span aria-hidden="true" class="truncate text-koma-dim">
            {current().agentId === "freebuff" ? "" : selected()?.models.find(m => m.id === current().modelId)?.label ?? current().modelId ?? "CLI default"}
          </span>
          <Icon aria-hidden="true" icon={ArrowUp01Icon} size={12} />
        </Button>
      )}
    >
      {(close) => (
        <>
          <strong class="px-2.5 pt-1">Agent and model</strong>
          <p class="px-2.5 text-koma-dim">Applies to your next message. Current work continues.</p>
          <ChoiceList label="Agent" value={draft().agentId} options={options()}
            remedy={(id) => {
              if (id !== "freebuff") return;
              const reason = props.agents.find(a => a.id === id)?.reason;
              const fix = reason === "disabled" ? props.enableTools : props.cliSettings;
              if (fix) return () => { close(); fix(); };
            }}
            change={(id) => void load(id)} />
          <Show when={props.agents.some(a => a.id === "freebuff" && a.reason === "launcherUnavailable") && props.refresh}>
            {refresh => <FreebuffInstall refresh={refresh()} />}
          </Show>
          <Show when={agent()?.available && draft().agentId === "opencode"}>
            <p class="px-2.5 text-koma-dim">Uses OpenCode’s public models without your local profile.</p>
          </Show>
          <Show when={agent()?.available && sandbox[draft().agentId]}>
            {(note) => <p class="px-2.5 text-koma-dim">{note()}</p>}
          </Show>
          <Show when={draft().agentId !== "freebuff"} fallback={<p class="px-2.5">Choose the model inside Freebuff. Start the terminal yourself.</p>}>
          <div class="border-t border-border">
            <ChoiceList label="Model" disabled={loading() || !agent()?.available}
              value={draft().modelId ?? ""} options={models()}
              change={(id) => setDraft({ ...draft(), modelId: id || null })} />
          </div>
          <Show when={loading()}><p role="status">Loading models…</p></Show>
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
          </Show>
          <div class="flex flex-wrap justify-end gap-2">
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
              {draft().agentId === "freebuff" ? "Use Freebuff" : switching() && !props.busy
                ? "Review context"
                : "Use for next message"}
            </Button>
          </div>
        </>
      )}
    </Popover>
  );
}
