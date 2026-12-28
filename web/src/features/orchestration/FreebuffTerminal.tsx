import { Button } from "@/ui/button";
import { Show } from "solid-js";
import { newRequestId } from "./approveGroup";
import type { WorkerSession } from "./workerSession";

export function FreebuffTerminal(props: { session: WorkerSession; visible?: boolean; ready?: boolean }) {
  const session = props.session;
  const current = () => session.catalog()?.coordinatorState;
  const running = () => current()?.state === "running";
  const tab = () => running() && current()?.provider === "freebuff" ? current()?.tabId : undefined;
  const enabled = () => props.ready !== false && !session.busy() && !running() &&
    session.catalog()?.canStartFreebuff && session.catalog()?.mcp;
  function start() {
    if (!enabled()) return;
    void session.act({
      kind: "startCoordinator", provider: "freebuff", command: "freebuff", requestId: newRequestId(),
    });
  }
  return (
    <div class="flex min-h-0 flex-1 flex-col gap-1">
      <div class="flex shrink-0 items-center justify-between gap-1">
        <p>Type to Freebuff here. Stay present.</p>
        <Show when={tab() != null && session.props.closeTerminal && current()?.canStop}>
          <Button size="sm" variant="ghost" onClick={() => session.props.closeTerminal?.(tab()!)}>Close terminal</Button>
        </Show>
      </div>
      <Show keyed when={tab()} fallback={
        <div class="m-auto flex flex-col items-center gap-2 text-koma-dim">
          <p>{running() ? "Close the running coordinator terminal first."
            : !session.catalog()?.mcp ? "Turn on Space tools first."
            : "Freebuff gets a read-only copy of Space memory at launch."}</p>
          <Button disabled={!enabled()} onClick={start}>Start Freebuff</Button>
        </div>
      }>
        {(id) => <div class="relative min-h-0 flex-1 overflow-hidden">
          {session.props.terminal?.(id, () => props.visible !== false)}
        </div>}
      </Show>
    </div>
  );
}
