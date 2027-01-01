import { For, Loading, lazy, Show } from "solid-js";
import { LinkChip } from "./LinkChip";
import { mainLinks, readLink } from "./taskLinkModel";

const LiveLinks = lazy(() => import("./LiveLinks"));

/** The commits and pull requests of a task, with what GitHub says if it can. */
export function TaskLinks(props: {
  task: { links?: string[]; branch?: string };
  /** The folder of the Space on this host. */
  folder?: string;
  /** Only the main ones, and how many more there are. */
  short?: boolean;
}) {
  const all = () => props.task.links ?? [];
  const links = () => (props.short ? mainLinks(all()) : all());
  const hidden = () => all().length - links().length;
  const plain = () => (
    <For each={links()}>{(text) => <LinkChip link={readLink(text)} />}</For>
  );
  return (
    <Show when={links().length || (props.folder && props.task.branch)}>
      <div data-task-links="" class="flex min-w-0 [article>&]:my-1 flex-wrap items-center gap-1 empty:hidden">
        <Show when={props.folder} fallback={plain()}>
          {(folder) => (
            <Loading fallback={plain()}>
              <LiveLinks links={links()} branch={props.task.branch} folder={folder()} />
            </Loading>
          )}
        </Show>
        <Show when={hidden()}>
          {(count) => (
            <span class="text-[11px] text-koma-dim" title={`${count()} more links`}>
              +{count()}
            </span>
          )}
        </Show>
      </div>
    </Show>
  );
}
