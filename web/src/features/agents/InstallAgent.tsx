import { errorMessage } from "@/core/errorMessage";
import { Button } from "@/ui/button";
import { invoke } from "@tauri-apps/api/core";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { agentSettings } from "./lib/agentStore";
import { checkAgentCommand } from "./lib/commandAvailability";

const LOCAL = { kind: "local" } as const;
const LOOK_MS = 1000;
const program = (command: string) => command.trim().split(/\s+/)[0];

/**
 * Installs a built-in agent that was not found on this computer, in a terminal
 * tab. The host holds the command; the page only names the agent. Shows nothing
 * for an agent without one, or when the person set another program.
 */
export function InstallAgent(props: {
  agent: { id: string; label: string };
  command: string;
  update?: { command: string; target: string };
  onChecked: (found: boolean | null) => void;
}) {
  const install = () => {
    if (props.update) return props.update.command;
    const known = agentSettings().builtins.find((b) => b.id === props.agent.id);
    return known?.install && program(known.command) === program(props.command)
      ? known.install
      : null;
  };
  const [npm, setNpm] = createSignal<boolean | null>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  let shown: string | null = null;
  onCleanup(() => {
    shown = null;
  });

  /** Follows an install, also one started before this was shown, to its end. */
  async function follow(id: string, ran = false) {
    while (shown === id) {
      const running = await invoke("agent_installing", { agent: id }).catch(
        () => false,
      );
      if (shown !== id) return;
      setBusy(running === true);
      if (running !== true) break;
      ran = true;
      await new Promise((done) => setTimeout(done, LOOK_MS));
    }
    if (!ran || shown !== id) return;
    const found = await checkAgentCommand(props.command, LOCAL);
    if (shown === id) props.onChecked(found);
  }

  createEffect(
    () => (install() ? props.agent.id : null),
    (id) => {
      shown = id;
      setBusy(false);
      setError("");
      if (!id) return;
      if (props.update && !props.update.command.startsWith("npm ")) setNpm(true);
      else void checkAgentCommand("npm", LOCAL).then(setNpm);
      void follow(id);
    },
  );

  async function start() {
    const id = props.agent.id;
    setBusy(true);
    setError("");
    try {
      await invoke("agent_install", props.update ? { agent: id, update: true } : { agent: id });
    } catch (reason) {
      if (shown !== id) return;
      setBusy(false);
      setError(errorMessage(reason));
      return;
    }
    await follow(id, true);
  }

  return (
    <Show when={install()}>
      {(command) => (
        <span class="flex min-w-0 flex-wrap items-center gap-1 text-[11px] text-muted-foreground">
          <Show when={npm() !== undefined}>
            <Show when={npm() !== false} fallback="Node.js is needed">
              <Button
                type="button"
                size="xs"
                variant="outline"
                class="max-w-full text-[11px]"
                disabled={busy()}
                title={`Runs in a terminal tab: ${command()}`}
                aria-label={props.update ? `Update ${props.agent.label} to ${props.update.target}` : `Install ${props.agent.label}`}
                onClick={() => void start()}
              >
                <span class="truncate">
                  {props.update
                    ? busy() ? "Updating…" : `Update to ${props.update.target}`
                    : busy() ? "Installing…" : "Install"}
                </span>
              </Button>
            </Show>
          </Show>
          <Show when={error()}>
            <span role="alert" class="text-destructive">
              {error()}
            </span>
          </Show>
        </span>
      )}
    </Show>
  );
}
