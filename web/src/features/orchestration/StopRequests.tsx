import { Button } from "@/ui/button";
import { For, Show } from "solid-js";
import { agentName } from "./AgentSelect";

export type StopRequest = {
  id: string;
  runId: string;
  tabName: string;
  provider: string;
  why?: string;
};

type Props = {
  requests: StopRequest[];
  disabled: boolean;
  decide: (id: string, allow: boolean) => void;
};

export default function StopRequests(props: Props) {
  return (
    <Show when={props.requests.length}>
      <section aria-label="Pending stop requests" class="space-y-2">
        <For each={props.requests} keyed={(r) => r.id}>
          {(request) => (
            <div class="flex items-center justify-between gap-3 rounded border p-2">
              <span>
                {request().tabName} ({agentName(request().provider)}) · stop requested
                <Show when={request().why}>{(why) => <span class="block text-koma-dim">{why()}</span>}</Show>
              </span>
              <div class="flex gap-1">
                <Button
                  disabled={props.disabled}
                  onClick={() => props.decide(request().id, true)}
                >
                  Confirm stop
                </Button>
                <Button
                  variant="outline"
                  disabled={props.disabled}
                  onClick={() => props.decide(request().id, false)}
                >
                  Deny
                </Button>
              </div>
            </div>
          )}
        </For>
      </section>
    </Show>
  );
}
