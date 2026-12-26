import type { TyllerGhosttyTerminal } from "@tyller/ghostty-core/adapted";
import type { GhosttyTerminalConfig } from "@tyller/ghostty-core/protocol";
import { encodePalette } from "./adaptedModelHelpers";

export function applyTerminalConfig(
  terminal: TyllerGhosttyTerminal,
  config: GhosttyTerminalConfig | undefined,
): void {
  if (!config) return;
  if (
    config.fgColor !== undefined ||
    config.bgColor !== undefined ||
    config.cursorColor !== undefined
  ) {
    terminal.setDefaultColors(
      config.fgColor ?? 0xffff_ffff,
      config.bgColor ?? 0xffff_ffff,
      config.cursorColor ?? 0xffff_ffff,
    );
  }
  if (config.palette && config.palette.length > 0) {
    terminal.setPalette(encodePalette(config.palette));
  }
  if (config.cursorStyle !== undefined || config.cursorBlink !== undefined) {
    terminal.setCursorOptions(
      config.cursorStyle ?? "block",
      config.cursorBlink ?? false,
    );
  }
}
