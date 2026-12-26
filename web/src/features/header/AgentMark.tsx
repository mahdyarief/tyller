import { agentIcon } from "@/features/agents/lib/format";
import { Icon } from "@/ui/icon";
import {
  BotIcon,
  ChatGptIcon,
  ClaudeIcon,
  CodeIcon,
  CommandIcon,
  GoogleGeminiIcon,
  Grok02Icon,
} from "@hugeicons/core-free-icons";
import { Match, Switch } from "solid-js";

function agentGlyph(agent: string) {
  if (agent.includes("claude")) return ClaudeIcon;
  if (agent.includes("gemini")) return GoogleGeminiIcon;
  if (agent.includes("opencode") || agent.includes("kilo")) return CodeIcon;
  if (agent.includes("grok")) return Grok02Icon;
  if (agent.includes("commandcode")) return CommandIcon;
  if (
    agent.includes("codex") ||
    agent.includes("gpt") ||
    agent.includes("openai")
  ) {
    return ChatGptIcon;
  }
  return BotIcon;
}

export function AgentMark(props: { agent: string; size: number }) {
  const name = () => agentIcon(props.agent).toLowerCase();
  const className = "shrink-0 text-muted-foreground";
  return (
    <Switch
      fallback={
        <Icon
          icon={agentGlyph(name())}
          size={props.size}
          strokeWidth={1.75}
          class={className}
        />
      }
    >
      <Match when={name() === "pi"}>
        {/* Pi mark, from github.com/earendil-works/pi-website (MIT). */}
        <svg
          viewBox="0 0 800 800"
          width={props.size}
          height={props.size}
          class={className}
          aria-hidden="true"
        >
          <path
            fill="currentColor"
            fill-rule="evenodd"
            d="M165.29 165.29H517.36V400H400V517.36H282.65V634.72H165.29ZM282.65 282.65V400H400V282.65Z"
          />
          <path fill="currentColor" d="M517.36 400H634.72V634.72H517.36Z" />
        </svg>
      </Match>
    </Switch>
  );
}
