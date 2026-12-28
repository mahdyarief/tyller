import { Show } from "solid-js";

export function TaskDoneMeans(props: { text?: string }) {
  return (
    <Show when={props.text}>
      {(text) => (
        <p class="col-span-full min-w-0 [overflow-wrap:anywhere]">
          <strong>Done means</strong> {text()}
        </p>
      )}
    </Show>
  );
}
