import type { Settings_Serialize } from "@/core/commands";
import defaults from "../../../../../src-tauri/crates/tyller-state/src/settings/tests/fixtures/defaults.json";

/** The settings a host publishes before anything was changed. */
export const hostDefaults = defaults as unknown as Pick<
  Settings_Serialize,
  "cliAgents" | "agentLaunchCommands"
>;
export const hostBuiltins = hostDefaults.cliAgents.builtins;
