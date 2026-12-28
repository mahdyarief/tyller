import { reportError } from "@/app/close";
import { commands, type WorkspaceEnv } from "@/core/commands";
import { isMarkdownPath } from "@/core/utils";
import type { PaneContentRegistry } from "@/features/panes";
import { pendingSplitLine, pendingSplitTabs } from "@/features/preview/splitIntent";
import { createSignal, Loading, lazy } from "solid-js";

const Preview = lazy(() => import("./PreviewPane"), { export: "PreviewPane" });
const Markdown = lazy(() => import("@/features/markdown"), {
  export: "MarkdownPreviewPane",
});

export function previewRegistry(options: {
  spaceId(): string | undefined;
  workspace(): WorkspaceEnv | undefined;
  root(): string | null;
}) {
  const [pending, setPending] = createSignal<{
    tabId: number;
    fragment: string;
  }>();
  let navigation = 0;
  async function openFile(
    path: string,
    pin = true,
    fragment?: string,
    optionsArg?: { activate?: boolean },
  ) {
    const spaceId = options.spaceId();
    if (!spaceId) return;
    const request = ++navigation;
    setPending(undefined);
    const markdown = isMarkdownPath(path);
    const activate = optionsArg?.activate ?? true;
    const tabId = await commands.workspaceCommand({
      kind: "openTab",
      tab: markdown
        ? { kind: "markdown", path }
        : { kind: "editor", path, pin },
      spaceId,
      activate,
    });
    if (
      markdown &&
      fragment &&
      tabId != null &&
      request === navigation &&
      spaceId === options.spaceId()
    ) {
      setPending({ tabId, fragment });
    }
    return tabId;
  }
  const registry = {
    preview: (props) => (
      <Loading>
        <Preview
          url={props.tab.url}
          visible={props.visible}
          onUrlChange={(url) =>
            void commands
              .workspaceCommand({
                kind: "setPreviewUrl",
                tabId: props.tab.id,
                url,
              })
              .catch(reportError)
          }
        />
      </Loading>
    ),
    markdown: (props) => (
      <Loading>
        <Markdown
          tabId={props.tab.id}
          path={props.tab.path}
          workspace={options.workspace()}
          workspaceRoot={options.root()}
          visible={props.visible}
          onSetView={(mode, line) => {
            if (mode === "split") pendingSplitTabs.add(props.tab.id);
            else pendingSplitTabs.delete(props.tab.id);
            if (line !== undefined && mode !== "rendered")
              pendingSplitLine.set(props.tab.id, line);
            return void commands
              .workspaceCommand({
                kind: "setMarkdownView",
                tabId: props.tab.id,
                rendered: mode === "rendered",
              })
              .then(() => undefined)
              .catch((error) => {
                pendingSplitTabs.delete(props.tab.id);
                reportError(error);
              });
          }}
          onOpenFile={(path, pin, fragment) =>
            void openFile(path, pin, fragment).catch(reportError)
          }
          scrollToFragment={
            pending()?.tabId === props.tab.id ? pending()?.fragment : null
          }
          onFragmentConsumed={() =>
            setPending((current) =>
              current?.tabId === props.tab.id ? undefined : current,
            )
          }
        />
      </Loading>
    ),
  } satisfies PaneContentRegistry;
  return { registry, openFile };
}
