export { terminalDiagnosticsEnabled } from "./terminalDiagnosticsEnabled";
export type { createTerminalFeature } from "./TerminalFeature";

export const loadTerminalFeature = () => import("./TerminalFeature");
export const loadTerminalDiagnostics = () => import("./terminalDiagnostics");
export const loadTerminalBench = () => import("./bench");
