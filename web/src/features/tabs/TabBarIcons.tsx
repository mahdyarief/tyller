import { Icon } from "@/ui/icon";
import { Folder01Icon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";
import { isPrivate, type MainTab, mainTabAgent } from "./groupStrip";
import { AgentGlyph, type TabAgents, TabDot, TabIcon, tabsMark } from "./TabPresentation";

export function DropIndicator() {
  return (
    <span
      aria-hidden="true"
      class="pointer-events-none z-10 h-5 w-0.5 shrink-0 rounded-full bg-koma-accent"
    />
  );
}

export function MainTabIcon(props: {
  main: MainTab;
  agents?: TabAgents;
}) {
  const tab = () => props.main.tabs[0];
  const mark = () => tabsMark(props.agents, props.main.tabs);
  return (
    <span class="relative inline-flex shrink-0">
      <Show
        when={mainTabAgent(props.main)}
        fallback={
          <Show
            when={isPrivate(tab())}
            fallback={<Icon icon={Folder01Icon} size={14} strokeWidth={2} />}
          >
            <TabIcon tab={tab()} />
          </Show>
        }
      >
        {(agent) => <AgentGlyph agent={agent()} size={14} />}
      </Show>
      <Show when={mark()}>{(state) => <TabDot mark={state()} />}</Show>
    </span>
  );
}
