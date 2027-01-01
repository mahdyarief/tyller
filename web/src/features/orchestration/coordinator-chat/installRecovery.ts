export function installRecovery(engine: string) {
  const files = engine === "codex" ? "CLI and code-mode helper"
    : engine === "openclaude" || engine === "commandcode" ? "Node and CLI package"
    : "CLI binary";
  return `Restore the verified ${files} on the host, then restart Tyller. The CLI may have updated itself. Full access uses the installed version.`;
}
