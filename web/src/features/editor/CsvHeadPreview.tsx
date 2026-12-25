import { commands, type WorkspaceEnv } from "@/core/commands";
import { delimitedTextKind } from "@/features/editor/lib/csvPreview";
import { CsvPreview } from "@/features/editor/CsvPreview";
import { createEffect, createSignal, Show } from "solid-js";

type HeadResult = { content: string; truncated: boolean; size: number };

type State =
  | { path: string; status: "loading" }
  | { path: string; status: "ready"; head: HeadResult }
  | { path: string; status: "error"; message: string };

type Props = {
  path: string;
  sizeLabel: string;
  workspace?: WorkspaceEnv | null;
  onOpenAnyway?: () => void;
};

export function CsvHeadPreview(props: Props) {
  const [state, setState] = createSignal<State>({ path: props.path, status: "loading" });

  createEffect(() => props.path, (path) => {
    const workspace = props.workspace ?? null;
    let cancelled = false;
    setState({ path, status: "loading" });
    commands
      .fsReadHead(path, workspace, null, null, null)
      .then((head) => {
        if (!cancelled) setState({ path, status: "ready", head });
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setState({
            path,
            status: "error",
            message: error instanceof Error ? error.message : String(error),
          });
        }
      });
    const cleanup = () => {
      cancelled = true;
    };
    return cleanup;
  });

  const s = () => state();
  return (
    <Show
      when={s().path === props.path && s().status !== "loading"}
      fallback={
        <div class="flex h-full items-center justify-center px-6 text-center text-xs text-muted-foreground">
          Loading the first rows…
        </div>
      }
    >
      <Show
        when={s().status === "ready"}
        fallback={
          <div class="flex h-full items-center justify-center px-6 text-center text-xs text-muted-foreground">
            Preview unavailable: {(s() as Extract<State, { status: "error" }>).message}
          </div>
        }
      >
        {(() => {
          const ready = s() as Extract<State, { status: "ready" }>;
          return (
            <CsvPreview
              content={ready.head.content}
              delimiter={delimitedTextKind(props.path, ready.head.content) ?? ","}
              partialOf={ready.head.truncated ? props.sizeLabel : undefined}
              onEdit={props.onOpenAnyway}
              editLabel="Open whole file as text"
            />
          );
        })()}
      </Show>
    </Show>
  );
}
