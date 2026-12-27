import {
  commands,
  type ChatAction,
  type ChatReply_Serialize,
} from "@/core/bindings";

export interface CoordinatorChatProps {
  spaceId: string;
  activationEpoch: number;
}

export function chatRequest(
  scope: CoordinatorChatProps,
  action: ChatAction,
): Promise<ChatReply_Serialize> {
  return commands.coordinatorChat({
    spaceId: scope.spaceId,
    activationEpoch: scope.activationEpoch,
    action,
  });
}

export function CoordinatorChat(props: CoordinatorChatProps) {
  return <p role="status" data-space={props.spaceId}>Coordinator chat is unavailable.</p>;
}
