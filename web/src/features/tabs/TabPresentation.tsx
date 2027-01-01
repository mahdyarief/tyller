import type {
  Activity,
  AgentEntity_Serialize,
  PaneNode_Serialize,
  Tab_Serialize,
} from "@/core/commands";
import { agentIcon, displayAgent } from "@/features/agents/lib/format";
import { sessionStatus } from "@/features/agents/monitor/activity";
import { isCoordinator } from "@/features/orchestration/coordinatorTab";
import { FileIcon } from "@/ui/file-icon";
import { Icon } from "@/ui/icon";
import {
  BotIcon,
  ChatGptIcon,
  CheckmarkCircle01Icon,
  ClaudeIcon,
  Clock01Icon,
  CodeIcon,
  CommandIcon,
  ComputerTerminal02Icon,
  GitCompareIcon,
  Globe02Icon,
  GoogleGeminiIcon,
  Grok02Icon,
  IncognitoIcon,
  Message02Icon,
} from "@hugeicons/core-free-icons";
import { createMemo, Match, Show, Switch } from "solid-js";

export type TabAgents = Readonly<
  Record<string, AgentEntity_Serialize | undefined>
>;

const priority: Record<Activity, number> = {
  idle: 1,
  finished: 2,
  working: 3,
  attention: 4,
};

function containsLeaf(tree: PaneNode_Serialize, leafId: number): boolean {
  return tree.kind === "leaf"
    ? tree.id === leafId
    : tree.children.some((child) => containsLeaf(child, leafId));
}

function tabActivity(
  agents: TabAgents | undefined,
  tab: Extract<Tab_Serialize, { kind: "terminal" }>,
) {
  let state: Activity | null = null;
  let agent: string | null = null;
  let quiet = false;
  for (const entry of Object.values(agents ?? {})) {
    if (!entry?.activity) continue;
    const belongs =
      entry.tabId === tab.id ||
      (entry.tabId === null &&
        entry.leafId !== null &&
        containsLeaf(tab.tree, entry.leafId));
    if (!belongs) continue;
    const name = entry.session?.agent ?? null;
    if (entry.activity === "idle" && !name) continue;
    if (!state || priority[entry.activity] > priority[state]) {
      state = entry.activity;
      agent = name;
      quiet = !!entry.session && sessionStatus(entry.session) === "quiet";
    } else if (entry.activity === state) {
      agent ??= name;
    }
  }
  return { state, agent, quiet };
}

/** The strongest mark of these tabs, for the main tab that holds them. */
export function tabsMark(
  agents: TabAgents | undefined,
  tabs: readonly Tab_Serialize[],
) {
  const states = tabs.map((tab) =>
    tab.kind === "terminal" && !tab.private
      ? tabActivity(agents, tab).state
      : null,
  );
  return (["attention", "finished"] as const).find((state) =>
    states.includes(state),
  );
}

/** Amber: an agent waits for the person. Plain: one has finished. */
export const TabDot = (props: { mark: "attention" | "finished" }) => (
  <span
    role="img"
    aria-label={
      props.mark === "attention" ? "Agent needs attention" : "Agent finished"
    }
    class={[
      "absolute -top-0.5 -right-1 size-1.5 rounded-full",
      props.mark === "attention" ? "bg-amber-500" : "bg-koma-accent",
    ]}
  />
);

export function tabLabel(tab: Tab_Serialize) {
  if (isCoordinator(tab)) return "Coordinator";
  if (tab.kind !== "terminal") return tab.title;
  if (tab.customTitle) return tab.customTitle;
  if (tab.private) return "private";
  if (tab.cwd) return tab.cwd.split(/[\\/]/).filter(Boolean).at(-1) ?? "/";
  return /^[\p{L}\p{N}._+-]+$/u.test(tab.title) ? tab.title : `Tab ${tab.id}`;
}

function brand(name: string | null) {
  const value = name?.toLowerCase() ?? "";
  if (value.includes("claude")) return ClaudeIcon;
  if (value.includes("gemini")) return GoogleGeminiIcon;
  if (value.includes("opencode") || value.includes("kilo")) return CodeIcon;
  if (value.includes("grok")) return Grok02Icon;
  if (value.includes("commandcode")) return CommandIcon;
  if (/codex|gpt|openai/.test(value)) return ChatGptIcon;
  return value ? BotIcon : ComputerTerminal02Icon;
}

