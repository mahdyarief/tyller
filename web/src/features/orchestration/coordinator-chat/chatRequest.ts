import { commands, type ChatAction, type ChatReply_Serialize, type ChatRequest } from "@/core/bindings";

export function chatRequest(
  scope: Pick<ChatRequest, "spaceId" | "activationEpoch">,
  action: ChatAction,
): Promise<ChatReply_Serialize> {
  return commands.coordinatorChat({
    spaceId: scope.spaceId,
    activationEpoch: scope.activationEpoch,
    action,
  });
}
