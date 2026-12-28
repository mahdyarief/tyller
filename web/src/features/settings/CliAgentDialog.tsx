import { commands } from "@/core/commands";
import { AGENT_ICON_KEYS, AGENT_INTEGRATIONS, type AgentIntegration, type AgentProfile, isAgentOption, MANUAL_BRIEF, validateAgentLabel, validateAgentLaunchCommand } from "@/features/agents";
import {
  AUTO_BRIEF,
  namesFreebuff,
  startsFreebuff,
} from "@/features/agents/lib/profiles";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import { Input } from "@/ui/input";
import { Select } from "@/ui/select";
import { Add01Icon, Delete02Icon } from "@hugeicons/core-free-icons";
import { createSignal, createUniqueId, For, onSettled, Show } from "solid-js";
import { DIALOG_ACTIONS, Field, FieldLabel } from "./SettingsForm";
import { FREEBUFF_NOTE, BRIEFS, BRIEF_HELP, AUTOMATIC_NOTE, NO_INTEGRATION, workspaceName } from "./cliAgentOptions";
import type { BriefChoice } from "./cliAgentOptions";
import { PermissionFields, launchPreview } from "./PermissionFields";
import { IconButton } from "./CliAgentRow";

export function AgentDialog(props: {
  agent: AgentProfile;
  isNew: boolean;
  onClose: () => void;
  onSave: (agent: AgentProfile) => void;
}) {
  const [draft, setDraft] = createSignal<AgentProfile>(props.agent);
  const preview = launchPreview(draft);
  const label = () => validateAgentLabel(draft().label);
  const command = () => validateAgentLaunchCommand(draft().command);
  const workspaceCommands = () =>
    Object.entries(draft().workspaceCommands).map(
      ([key, value]) => [key, validateAgentLaunchCommand(value)] as const,
    );
  const briefFlag = () => {
    const b = draft().brief;
    return b.kind === "flag" ? b.flag : null;
  };
  const briefOk = () => {
    const flag = briefFlag();
    return flag === null || isAgentOption(flag.trim());
  };
  const modelOk = () => {
    const flag = draft().modelFlag?.trim();
    return !flag || isAgentOption(flag);
  };
  const helpId = createUniqueId();
  const isFreebuff = () => startsFreebuff(draft());
  const briefChoice = (): BriefChoice => {
    const brief = draft().brief;
    if (brief.kind === "manual" && brief.auto === true) return "automatic";
    return brief.kind;
  };
  const changeBrief = (choice: BriefChoice) => {
    if (choice === "automatic") setDraft({ ...draft(), brief: AUTO_BRIEF });
    else if (choice === "manual") setDraft({ ...draft(), brief: MANUAL_BRIEF });
    else if (choice === "argument")
      setDraft({ ...draft(), brief: { kind: "argument" } });
    else
      setDraft({
        ...draft(),
        brief: { kind: "flag", flag: briefFlag() ?? "--prompt" },
      });
  };
  const canSave = () =>
    !preview.error() && label().ok &&
    command().ok &&
    (isFreebuff() || (briefOk() && modelOk())) &&
    workspaceCommands().every(([, c]) => c.ok);
  // A built-in agent keeps its own icon and hooks.
  const fixed = () => draft().builtin;
  const commandError = () => {
    const c = command();
    return draft().command !== "" && !c.ok ? c.error : null;
  };
  return (
    <Dialog
      title={props.isNew ? "Add agent" : `Edit ${props.agent.label || "agent"}`}
      onDismiss={props.onClose}
    >
      <form
        class="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          const l = label();
          const c = command();
          if (!canSave() || !l.ok || !c.ok) return;
          props.onSave({
            ...draft(),
            label: l.label,
            command: c.command,
            brief: isFreebuff()
              ? MANUAL_BRIEF
              : briefFlag() === null
                ? draft().brief
                : { kind: "flag", flag: briefFlag()?.trim() ?? "" },
            modelFlag: isFreebuff() ? null : draft().modelFlag?.trim() || null,
            workspaceCommands: Object.fromEntries(
              workspaceCommands().flatMap(([key, v]) =>
                v.ok ? [[key, v.command]] : [],
              ),
            ),
          });
        }}
      >
        <Show when={!fixed()}>
          <div class="flex flex-col gap-1">
            <FieldLabel>Icon</FieldLabel>
            <div class="flex flex-wrap gap-1 pointer-coarse:gap-3 pointer-coarse:[--hit-width:40px]">
              <For each={AGENT_ICON_KEYS}>
                {(key) => (
                  <button
                    type="button"
                    title={key}
                    aria-pressed={draft().icon === key ? "true" : "false"}
                    onClick={() => setDraft({ ...draft(), icon: key })}
                    class={[
                      "hit-area relative flex size-7 items-center justify-center rounded-md border transition-colors",
                      draft().icon === key
                        ? "border-foreground/40 bg-accent"
                        : "border-border/60 hover:bg-accent/40",
                    ]}
                  >
                    <AgentGlyph agent={key} size={13} />
                  </button>
                )}
              </For>
            </div>
          </div>
        </Show>
        <Field label="Name">
          <Input
            value={draft().label}
            onInput={(e) =>
              setDraft({ ...draft(), label: e.currentTarget.value })
            }
            placeholder="e.g. Aider"
            autofocus
          />
        </Field>
        <div class="flex flex-col gap-1">
          <Field label="Start command">
            <Input
              value={draft().command}
              onInput={(e) =>
                setDraft({ ...draft(), command: e.currentTarget.value })
              }
              placeholder="e.g. aider --model sonnet"
              spellcheck={false}
              autocapitalize="off"
              autocorrect="off"
              aria-invalid={commandError() ? "true" : undefined}
              class="font-mono max-sm:min-h-11 pointer-coarse:min-h-11"
            />
          </Field>
          <span
            class={[
              "text-[11px]",
              commandError() ? "text-destructive" : "text-muted-foreground",
            ]}
          >
            {commandError() ??
              "Typed into a new terminal; aliases and flags work."}
          </span>
          <span class="text-[11px] text-muted-foreground">
            Paired devices with full app access can read commands, so do not put
            passwords or keys in them.
          </span>
        </div>
        <Show
          when={!isFreebuff()}
          fallback={
            <div class="flex flex-col gap-1">
              <FieldLabel>How the task is given</FieldLabel>
              <p class="break-words text-[11px] text-muted-foreground">
                {FREEBUFF_NOTE}
              </p>
              <p class="text-[11px] text-muted-foreground">
                Freebuff has no permission switch.
              </p>
            </div>
          }
        >
          <Field label="Arguments">
            <Input class="font-mono max-sm:min-h-11 pointer-coarse:min-h-11" value={draft().arguments ?? ""}
              placeholder='--model "my model"' spellcheck={false} autocapitalize="off"
              onInput={(e) => setDraft({ ...draft(), arguments: e.currentTarget.value })} />
          </Field>
          <PermissionFields value={draft()} agent={draft()}
            change={(patch) => setDraft({ ...draft(), ...patch })} />
          <Show when={preview.error()}><p role="alert" class="text-xs text-destructive">{preview.error()}</p></Show>
          <Show when={preview.result()}>{(lines) => (
            <div class="grid gap-1 rounded-md border border-border/60 bg-muted/50 p-2 text-[11px] text-muted-foreground">
              <Show when={draft().workspaceCommands.local}>This computer</Show>
              <Show when={lines()[2]}>Set by your arguments</Show>
              {["Agents you open", "Workers"].map((title,i) => (
                <div>{title}<code class="block break-all text-foreground">{lines()[i]}</code></div>
              ))}
            </div>
          )}</Show>
          <div class="flex flex-col gap-1">
            <FieldLabel>How the task is given</FieldLabel>
            <div class="flex flex-wrap items-center gap-1.5">
              <Select<BriefChoice>
                label="How the task is given"
                describedBy={helpId}
                value={briefChoice()}
                options={BRIEFS}
                onChange={changeBrief}
                class="w-full max-w-full sm:w-60"
                itemClass="text-[12px]"
              />
              <Show when={briefFlag() !== null}>
                <Input
                  value={briefFlag() ?? ""}
                  onInput={(e) =>
                    setDraft({
                      ...draft(),
                      brief: { kind: "flag", flag: e.currentTarget.value },
                    })
                  }
                  placeholder="--prompt"
                  spellcheck={false}
                  autocapitalize="off"
                  autocorrect="off"
                  aria-label="Task option"
                  aria-invalid={briefOk() ? undefined : "true"}
                  class="min-w-32 flex-1 font-mono"
                />
              </Show>
            </div>
            <p
              id={helpId}
              class="break-words text-[11px] text-muted-foreground"
            >
              {BRIEF_HELP[briefChoice()]}
            </p>
            <Show when={!briefOk()}>
              <span class="break-words text-[11px] text-destructive">
                Enter one option, such as --prompt.
              </span>
            </Show>
            <Show
              when={Object.values(draft().workspaceCommands).some(
                namesFreebuff,
              )}
            >
              <p class="break-words text-[11px] text-muted-foreground">
                Where a workspace command starts Freebuff: {FREEBUFF_NOTE}
              </p>
            </Show>
            <Show when={!draft().builtin && briefChoice() === "automatic"}>
              <p class="break-words text-[11px] text-amber-600 dark:text-amber-400">
                {AUTOMATIC_NOTE}
              </p>
            </Show>
          </div>
          <div class="flex flex-col gap-1">
            <FieldLabel>Model option</FieldLabel>
            <Input
              value={draft().modelFlag ?? ""}
              onInput={(e) =>
                setDraft({ ...draft(), modelFlag: e.currentTarget.value })
              }
              placeholder="None"
              spellcheck={false}
              autocapitalize="off"
              autocorrect="off"
              aria-label="Model option"
              aria-invalid={modelOk() ? undefined : "true"}
              class="font-mono"
            />
            <span
              class={[
                "text-[11px]",
                modelOk() ? "text-muted-foreground" : "text-destructive",
              ]}
            >
              {modelOk()
                ? "The option that takes a model name, such as --model. Leave empty if the agent has none."
                : "Enter one option, such as --model."}
            </span>
          </div>
        </Show>
        <WorkspaceCommandsField
          value={draft().workspaceCommands}
          fallback={draft().command}
          onChange={(next) => setDraft({ ...draft(), workspaceCommands: next })}
        />
        <Show when={!fixed()}>
          <div class="flex flex-col gap-1">
            <FieldLabel>Integration</FieldLabel>
            <Select<string>
              label="Integration"
              value={draft().integration ?? NO_INTEGRATION}
              options={[
                { value: NO_INTEGRATION, label: "None" },
                ...AGENT_INTEGRATIONS.map((i) => ({
                  value: i.id as string,
                  label: `Works like ${i.label}`,
                })),
              ]}
              onChange={(value) =>
                setDraft({
                  ...draft(),
                  integration:
                    value === NO_INTEGRATION
                      ? null
                      : (value as AgentIntegration),
                })
              }
              class="w-full"
              itemClass="text-[12px]"
            />
            <span class="text-[11px] text-muted-foreground">
              Installs that CLI's hooks, for notifications and tab state. Pick
              it for a wrapper, such as <code class="font-mono">ccr code</code>{" "}
              for Claude Code.
            </span>
          </div>
        </Show>
        <div class={DIALOG_ACTIONS}>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={props.onClose}
          >
            Cancel
          </Button>
          <Button type="submit" size="sm" disabled={!canSave()}>
            {props.isNew ? "Add" : "Save"}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function WorkspaceCommandsField(props: {
  value: Record<string, string>;
  fallback: string;
  onChange: (next: Record<string, string>) => void;
}) {
  const [known, setKnown] = createSignal<string[]>(["local"]);
  onSettled(() => {
    void Promise.all([
      commands
        .wslListDistros()
        .then((d) => d.map((x) => `wsl:${x.name}`))
        .catch(() => [] as string[]),
      commands
        .remoteSshHosts()
        .then((h) => h.map((x) => `ssh:${x}`))
        .catch(() => [] as string[]),
    ]).then(([wsl, ssh]) => setKnown(["local", ...wsl, ...ssh]));
  });
  const free = () => known().filter((key) => !(key in props.value));
  const [pick, setPick] = createSignal("");
  const chosen = () => (free().includes(pick()) ? pick() : (free()[0] ?? ""));
  return (
    <div class="flex flex-col gap-1">
      <FieldLabel>Per-workspace commands</FieldLabel>
      <For each={Object.entries(props.value)}>
        {([key, command]) => (
          <div class="flex items-center gap-1.5">
            <span
              class="w-32 shrink-0 truncate text-[11px] text-muted-foreground"
              title={workspaceName(key)}
            >
              {workspaceName(key)}
            </span>
            <Input
              value={command}
              onInput={(e) =>
                props.onChange({ ...props.value, [key]: e.currentTarget.value })
              }
              spellcheck={false}
              autocapitalize="off"
              autocorrect="off"
              aria-invalid={
                validateAgentLaunchCommand(command).ok ? undefined : "true"
              }
              aria-label={`Command in ${workspaceName(key)}`}
              class="font-mono"
            />
            <IconButton
              label={`Use the start command in ${workspaceName(key)}`}
              icon={Delete02Icon}
              danger
              onClick={() => {
                const next = { ...props.value };
                delete next[key];
                props.onChange(next);
              }}
            />
          </div>
        )}
      </For>
      <Show when={free().length > 0}>
        <div class="flex items-center gap-1.5">
          <Select<string>
            label="Workspace"
            value={chosen()}
            options={free().map((key) => ({
              value: key,
              label: workspaceName(key),
            }))}
            onChange={setPick}
            class="w-48"
            itemClass="text-[11.5px]"
          />
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={!chosen()}
            onClick={() =>
              props.onChange({ ...props.value, [chosen()]: props.fallback })
            }
          >
            <Icon icon={Add01Icon} size={11} strokeWidth={1.75} />
            Add
          </Button>
        </div>
      </Show>
      <span class="text-[11px] text-muted-foreground">
        A different command where the CLI is installed elsewhere, such as a
        server where it lives in <code class="font-mono">~/.local/bin</code>.
        Other workspaces use the start command.
      </span>
    </div>
  );
}
