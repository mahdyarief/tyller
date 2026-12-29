import type { LookOffer, WakeStatus_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import { Popover } from "@/ui/popover";
import { Switch } from "@/ui/switch";
import { Textarea } from "@/ui/textarea";
import { Settings01Icon } from "@hugeicons/core-free-icons";
import { createEffect, createSignal, type Element, For, onSettled, Show } from "solid-js";
import { QUIET_ROW } from "../RulesRow";

export type Controls = (part: "access" | "menu" | "rules" | "advanced") => Element;

export type LookEdit =
  | { kind: "set"; enabled: boolean; focus: string }
  | { kind: "now" }
  | { kind: "dismiss"; task: number; revision: number };

export type LookControls = {
  wake?: WakeStatus_Serialize;
  tasks?: () => readonly { id: number; revision: number }[] | undefined;
  request: (action: { kind: "look"; edit: LookEdit }) => Promise<unknown>;
  refresh: () => void;
  edit: (text: string) => void;
  openTasks?: () => void;
};

const when = (seconds: number) =>
  new Date(seconds * 1000).toLocaleString(undefined, { weekday: "short", hour: "2-digit", minute: "2-digit" });

// A task that changed or closed since the look makes its suggestion stale.
function currentOffers(look?: LookControls) {
  const tasks = look?.tasks?.();
  return look?.wake?.look?.offers.filter(
    (offer) => !tasks || tasks.some((t) => t.id === offer.task && t.revision === offer.revision),
  ) ?? [];
}

export function LookSettings(props: LookControls & { close: () => void }) {
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const [focus, setFocus] = createSignal<string>();
  const wake = () => props.wake;
  const look = () => wake()?.look;
  const text = () => focus() ?? look()?.focus ?? "";
  const locked = () => busy() || !wake()?.canManage;
  const result = () => {
    const last = look()?.last;
    if (look()?.running) return "Looking…";
    return last ? `${when(last.at)} · ${last.text}` : "Never";
  };
  const left = (limit = 0, used = 0) => Math.max(0, limit - used);
  async function submit(edit: LookEdit) {
    if (busy()) return;
    setFailed(false);
    setBusy(true);
    try {
      await props.request({ kind: "look", edit });
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
      props.refresh();
    }
  }
  function draft(offer: LookOffer) {
    const { edit } = props;
    props.close();
    // The dialog gives up focus as it closes. Move to the message box after that.
    setTimeout(() => edit(offer.request));
  }
  onSettled(() => props.refresh());
  // A look adds nothing to the chat, so no change event announces its end.
  createEffect(
    () => look()?.running,
    (running) => {
      if (!running) return;
      const timer = setInterval(() => props.refresh(), 3000);
      return () => clearInterval(timer);
    },
  );
  return (
    <div class="grid min-w-0 gap-3 text-xs">
      <For each={currentOffers(props)} keyed={(offer) => offer.task}>
        {(offer) => (
          <section
            aria-label={offer().title}
            class="grid min-w-0 gap-1 rounded border border-koma-border p-2.5 [overflow-wrap:anywhere]"
          >
            <strong class="font-medium">{offer().title}</strong>
            <p class="text-koma-dim">{offer().why}</p>
            <p class="whitespace-pre-wrap">{offer().request}</p>
            <div class="flex flex-wrap gap-2 pt-1">
              <Button size="sm" onClick={() => draft(offer())}>
                Edit as draft
              </Button>
              <Button
                size="sm"
                variant="outline"
                disabled={!props.openTasks}
                onClick={() => {
                  props.close();
                  props.openTasks?.();
                }}
              >
                Task #{offer().task}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={locked()}
                onClick={() => void submit({ kind: "dismiss", task: offer().task, revision: offer().revision })}
              >
                Dismiss
              </Button>
            </div>
          </section>
        )}
      </For>
      <label class="flex items-center gap-2">
        <Switch
          size="sm"
          checked={!!look()?.enabled}
          disabled={locked() || (!look()?.available && !look()?.enabled)}
          onCheckedChange={(enabled) => void submit({ kind: "set", enabled, focus: text() })}
        />
        Look at open tasks on weekdays at 09:00
      </label>
      <p class="text-koma-dim">
        Each look uses one model turn, by hand or on schedule, even when it finds nothing. It only suggests. Nothing starts by itself.
      </p>
      <Show when={!look()?.available}>
        <p>Not available with this agent. Choose Codex, Claude Code or OpenClaude.</p>
      </Show>
      <label class="grid gap-1">
        What to look for (optional)
        <Textarea
          maxlength={500}
          value={text()}
          disabled={locked()}
          onInput={(event) => setFocus(event.currentTarget.value)}
        />
      </label>
      <dl class="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
        <dt class="text-koma-dim">Next</dt>
        <dd>
          {look()?.next ? when(look()!.next!) : "None"}
          {look()?.enabled ? "" : " if turned on"}
        </dd>
        <dt class="text-koma-dim">Last</dt>
        <dd aria-live="polite">{result()}</dd>
        <dt class="text-koma-dim">Turns left</dt>
        <dd>
          {left(wake()?.hourly, wake()?.hourUsed)} this hour · {left(wake()?.daily, wake()?.dayUsed)} today, shared with automatic turns
        </dd>
      </dl>
      <div class="flex flex-wrap gap-2">
        <Button
          size="sm"
          disabled={locked() || !look()?.available || look()?.running}
          onClick={() => void submit({ kind: "now" })}
        >
          Look now
        </Button>
        <Show when={text().trim() !== (look()?.focus ?? "")}>
          <Button
            size="sm"
            variant="outline"
            disabled={locked()}
            onClick={() => void submit({ kind: "set", enabled: !!look()?.enabled, focus: text() })}
          >
            Save focus
          </Button>
        </Show>
      </div>
      <Show when={failed()}>
        <p role="alert">Could not apply this. Check permissions and the current agent.</p>
      </Show>
    </div>
  );
}

export function ChatSettings(props: {
  look?: LookControls;
  active: boolean;
  memory: () => void;
  controls?: Controls;
  setup?: () => void;
  advanced: () => Element;
}) {
  const [dialog, setDialog] = createSignal(false);
  const [looking, setLooking] = createSignal(false);
  const waiting = () => currentOffers(props.look).length;
  return (
    <>
      <Popover
        label="Conversation settings"
        align="end"
        class="w-88 max-w-[calc(100vw-1rem)] gap-0 p-1.5 text-xs"
        initialFocus="button:not(:disabled)"
        trigger={(trigger) => (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label="Chat settings"
            title="Conversation settings"
            aria-haspopup="dialog"
            aria-expanded={trigger.open() ? "true" : "false"}
            aria-controls={trigger.open() ? trigger.id : undefined}
            class="relative"
            onClick={trigger.toggle}
          >
            <Icon icon={Settings01Icon} size={16} />
            <Show when={waiting()}>
              <span aria-hidden="true" class="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-primary" />
            </Show>
          </Button>
        )}
      >
        {(close) => (
          <>
            <div class="grid min-w-0 gap-3 px-2.5 pt-1.5 pb-2.5 empty:hidden">
              <Show when={props.setup} fallback={props.controls?.("menu")}>
                {props.controls?.("access")}
                <div class="flex min-w-0 items-center gap-2">
                  <span class="min-w-0 flex-1 font-medium">Worker approval</span>
                  <Button
                    variant="outline"
                    aria-label="Set up worker approval"
                    onClick={() => {
                      close();
                      props.setup?.();
                    }}
                  >
                    Set up…
                  </Button>
                </div>
              </Show>
            </div>
            <div class="grid min-w-0 border-koma-border not-first:border-t not-first:pt-1.5">
              <Button
                variant="ghost"
                class={QUIET_ROW}
                disabled={!props.active}
                onClick={() => {
                  close();
                  props.memory();
                }}
              >
                Memory
              </Button>
              {props.controls?.("rules")}
              <Show when={props.active && props.look?.wake?.look}>
                <Button
                  variant="ghost"
                  class={QUIET_ROW}
                  onClick={() => {
                    close();
                    setLooking(true);
                  }}
                >
                  Look around…
                  <Show when={waiting()}>
                    <span class="ml-auto text-[11px]/4 text-koma-dim">{waiting()} waiting</span>
                  </Show>
                </Button>
              </Show>
              <Button
                variant="ghost"
                class={QUIET_ROW}
                onClick={() => {
                  close();
                  setDialog(true);
                }}
              >
                Advanced…
              </Button>
            </div>
          </>
        )}
      </Popover>
      <Show when={looking() && props.active && props.look}>
        {(look) => (
          <Dialog title="Look around" class="gap-2 p-4" titleClass="leading-7" onDismiss={() => setLooking(false)} showCloseButton>
            <LookSettings {...look()} close={() => setLooking(false)} />
          </Dialog>
        )}
      </Show>
      <Show when={dialog()}>
        <Dialog
          title="Advanced"
          class="gap-2 p-4"
          titleClass="leading-7"
          onDismiss={() => setDialog(false)}
          showCloseButton
        >
          <div class="flex min-w-0 flex-col gap-1.5 text-xs">
            {props.advanced()}
            {props.controls?.("advanced")}
          </div>
        </Dialog>
      </Show>
    </>
  );
}
