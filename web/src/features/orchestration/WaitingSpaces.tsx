import { useTopic } from "@/core/state";
import { createEffect, For, onCleanup } from "solid-js";

export type WaitingSpace = { spaceId: string; activationEpoch: number };

/** Says which of these Spaces have a decision waiting. Draws nothing. */
export default function WaitingSpaces(props: {
  spaces: WaitingSpace[];
  report: (spaceId: string, epoch: number | undefined) => void;
}) {
  return (
    <For each={props.spaces.map((space) => space.spaceId)}>
      {(id) => {
        const topic = useTopic(`workers:${id}`) as {
          value?: { activationEpoch: number; waiting?: number };
        };
        createEffect(
          () =>
            topic.value?.waiting ? topic.value.activationEpoch : undefined,
          (epoch) => {
            props.report(id, epoch);
          },
        );
        onCleanup(() => props.report(id, undefined));
        return null;
      }}
    </For>
  );
}
