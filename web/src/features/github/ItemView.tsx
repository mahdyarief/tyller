import { openExternalUrl } from "@/core/externalLink";
import { getRemoteContext, hasFullAccess } from "@/core/remoteWorkspace";
import { Counts, FileDiff } from "@/features/review/FileDiff";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { Spinner } from "@/ui/spinner";
import { VirtualList } from "@/ui/virtual-list/virtual-list";
import {
  ArrowLeft01Icon,
  ArrowUpRight01Icon,
  Refresh01Icon,
} from "@hugeicons/core-free-icons";
import { createMemo, createSignal, For, Show } from "solid-js";
import { createItem } from "./createItem";
import { ItemHead } from "./ItemHead";
import { StateIcon } from "./GitHubIcons";
import type { ItemRef } from "./lib/links";
import { ago, canMerge, problemText } from "./lib/words";
import { MergeDialog } from "./MergeDialog";
import { Text } from "./Text";
import "./github.css";

export function ItemView(props: { item: ItemRef; onClose(): void }) {
  const { item, files, problem, reading, refresh, merge } = createItem(
    props.item,
  );
  const number = props.item.number;
  const [path, setPath] = createSignal<string>();
  const [confirmHead, setConfirmHead] = createSignal<string>();
  const file = createMemo(() =>
    files()?.files.find((file) => file.path === path()),
  );
  const patch = createMemo(() =>
    files()?.patches.find((patch) => patch.path === path()),
  );
  const message = () => {
    const issue = problem();
    return issue && problemText(issue, number);
  };
  const mayWrite = !getRemoteContext() || hasFullAccess();
  const pull = () => item()?.pull;
  return (
    <div
      data-review
      data-github-review
      class="flex h-full min-h-0 min-w-0 flex-col text-xs"
    >
      <header class="flex h-9 shrink-0 items-center gap-1 border-b border-border/50 px-2">
        <Button
          size="icon-xs"
          variant="ghost"
          aria-label="Local changes"
          onClick={props.onClose}
        >
          <Icon icon={ArrowLeft01Icon} size={14} />
        </Button>
        <Show when={item()}>
          {(current) => (
            <StateIcon state={current().state} pull={current().pull != null} />
          )}
        </Show>
        <span class="min-w-0 flex-1 truncate">Review · #{number}</span>
        <Button
          size="icon-xs"
          variant="ghost"
          aria-label="Refresh"
          disabled={reading()}
          onClick={() => void refresh()}
        >
          <Icon icon={Refresh01Icon} size={14} />
        </Button>
        <Show when={item()?.url}>
          {(url) => (
            <Button
              size="icon-xs"
              variant="ghost"
              aria-label="Open on GitHub"
              onClick={() => void openExternalUrl(url())}
            >
              <Icon icon={ArrowUpRight01Icon} size={14} />
            </Button>
          )}
        </Show>
      </header>
      <Show when={message()}>
        {(notice) => (
          <p
            class="shrink-0 border-b border-border/50 px-3 py-2 text-destructive wrap-anywhere"
            role="alert"
          >
            {notice().title}
            {notice().text && ` — ${notice().text}`}
          </p>
        )}
      </Show>
      <Show
        when={item()}
        fallback={
          <Show when={!problem()}>
            <Spinner class="m-auto size-4" />
          </Show>
        }
      >
        {(current) => (
          <>
            <Show when={!file()}>
              <ItemHead item={current()} />
            </Show>
            <Show
              when={pull()}
              fallback={
                <div class="gh-issue">
                  <For each={current().comments}>
                    {(comment) => (
                      <article class="gh-comment">
                        <p class="gh-by">
                          <b>{comment.author}</b> {ago(comment.at)}
                        </p>
                        <Text body={comment.body} />
                      </article>
                    )}
                  </For>
                </div>
              }
            >
              {(pull) => (
                <>
                  <Show
                    when={files()}
                    fallback={
                      <Show when={!problem()}>
                        <Spinner class="m-auto size-4" />
                      </Show>
                    }
                  >
                    {(files) => (
                      <Show
                        when={file()}
                        fallback={
                          <div class="flex min-h-0 flex-1 flex-col">
                            <p class="shrink-0 px-3 py-1.5 text-muted-foreground">
                              {files().files.length} changed{" "}
                              {files().files.length === 1 ? "file" : "files"}
                              {files().truncated && ` of ${pull().files}`}
                            </p>
                            <VirtualList
                              class="min-h-0 flex-1 overflow-x-hidden px-1"
                              role="region"
                              aria-label="Changed files"
                              items={files().files}
                              getKey={(file) => file.path}
                              rowHeight={32}
                            >
                              {(file) => (
                                <button
                                  type="button"
                                  class="flex h-full w-full min-w-0 items-center gap-2 rounded-md px-2 text-left hover:bg-foreground/5 focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring"
                                  onClick={() => setPath(file.path)}
                                >
                                  <span
                                    title={file.path}
                                    class="min-w-0 flex-1 truncate"
                                  >
                                    {file.path}
                                  </span>
                                  <Counts file={file} />
                                </button>
                              )}
                            </VirtualList>
                          </div>
                        }
                      >
                        {(chosen) => (
                          <FileDiff
                            file={chosen()}
                            suppliedPatch={
                              patch() ?? {
                                path: chosen().path,
                                hunks: [],
                                truncated: true,
                              }
                            }
                            onBack={() => setPath(undefined)}
                          />
                        )}
                      </Show>
                    )}
                  </Show>
                  <Show
                    when={
                      mayWrite &&
                      current().state === "open" &&
                      canMerge(pull()) &&
                      files()?.head === pull().headSha
                    }
                  >
                    <footer class="mt-auto flex shrink-0 justify-end border-t border-border/50 px-3 py-2">
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => setConfirmHead(pull().headSha)}
                      >
                        Merge…
                      </Button>
                    </footer>
                  </Show>
                  <Show when={confirmHead()} keyed>
                    {(head) => (
                      <MergeDialog
                        number={number}
                        title={current().title}
                        base={pull().base}
                        methods={pull().methods}
                        merge={(method) => merge(method, head)}
                        onDismiss={() => setConfirmHead(undefined)}
                      />
                    )}
                  </Show>
                </>
              )}
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
