import { commands, type ChatAction, type ChatReply_Serialize, type ChatRequest } from "@/core/bindings";

import { isClear } from "./commands";

// The host journals /clear without allocating a model turn or a recall entry.
export function acceptedTurn(
  action: Extract<ChatAction, { kind: "sendMessage" }>,
  reply: ChatReply_Serialize,
) {
  if (isClear(action.text) && reply.kind === "changed") return;
  if (reply.kind !== "accepted" || reply.request !== action.request) throw Error();
  return reply.turn;
}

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
