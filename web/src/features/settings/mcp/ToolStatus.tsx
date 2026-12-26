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
  const [missing, setMissing] = createSignal<Diagnostic[]>();
  let generation = 0;
  function clear() {
    generation++;
    setMissing([]);
  }
  onCleanup(clear);

  async function refresh(spaceId: string) {
    const current = ++generation;
    setMissing(undefined);
    const items = await invoke<Diagnostic[]>("mcp_config_diagnostics", {
      spaceId,
    }).catch(() => []);
    if (current === generation) setMissing(Array.isArray(items) ? items : []);
  }

  function warning(row: ToolRow) {
    const matches = (missing() ?? []).filter(
      (item) =>
        item.status === "Missing" &&
        item.name === row.name &&
        row.agents.includes(item.agent),
    );
    return matches
      .map((item) => `${item.agent}: ${item.reason} Check CLI.`)
      .join("\n");
  }

  return { checking: () => !missing(), refresh, clear, warning };
}

export function ToolStatus(props: { warning: string }) {
  return (
    <Show when={props.warning}>
      <span class="text-amber-600 dark:text-amber-400" title={props.warning}>
        not found
        <span class="sr-only">{props.warning}</span>
      </span>
    </Show>
  );
}
