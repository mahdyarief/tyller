export { SurfaceBlink } from "./ghostty/gpu/SurfaceBlink";
export { createTerminalVisualSettings } from "./terminalSettings";
export { GhosttySearchController } from "./ghostty/search/GhosttySearchController";
export { default as TerminalAccessibleOutput } from "./TerminalAccessibleOutput";
export type { createTerminalFeature } from "./TerminalFeature";
export { terminalDiagnosticsEnabled } from "./terminalDiagnosticsEnabled";

export const loadTerminalFeature = () => import("./TerminalFeature");
export const loadTerminalDiagnostics = () => import("./terminalDiagnostics");
export const loadTerminalBench = () => import("./bench");
