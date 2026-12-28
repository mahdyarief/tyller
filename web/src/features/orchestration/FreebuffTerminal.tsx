import { Button } from "@/ui/button";
import { createEffect, Show, type Element } from "solid-js";
import { newRequestId } from "./approveGroup";
import type { WorkerSession } from "./workerSession";

export function FreebuffHeader(props: {
  session?: WorkerSession;
  visible: boolean;
  picker: () => Element;
}) {
  const embed = props.session?.props.embedTerminal;
  const state = () => props.session?.catalog()?.coordinatorState;
  const tab = () => state()?.provider === "freebuff" && state()?.state === "running" ? state()?.tabId : undefined;
  function close() {
    const id = tab();
    if (id != null) props.session?.props.closeTerminal?.(id);
  }
  createEffect(() => props.visible ? tab() : undefined, id => {
    if (id != null) return embed?.(id);
  });
  return (
    <div class="flex min-w-0 shrink-0 items-center gap-2 whitespace-nowrap">
      {props.picker()}
      <p class="min-w-0 flex-1 truncate text-koma-dim" title="Type to Freebuff here. Stay present.">
        <span class="sm:hidden">Type here</span>
        <span class="max-sm:hidden">Type to Freebuff here. Stay present.</span>
      </p>
      <Show when={tab() != null && props.session?.props.closeTerminal && state()?.canStop}>
        <Button class="shrink-0" size="sm" variant="ghost" onClick={close}>Close terminal</Button>
      </Show>
    </div>
  );
}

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
