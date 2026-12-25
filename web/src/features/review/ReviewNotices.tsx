import { type Element, Show } from "solid-js";
import { files as countFiles } from "./model";

export function Strip(props: { alert?: boolean; children: Element }) {
  return (
    <div
      role={props.alert ? "alert" : "status"}
      class={[
        "flex shrink-0 items-center gap-2 border-b border-border/40 bg-muted/40 px-3 py-1.5 text-[11px]",
        props.alert ? "text-destructive" : "text-muted-foreground",
      ]}
    >
      {props.children}
    </div>
  );
}

export function LeftOut(props: { paths: string[] }) {
  return (
    <Show when={props.paths.length}>
      <p
        class="shrink-0 px-3 py-1.5 text-[11px] text-muted-foreground"
        title={props.paths.join("\n")}
      >
        {countFiles(props.paths.length)} left out, too large or unreadable:{" "}
        {props.paths.slice(0, 3).join(", ")}
        {props.paths.length > 3 ? "…" : ""}
      </p>
    </Show>
  );
}
