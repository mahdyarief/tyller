import {
  type ChatAction,
  type ChatReply_Serialize,
  type ChatRequest,
  commands,
} from "@/core/bindings";
import { isClear } from "./commands";

// The host journals /clear without allocating a model turn or a recall entry.
export function acceptedTurn(
  action: Extract<ChatAction, { kind: "sendMessage" }>,
  reply: ChatReply_Serialize,
) {
  if (isClear(action.text) && reply.kind === "changed") return;
  if (reply.kind !== "accepted" || reply.request !== action.request)
    throw Error();
  return reply.turn;
}

export function chatRequest(
  scope: Pick<ChatRequest, "spaceId" | "activationEpoch" | "chatId">,
  action: ChatAction,
): Promise<ChatReply_Serialize> {
  return commands.coordinatorChat({
    ...(scope.chatId ? { chatId: scope.chatId } : {}),
    spaceId: scope.spaceId,
    activationEpoch: scope.activationEpoch,
    action,
  });
}

export async function locateMessage(
  scope: Parameters<typeof chatRequest>[0],
  message: { turn: string; seq: number },
) {
  const reply = await chatRequest(scope, {
    kind: "locateMessage",
    turn: message.turn,
    seq: message.seq,
  });
  if (reply.kind !== "located" || !reply.chatId)
    throw Error("Message unavailable");
  return {
    spaceId: scope.spaceId,
    activationEpoch: scope.activationEpoch,
    chatId: reply.chatId,
  };
}