export function TabIcon(props: { tab: Tab_Serialize; agents?: TabAgents }) {
  const status = createMemo(
    () =>
      props.tab.kind === "terminal" && !props.tab.private
        ? tabActivity(props.agents, props.tab)
        : undefined,
    {
      equals: (a, b) =>
        a?.state === b?.state && a?.agent === b?.agent && a?.quiet === b?.quiet,
    },
  );
  const icon = () => {
    switch (props.tab.kind) {
      case "preview":
        return isCoordinator(props.tab) ? BotIcon : Globe02Icon;
      case "git-history":
        return Clock01Icon;
      case "terminal":
        if (props.tab.private) return IncognitoIcon;
        if (status()?.state === "attention") return Message02Icon;
        if (status()?.state === "finished") return CheckmarkCircle01Icon;
        return ComputerTerminal02Icon;
      default:
        return GitCompareIcon;
    }
  };
  return (
    <Switch
      fallback={
        <span
          class="inline-flex shrink-0"
          role="img"
          aria-label={
            status()?.state === "attention"
              ? "Agent needs attention"
              : status()?.state === "finished"
                ? "Agent finished"
                : undefined
          }
        >
          <Icon icon={icon()} size={14} strokeWidth={2} class="shrink-0" />
        </span>
      }
    >
      <Match
        when={props.tab.kind === "editor" || props.tab.kind === "markdown"}
      >
        <FileIcon
          name={
            props.tab.kind === "editor" && props.tab.overrideLanguage
              ? `dummy.${props.tab.overrideLanguage}`
              : props.tab.title
          }
          class="size-3.5 shrink-0 object-contain"
        />
      </Match>
      <Match
        when={
          status()?.agent &&
          (status()?.state === "working" || status()?.state === "idle")
        }
      >
        <Show
          when={status()?.quiet}
          fallback={<AgentGlyph agent={status()?.agent ?? ""} size={14} />}
        >
          <span
            class="inline-flex shrink-0 opacity-50"
            role="img"
            aria-label={`${displayAgent(status()?.agent ?? "")} is quiet`}
            title={`${displayAgent(status()?.agent ?? "")} is quiet`}
          >
            <AgentGlyph agent={status()?.agent ?? ""} size={14} />
          </span>
        </Show>
      </Match>
    </Switch>
  );
}

export function AgentGlyph(props: {
  agent: string;
  size: number;
  class?: string;
}) {
  const name = () => agentIcon(props.agent).toLowerCase();
  return (
    <Switch
      fallback={
        <Icon
          icon={brand(name())}
          size={props.size}
          strokeWidth={1.75}
          class={["shrink-0", props.class]}
        />
      }
    >
      <Match when={name() === "pi"}>
        <svg
          aria-hidden="true"
          width={props.size}
          height={props.size}
          viewBox="0 0 800 800"
          class={["shrink-0", props.class]}
        >
          <path
            fill="currentColor"
            fill-rule="evenodd"
            d="M165.29 165.29H517.36V400H400V634.72H282.65V400H165.29ZM282.65 282.65V400H400V282.65Z"
          />
          <path fill="currentColor" d="M517.36 400H634.72V634.72H517.36Z" />
        </svg>
      </Match>
      <Match when={name() === "agy" || name().includes("antigravity")}>
        <svg
          aria-hidden="true"
          width={props.size}
          height={props.size}
          viewBox="0 0 64 64"
          class={["shrink-0", props.class]}
        >
          <path
            fill="currentColor"
            d="M3 58C13 58 16 41 20 28C23 16 26 6 32 6C38 6 41 16 44 28C48 41 51 58 61 58C54 62 48 54 44 48C40 42 36 40 32 40C28 40 24 42 20 48C16 54 10 62 3 58Z"
          />
        </svg>
      </Match>
      <Match when={name().includes("tyller")}>
        <img
          src="/logo.png"
          alt=""
          width={props.size}
          height={props.size}
          class={["shrink-0", props.class]}
        />
      </Match>
    </Switch>
  );
}
