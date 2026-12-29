import { useTopic } from "@/core/state";
import { Button } from "@/ui/button";
import { CountBadge } from "@/ui/count-badge";
import { Icon } from "@/ui/icon";
import { BotIcon } from "@hugeicons/core-free-icons";
import { createEffect, createSignal, onCleanup, Show, untrack } from "solid-js";
import type { WorkerRequest } from "./WorkerPanel";

type Scope = Pick<WorkerRequest, "spaceId" | "activationEpoch" | "bootId">;
export type AgentsButtonProps = {
  /** Keep the icon and accessible label even on the narrowest screens. */
  compact?: () => boolean;
  open: boolean;
  /** Agent Orchestration is on for this Space. */
  on?: boolean;
  toggle: () => void;
  /** Changes with the Space, its activation and the Tyller run. */
  key?: string;
  spaceId?: string;
  activationEpoch?: number;
  bootId?: string;
  send?: (
    request: Scope & { kind: "waiting" },
  ) => Promise<{ waiting?: number }>;
};

export default function AgentsButton(props: AgentsButtonProps) {
  const waiting = () =>
    props.on === true &&
    props.key !== undefined &&
    props.spaceId !== undefined &&
    props.activationEpoch !== undefined &&
    props.bootId !== undefined &&
    props.send !== undefined;
  return (
    <Button
      variant="ghost"
      class="gap-1 px-1.5 font-normal text-koma-dim hover:bg-koma-hover hover:text-koma-fg aria-[current=page]:bg-koma-active aria-[current=page]:text-koma-fg max-sm:w-7 max-sm:min-w-0"
      aria-current={props.open ? "page" : undefined}
      title="Open Coordinator"
      onClick={() => props.toggle()}
    >
      <span class="sr-only">Open Coordinator</span>
      <Icon icon={BotIcon} size={16} strokeWidth={1.75} class="shrink-0" />
      <span aria-hidden="true" class={props.compact?.() ? "max-[379px]:hidden" : undefined}>Coordinator</span>
      <Show when={waiting()}>
        <Show keyed when={props.key}>
          {(_key: string) => <Waiting {...props} />}
        </Show>
      </Show>
    </Button>
  );
}

/**
 * The topic counts every open decision of the Space. Only when there is one
 * does this ask how many of them this window or device may take.
 */
function Waiting(props: AgentsButtonProps) {
  const { send, ...scope } = untrack(() => ({
    send: props.send!,
    spaceId: props.spaceId!,
    activationEpoch: props.activationEpoch!,
    bootId: props.bootId!,
  }));
  const [count, setCount] = createSignal(0);
  const topic = useTopic(`workers:${scope.spaceId}`) as {
    value?: { activationEpoch: number; revision: number; waiting?: number };
  };
  const signal = () => {
    const value = topic.value;
    return value?.waiting && value.activationEpoch === scope.activationEpoch
      ? value.revision
      : undefined;
  };
  let latest = 0;
  onCleanup(() => {
    latest = -1;
  });
  createEffect(signal, (revision) => {
    const request = ++latest;
    if (revision === undefined) {
      setCount(0);
      return;
    }
    const show = (waiting = 0) => {
      if (request === latest) setCount(waiting);
    };
    // shortcut: a failed request hides the count until the next change; retry
    // here if a lost reply turns out to hide decisions.
    send({ ...scope, kind: "waiting" }).then(
      (result) => show(result.waiting),
      () => show(),
    );
  });
  return (
    <Show when={count()}>
      <CountBadge of={count()} class="-top-0.5 bg-primary text-primary-foreground sm:static" />
      <span class="sr-only">
        , {count()} {count() === 1 ? "decision" : "decisions"} waiting
      </span>
    </Show>
  );
}
