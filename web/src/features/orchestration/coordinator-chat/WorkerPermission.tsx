import type { ChatAccess_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { createEffect, createSignal, Show } from "solid-js";
import { AskFirstRule } from "../ApprovalMode";
import type { WorkerSession } from "../WorkerPanel";
import type { HistoryEntry } from "./history";
import { TaskTracking } from "./TaskTracking";

// Enabling a fresh Space remounts chat at epoch 1. Keep only the outcome of
// the explicit click across that boundary. Never continue from a render.
type Step = "saving" | "failed" | "saved";
const [steps, setSteps] = createSignal(new Map<string, Step>());
function update(key: string, step?: Step) {
  setSteps((old) => {
    const next = new Map(old);
    if (step) next.set(key, step);
    else next.delete(key);
    return next;
  });
}

export function needsSetup(access?: ChatAccess_Serialize) {
  return (
    access &&
    (["allowWorkers", "allowCommands", "askOwner"].includes(
      access.delegation,
    ) ||
      (access.delegation === "notPermitted" &&
        !access.rights.manage &&
        !access.rights.terminalMcp))
  );
}

export function WorkerPermission(props: {
  follow?: boolean;
  session?: WorkerSession;
  spaceId: string;
  epoch: number;
  access: ChatAccess_Serialize;
  latest?: HistoryEntry;
  opened: boolean;
  close: () => void;
  refresh: () => void;
  canRetry: boolean;
  retry: (text: string) => void;
}) {
  const [error, setError] = createSignal("");
  const [dismissed, dismiss] = createSignal<number>();
  const [asking, ask] = createSignal(false);
  const key = () =>
    JSON.stringify([
      props.session?.props.bootId,
      props.spaceId,
      props.epoch || 1,
    ]);
  const step = () => steps().get(key());
  const asked = () =>
    props.latest?.needsWorkers && props.latest.seq !== dismissed();
  const permitted = () =>
    props.access.rights.manage &&
    props.access.rights.approve &&
    (props.access.delegation === "allowCommands" ||
      (props.access.delegation === "allowWorkers" && props.epoch === 0));
  createEffect(step, (value) => {
    if (value === "saved" || value === "failed") props.refresh();
  });
  createEffect(
    () => props.access.delegation,
    (value) => {
      if (value === "available") {
        update(key());
        ask(false);
        props.close();
      }
    },
  );

  async function enable() {
    if (!permitted() || step() === "saving") return;
    const id = key();
    const { spaceId, epoch, session } = props;
    const send = session?.send;
    const bootId = session?.props.bootId;
    let enabled = epoch !== 0;
    setError("");
    update(id, "saving");
    try {
      if (!enabled) {
        const { commands } = await import("@/core/commands");
        if (!permitted()) throw Error();
        await commands.workspaceCommand({
          kind: "setOrchestration",
          spaceId,
          enabled: true,
          expectedRevision: 0,
          activationEpoch: 0,
        });
        enabled = true;
      }
      // Both calls recheck Manage, boot and activation on the host. Save
      // against the fetched revision so a concurrent change wins.
      if (!send || !bootId) throw Error();
      const scope = { spaceId, bootId, activationEpoch: epoch || 1 };
      const { team } = await send({ ...scope, kind: "settings" });
      if (!team) throw Error();
      if (!team.mcp) {
        const result = await send({
          ...scope,
          kind: "saveSettings",
          team: { ...team, mcp: true },
        });
        if (!result.team?.mcp) throw Error();
      }
      update(id, "saved");
    } catch {
      if (!enabled)
        setError(
          "Could not confirm worker permission. Check Space settings and try again.",
        );
      update(id, enabled ? "failed" : undefined);
    }
  }
  function close() {
    ask(false);
    props.close();
    dismiss(props.latest?.seq);
    if (step() !== "saving") update(key());
  }
  return (
    <Show
      when={
        (needsSetup(props.access) && (asked() || asking() || props.opened || step())) ||
        (asked() && props.latest?.user && !props.latest.images?.length && props.access.rights.delegate)
      }
      fallback={
        <TaskTracking access={props.access} session={props.session} spaceId={props.spaceId} epoch={props.epoch}
          latest={props.latest} setup={permitted() ? () => ask(true) : undefined} />
      }
    >
      <section
        aria-label="Worker permission"
        class="rounded-lg border border-koma-border p-3"
      >
        <Show
          when={props.access.rights.delegate}
          fallback={
            <Show
              when={permitted()}
              fallback={
                <p>Ask a Space manager to let the Coordinator start workers.</p>
              }
            >
              <strong>
                Let the Coordinator start workers in{" "}
                {props.session?.props.name || "this Space"}?
              </strong>
              <p>
                Workers are agent terminals that can change files and use your
                paid quota. With Ask first, the following rule applies.{" "}
                <AskFirstRule />
                <Show when={props.follow}> The Coordinator will automatically review worker reports if permitted.</Show>
              </p>
              <Show when={step() === "failed"}>
                <p role="alert">
                  Workers are enabled, but the Coordinator still cannot start
                  them. Try again or ask a Space manager.
                </p>
              </Show>
              <Show when={error()}>
                <p role="alert">{error()}</p>
              </Show>
              <Button
                class="mt-1 max-sm:min-h-11"
                disabled={step() === "saving"}
                onClick={() => void enable()}
              >
                {step() === "saving" ? "Enabling…" : "Allow workers"}
              </Button>
            </Show>
          }
        >
          <p>Workers are enabled. Retry your last request?</p>
          <Show when={!props.canRetry}>
            <p>Finish your draft or pending change first.</p>
          </Show>
          <Button
            disabled={!props.canRetry}
            onClick={() => {
              if (props.canRetry && props.latest?.user) {
                props.retry(props.latest.user);
                close();
              }
            }}
          >
            Retry request
          </Button>
        </Show>
        <Show
          when={
            (permitted() || props.access.rights.delegate) && step() !== "saving"
          }
        >
          <Button variant="ghost" onClick={close}>
            Dismiss
          </Button>
        </Show>
      </section>
    </Show>
  );
}
