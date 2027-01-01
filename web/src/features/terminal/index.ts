export { GhosttySemanticEventRouter } from "./ghostty/core/GhosttySemanticEventRouter";
export { SurfaceBlink } from "./ghostty/gpu/SurfaceBlink";
export { GhosttySearchController } from "./ghostty/search/GhosttySearchController";
export {
  createTerminalActivity,
  type TerminalActivityState,
} from "./lib/terminalActivity";
export { default as TerminalAccessibleOutput } from "./TerminalAccessibleOutput";
export { TerminalActivity } from "./TerminalActivity";
export type { createTerminalFeature } from "./TerminalFeature";
export { terminalDiagnosticsEnabled } from "./terminalDiagnosticsEnabled";
export { createTerminalVisualSettings } from "./terminalSettings";

export const loadTerminalFeature = () => import("./TerminalFeature");
export const loadTerminalDiagnostics = () => import("./terminalDiagnostics");
export const loadTerminalBench = () => import("./bench");
