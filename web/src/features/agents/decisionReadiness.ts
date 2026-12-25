import { commands } from "@/core/commands";
import { createReadinessQueue } from "@/features/control";
import { createEffect, onCleanup } from "solid-js";
import { connectAgentSettings } from "./lib/agentStore";

export function createAgentDecisionReadiness(available: () => boolean) {
  // Every workspace window runs this at start, so a browser's older agent list
  // reaches the host before the first worker needs it.
  connectAgentSettings();
  const update = createReadinessQueue(commands.agentDecisionsReady);
  let announced = false;

  function publish(ready: boolean) {
    if (ready === announced) return;
    announced = ready;
    void update(ready).catch(console.error);
  }

  createEffect(available, publish);
  onCleanup(() => publish(false));
}
