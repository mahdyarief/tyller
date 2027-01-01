import {
  type AgentProfile,
  agentSettings,
  canChangeAgents,
  checkAgentCommand,
  connectAgentSettings,
  resolveAgentProfiles,
} from "@/features/agents";
import { AgentRelease, InstallAgent } from "@/features/agents/AgentRelease";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import {
  createMemo,
  createSignal,
  For,
  onCleanup,
  onSettled,
  Show,
} from "solid-js";

/** One row per built-in agent: found on this computer, or the Install button of Settings. */
export function Welcome(props: { onClose: () => void }) {
  connectAgentSettings();
  const agents = createMemo(() =>
    resolveAgentProfiles(agentSettings()).filter((agent) => agent.builtin),
  );
  let list: HTMLUListElement | undefined;
  // The terminal that starts underneath takes the focus: Escape and Enter would go to it.
  const keep = (event: FocusEvent) => {
    const dialog = list?.closest("[role=dialog]");
    if (!dialog || dialog.contains(event.target as Node)) return;
    dialog
      .querySelector<HTMLElement>("[data-dialog-initial-focus]")
      ?.focus({ preventScroll: true });
  };
  document.addEventListener("focusin", keep);
  onCleanup(() => document.removeEventListener("focusin", keep));
  return (
    <Dialog
      title="Agents on this computer"
      description="Tyller starts these in a terminal tab. Install one now, or later in Settings."
      showCloseButton={false}
      // The list scrolls, so Done stays in a small first window.
      class="grid-rows-[auto_minmax(0,1fr)_auto] overflow-hidden"
      onDismiss={props.onClose}
    >
      <ul
        ref={(element) => {
          list = element;
        }}
        class="min-h-0 divide-y divide-border/60 overflow-y-auto rounded-lg border border-border/60 bg-card/60"
        data-welcome
      >
        <For each={agents()}>{(agent) => <Row agent={agent} />}</For>
      </ul>
      <div class="flex justify-end">
        <Button type="button" data-dialog-initial-focus onClick={props.onClose}>
          Done
        </Button>
      </div>
    </Dialog>
  );
}

function Row(props: { agent: AgentProfile }) {
  const [found, setFound] = createSignal<boolean | null>();
  onSettled(() => {
    if (!props.agent.enabled) return;
    void checkAgentCommand(props.agent.command, { kind: "local" }).then(
      setFound,
    );
  });
  return (
    <li class="flex min-h-11 flex-wrap items-center gap-2 px-3 py-2">
      <AgentGlyph agent={props.agent.icon} size={14} class="shrink-0" />
      <span class="min-w-20 flex-1 truncate text-xs font-medium">
        {props.agent.label}
      </span>
      <span class="shrink-0 text-[11px] text-muted-foreground">
        {!props.agent.enabled ? "Off" : found() === undefined
          ? "Checking…"
          : found()
            ? "Found"
            : found() === null
              ? "Not checked"
              : "Not found"}
      </span>
      <Show when={found() && props.agent.enabled}>
        <AgentRelease agent={props.agent} refresh readOnly={!canChangeAgents()} onChecked={setFound} />
      </Show>
      <Show when={found() === false && canChangeAgents()}>
        <InstallAgent
          agent={props.agent}
          command={props.agent.command}
          onChecked={setFound}
        />
      </Show>
    </li>
  );
}
