import { invoke } from "@tauri-apps/api/core";
import { createSignal, onCleanup, Show } from "solid-js";
import type { ToolRow } from "./tools";

type Diagnostic = {
  agent: string;
  name: string;
  status: "Executable found" | "Missing" | "Unchecked" | "Disabled";
  reason: string;
};

export function createToolStatus() {
  const [missing, setMissing] = createSignal<Diagnostic[]>([]);
  const [checking, setChecking] = createSignal(false);
  let generation = 0;

  function clear() {
    generation++;
    setMissing([]);
    setChecking(false);
  }
  onCleanup(clear);

  async function refresh(spaceId: string) {
    clear();
    const current = generation;
    setChecking(true);
    try {
      const results = await invoke<Diagnostic[]>("mcp_config_diagnostics", {
        spaceId,
      });
      if (generation === current && Array.isArray(results)) {
        setMissing(results.filter((item) => item.status === "Missing"));
      }
    } catch {
      // A failed check gives no evidence that any executable is missing.
    } finally {
      if (generation === current) setChecking(false);
    }
  }

  function warning(row: ToolRow) {
    const matches = missing().filter(
      (item) => item.name === row.name && row.agents.includes(item.agent),
    );
    if (!matches.length) return "";
    const reasons = matches.map((item) => `${item.agent}: ${item.reason}`);
    return [...reasons, "Check the tool in the agent’s CLI."].join("\n");
  }

  return { checking, refresh, clear, warning };
}

export function ToolStatus(props: { warning: string }) {
  return (
    <Show when={props.warning}>
      <span
        class="text-[11px] text-amber-600 dark:text-amber-400"
        title={props.warning}
      >
        not found
        <span class="sr-only">. {props.warning}</span>
      </span>
    </Show>
  );
}
