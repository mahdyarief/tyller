import { invoke } from "@tauri-apps/api/core";
import { reportError } from "./report";
import type { BenchAppApi, BenchConfig, BenchScenario } from "./types";
import { ScenarioRun, pause } from "./scenarioRun";
import { tabsScenario, resizeScenario, splitDragScenario, occlusionScenario, agentsSteadyScenario } from "./layoutScenarios";
import { idleScenario, fsChurnScenario } from "./idleScenarios";
import { inputScenario } from "./inputScenario";

const SCENARIOS: Record<
  BenchScenario["name"],
  (run: ScenarioRun) => Promise<void>
> = {
  tabs: tabsScenario,
  resize: resizeScenario,
  "split-drag": splitDragScenario,
  occlusion: occlusionScenario,
  "agents-steady": agentsSteadyScenario,
  idle: idleScenario,
  "fs-churn": fsChurnScenario,
  input: inputScenario,
};

let started = false;

/** Starts the configured scenario once the application has mounted; no-op without one. */
export async function startBenchDriver(app: BenchAppApi): Promise<void> {
  if (started) return;
  const config = (window as unknown as { __tyllerBenchConfig?: BenchConfig })
    .__tyllerBenchConfig;
  if (!config?.scenario || !config.reportUrl) return;
  started = true;
  const run = new ScenarioRun(config.reportUrl, config.scenario, app);
  try {
    await pause(1500);
    await run.sync("blank", { identifier: config.identifier });
    await SCENARIOS[config.scenario.name](run);
    await run.sync("done");
  } catch (error) {
    console.error("[bench] scenario failed:", error);
    await reportError(config.reportUrl, error);
  } finally {
    await invoke("bench_exit").catch(() => undefined);
  }
}
