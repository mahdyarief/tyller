import { Button } from "@/ui/button";
import { Show } from "solid-js";

export function ConnectionStatus(props: { connected: boolean; failed: boolean; retry: () => void }) {
  return (
    <>
      <div aria-live="polite">
        <Show when={props.connected} fallback="Disconnected. Waiting to reconnect…">
          {props.failed ? "Chat unavailable." : "Loading chat…"}
        </Show>
      </div>
      <Show when={props.failed && props.connected}>
        <Button variant="outline" onClick={() => props.retry()}>Retry</Button>
      </Show>
    </>
  );
}
