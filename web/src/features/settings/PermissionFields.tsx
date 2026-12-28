import { type AgentPermission, commands } from "@/core/commands";
import { type AgentProfile, agentSettings } from "@/features/agents";
import type { Modes } from "@/features/agents/lib/profiles";
import { Select } from "@/ui/select";
import { createEffect, createSignal, Show } from "solid-js";

const labels = { ask: "Ask", auto: "Auto", full: "Full access" };
const defaults = { interactive: "full", workers: "full" } as const;
const inherited = (key: keyof Modes) => agentSettings()[key] ?? defaults[key];

export function launchPreview(agent: () => AgentProfile, row = false) {
  const [result, setResult] = createSignal<[string, string, boolean]>();
  const [error, setError] = createSignal("");
  let revision = 0;
  createEffect(
    () => {
      const a = agent();
      return [
        a.id,
        (a.workspaceCommands.local ?? a.command).trim(),
        a.arguments?.trim() ?? "",
        "local",
        a.interactive ?? inherited("interactive"),
        a.workers ?? inherited("workers"),
      ] as const;
    },
    (input) => {
      const current = ++revision;
      setError("");
      setResult(undefined);
      if (!input[1] || (row && !input[1].includes("-") && !input[2])) return;
      void commands.agentLaunchPreview(...input).then(
        (value) => {
          if (current === revision) setResult(value);
        },
        (e) => {
          if (current === revision) setError(String(e));
        },
      );
    },
  );
  return { result, error };
}

export function PermissionFields(props: {
  value: Modes;
  agent?: AgentProfile;
  disabled?: boolean;
  change: (patch: Modes) => void;
}) {
  const supports = () =>
    !props.agent || (props.agent.builtin && props.agent.id !== "pi");
  const auto = () =>
    !props.agent ||
    ["codex", "claude", "openclaude", "antigravity"].includes(props.agent.id);
  const field = (key: keyof Modes, label: string) => {
    const mode = () =>
      inherited(key) === "auto" && !auto() ? "ask" : inherited(key);
    return (
      <div class="flex min-w-0 flex-col gap-1">
        <span class="text-xs font-medium">{label}</span>
        <Show
          when={!props.disabled}
          fallback={
            <span class="text-xs text-muted-foreground">{labels[mode()]}</span>
          }
        >
          <Select<AgentPermission | "">
            label={label}
            value={props.value[key] ?? (props.agent ? "" : defaults[key])}
            options={[
              ...(props.agent
                ? [
                    {
                      value: "" as const,
                      label: `Default (${mode() === "full" ? "Full" : labels[mode()]})`,
                    },
                  ]
                : []),
              ...(["ask", "auto", "full"] as const)
                .filter((v) => v !== "auto" || auto())
                .map((value) => ({ value, label: labels[value] })),
            ]}
            onChange={(v) => props.change({ [key]: v || undefined })}
            class="w-full max-sm:min-h-11 max-sm:px-1.5 max-sm:text-[11px] pointer-coarse:min-h-11"
            itemClass="pointer-coarse:min-h-11"
          />
        </Show>
      </div>
    );
  };
  return (
    <Show
      when={supports()}
      fallback={
        <p class="text-xs text-muted-foreground">
          {props.agent?.builtin
            ? "Pi has no permission switch."
            : "Custom agents follow the defaults when their program supports them."}
        </p>
      }
    >
      <div class="grid grid-cols-2 gap-2">
        {field("interactive", "Agents you open")}
        {field("workers", "Workers")}
        <p class="col-span-2 text-[11px] text-muted-foreground">
          <Show when={!props.agent}>
            Ask uses the CLI’s settings. Auto falls back to Ask where
            unsupported.{" "}
          </Show>
          Full access lets agents run commands and change files without asking.
        </p>
      </div>
    </Show>
  );
}
