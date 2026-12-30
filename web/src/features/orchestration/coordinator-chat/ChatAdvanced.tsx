import type {
  ChatAction,
  ChatReply_Serialize,
  ChatSnapshot_Serialize,
  WakeStatus_Serialize,
} from "@/core/bindings";
import { Show } from "solid-js";
import type { TaskItem } from "../workerSessionModel";
import { PolicyPanel } from "./Policy";
import { WakeSettings } from "./Wake";

export function ChatAdvanced(props: {
  snapshot?: ChatSnapshot_Serialize;
  wake?: WakeStatus_Serialize;
  active: boolean;
  manager: boolean;
  busy: boolean;
  canSend: boolean;
  tasks?: readonly TaskItem[];
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
}) {
  const writable = () => props.snapshot && !props.snapshot.readOnly;
  return (
    <>
      <Show
        when={
          props.active &&
          (props.snapshot?.available || props.wake?.enabled) &&
          props.wake
        }
        fallback={
          <p>Connect an available agent to manage advanced settings.</p>
        }
      >
        {(status) => (
          <WakeSettings
            status={status()}
            generation={props.snapshot?.change.generation ?? 0}
            disabled={!writable() || props.busy}
            canAssign={props.canSend && !!props.snapshot?.available}
            tasks={props.tasks}
            request={props.request}
            refresh={props.refresh}
          />
        )}
      </Show>
      <Show
        when={
          props.active &&
          props.manager &&
          writable() &&
          props.snapshot?.available &&
          props.snapshot
        }
      >
        {(current) => (
          <PolicyPanel
            mode="settings"
            snapshot={current()}
            request={props.request}
          />
        )}
      </Show>
    </>
  );
}
