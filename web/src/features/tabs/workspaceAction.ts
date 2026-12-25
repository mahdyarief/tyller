import { reportError } from "@/app/close";
import { commands, type WorkspaceCommand_Deserialize } from "@/core/commands";

export function workspaceAction(command: WorkspaceCommand_Deserialize) {
  return commands.workspaceCommand(command).catch(reportError);
}
