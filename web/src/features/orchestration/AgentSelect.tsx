import { agentSettings, enabledAgentProfiles } from "@/features/agents";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Select, type SelectOption } from "@/ui/select";
import { createMemo, Show } from "solid-js";

/** Only the shape: the host decides whether the agent exists. */
export const AGENT_ID_PATTERN = /^[a-z][a-z0-9-]{0,63}$/;

/** The label, also of a custom agent that is off; a removed one has none. */
export const agentName = (id: string) =>
  enabledAgentProfiles(agentSettings()).find((a) => a.id === id)?.label ??
  (id.startsWith("custom-")
    ? (agentSettings().custom.find((a) => a.id === id)?.label ?? "Agent")
    : id);

export function agentNames(ids: string[]) {
  const names = [...new Set(ids.map(agentName))];
  if (names.length <= 1) return names[0] ?? "";
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** Before a start: Tyller never marks the home folder as trusted for an agent. */
export function TrustHint(props: { agents: string[]; asked?: string[] }) {
  const asking = () => [
    ...new Set(props.agents.filter((id) => props.asked?.includes(id))),
  ];
  return (
    <Show when={asking().length > 0}>
      <p class="break-words text-koma-dim">
        This Space includes your home folder, so {agentNames(asking())} will ask in{" "}
        {asking().length > 1 ? "their tabs" : "its tab"} whether to trust it.
      </p>
    </Show>
  );
}

export default function AgentSelect(props: {
  label: string;
  value: string;
  disabled: boolean;
  onChange: (id: string) => void;
}) {
  const options = createMemo(() => {
    const agents = enabledAgentProfiles(agentSettings());
    const list: SelectOption<string>[] = agents.map((agent) => ({
      value: agent.id,
      label: agent.label,
      icon: () => <AgentGlyph agent={agent.icon} size={14} />,
    }));
    if (!agents.some((agent) => agent.id === props.value))
      list.unshift({
        value: props.value,
        label: `${agentName(props.value)}${agents.length > 0 ? " (unavailable)" : ""}`,
      });
    return list;
  });
  return (
    <Select
      label={props.label}
      class="min-w-0 max-w-40"
      value={props.value}
      options={options()}
      disabled={props.disabled}
      onChange={props.onChange}
    />
  );
}
