export type { createTerminalFeature } from "./TerminalFeature";
export { terminalDiagnosticsEnabled } from "./terminalDiagnosticsEnabled";

export const loadTerminalFeature = () => import("./TerminalFeature");
export const loadTerminalDiagnostics = () => import("./terminalDiagnostics");
export const loadTerminalBench = () => import("./bench");
