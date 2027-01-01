import { Button } from "@/ui/button";
import type { JSX } from "@solidjs/web";
import { openUrl } from "@tauri-apps/plugin-opener";
import { createSignal, Show } from "solid-js";
import type { TaskLink } from "./taskLinkModel";

/** A commit or a pull request of a task. It opens on the web. */
export function LinkChip(props: { link: TaskLink; about?: string; children?: JSX.Element }) {
  const [failed, setFailed] = createSignal(false);
  const name = () =>
    [
      `${props.link.kind === "pull" ? "Pull request" : "Commit"} ${props.link.label}`,
      props.about,
      failed() && "could not be opened",
    ]
      .filter(Boolean)
      .join(", ");
  const body = () => (
    <>
      <span class="font-mono">{props.link.label}</span>
      {props.children}
    </>
  );
  return (
    <Show
      when={props.link.url}
      fallback={
        <span
          class="inline-flex items-center gap-1 rounded border border-koma-border px-1 text-[11px]"
          title={name()}
        >
          {body()}
        </span>
      }
    >
      {(url) => (
        <Button
          size="xs"
          variant="outline"
          // Above the button that covers a whole card.
          class="relative z-1 gap-1 px-1.5 text-[11px]"
          aria-label={name()}
          title={`${name()}\n${url()}`}
          onClick={() => {
            setFailed(false);
            void openUrl(url()).catch(() => setFailed(true));
          }}
        >
          {body()}
        </Button>
      )}
    </Show>
  );
}
