import { commands } from "@/core/commands";
import { formatBytes } from "@/core/formatBytes";
import { isMarkdownPath, isMermaidPath } from "@/core/utils";
import { CodeEditor } from "@/features/editor/CodeEditor";
import { pendingSplitTabs, splitTabs } from "@/features/preview/splitIntent";
import { Icon } from "@/ui/icon";
import { CodeIcon, Flowchart01Icon, LayoutTwoColumnIcon, ViewIcon } from "@hugeicons/core-free-icons";
import { Button } from "@/ui/button";
import { lazy } from "solid-js";
import { LiveMarkdownPreview } from "@/features/markdown/MarkdownSourcePreview";
import { Dialog } from "@/ui/dialog";
import { Input } from "@/ui/input";
import { MarkdownViewToggle } from "@/ui/markdown-view-toggle";
import { CsvPreview } from "@/features/editor/CsvPreview";
import { HtmlPreview } from "@/features/editor/HtmlPreview";
import { delimitedTextKind } from "@/features/editor/lib/csvPreview";
import { isolateHistory, redo, undo } from "@codemirror/commands";
import { Show } from "solid-js";
import { createTextFilePane } from "./textFilePaneState";
import type { TextFileProps } from "./textFilePaneState";

const mermaidViews = [
  { mode: "rendered", label: "Preview", icon: ViewIcon, hint: "View the rendered diagram" },
  { mode: "split", label: "Split", icon: LayoutTwoColumnIcon, hint: "Edit Mermaid code alongside the live preview" },
  { mode: "raw", label: "Source", icon: CodeIcon, hint: "Edit Mermaid code" },
  { mode: "visual", label: "Visual", icon: Flowchart01Icon, hint: "Edit flowchart nodes and connections" },
] as const;

const MermaidBuilder = lazy(() => import("@/features/diagram/MermaidBuilder"));
const DiagramEditor = lazy(() => import("@/features/diagram/DiagramEditor"));

const LazyImagePreview = lazy(() => import("./ImagePreview"), {
  export: "ImagePreview",
});

const LazyMarkmapPreview = lazy(() => import("@/features/markdown/MarkmapPreview"), {
  export: "MarkmapPreview",
});

const LazyMermaidPreview = lazy(
  () => import("@/features/markdown/MermaidPreview"),
  {
    export: "MermaidPreview",
  },
);

export function TextFilePane(props: TextFileProps) {
  const editorState: ReturnType<typeof createTextFilePane> = createTextFilePane(props);
  const { mindMap, selectMindMap, path, split, reportError, syncFromEditor, setSplit, mermaidMode, selectMermaidMode, htmlRaw, setHtmlRaw, svgRaw, setSvgRaw, conflict, dirty, save, csvRaw, buffer, diagram, mermaidSplit, visual, diagramRaw, setDiagramRaw, preferences, editorExtension, setBuffer, setLangId, viewChanged, syncLine, setSyncLine, name, setCsvRaw, savingAs, setSavingAs, saveCopy, setCopyError, copyError } = editorState;

  return (
    <div class="relative flex h-full min-h-0 flex-col zoom-exempt @container/file">
      <Show when={isMarkdownPath(path())}>
        <div class="flex items-center">
          <MarkdownViewToggle
            mode={mindMap() ? "markmap" : split() ? "split" : "raw"}
            mindMap
            split
            onChange={(mode) => {
              selectMindMap(mode === "markmap");
              if (mode === "rendered") {
                pendingSplitTabs.delete(props.tab.id);
                splitTabs.delete(props.tab.id);
                void commands
                  .workspaceCommand({
                    kind: "setMarkdownView",
                    tabId: props.tab.id,
                    rendered: true,
                  })
                  .catch(reportError);
                return;
              }
              if (mode === "raw" || mode === "markmap") {
                pendingSplitTabs.delete(props.tab.id);
                splitTabs.delete(props.tab.id);
              }
              if (mode === "split") {
                splitTabs.add(props.tab.id);
                syncFromEditor();
              }
              setSplit(mode === "split");
            }}
          />
        </div>
      </Show>
      <Show when={isMermaidPath(path())}>
        <div class="flex h-9 shrink-0 items-center gap-1 overflow-x-auto border-b border-koma-border bg-koma-panel px-1 text-xs">
          <div role="toolbar" aria-label="Mermaid views" class="flex shrink-0 items-center gap-0.5">
            {mermaidViews.map(({ mode, label, icon, hint }) => (
              <button
                type="button"
                aria-label={label}
                title={hint}
                aria-pressed={mermaidMode() === mode ? "true" : "false"}
                class="flex h-7 min-w-7 items-center justify-center gap-1.5 rounded-md px-1.5 text-koma-dim hover:bg-koma-hover hover:text-koma-fg focus-visible:outline-koma-accent aria-pressed:bg-koma-active aria-pressed:text-koma-accent"
                onClick={() => selectMermaidMode(mode)}
              >
                <Icon icon={icon} size={15} strokeWidth={1.7} aria-hidden="true" />
                <span class={mode === "split" ? "" : "hidden @min-[520px]/file:inline"}>{label}</span>
              </button>
            ))}
          </div>
          <div ref={editorState.toolbarHost} class="ml-auto shrink-0 empty:hidden" />
        </div>
      </Show>
      <Show when={/\.html?$/i.test(path())}>
        <div class="flex items-center">
          <MarkdownViewToggle
            mode={htmlRaw() ? "raw" : "rendered"}
            onChange={(mode) => setHtmlRaw(mode === "raw")}
          />
        </div>
      </Show>

      <Show when={/\.svg$/i.test(path())}>
        <div class="flex items-center">
          <MarkdownViewToggle
            mode={svgRaw() ? "raw" : "rendered"}
            onChange={(mode) => setSvgRaw(mode === "raw")}
          />
        </div>
      </Show>
      <Show when={conflict()}>
        {(reason) => (
          <div
            role="status"
            class="flex flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-xs"
          >
            <span class="mr-auto">
              {reason() === "changed"
                ? "File changed on disk"
                : "File is unavailable on disk"}
            </span>
            <Button
              size="xs"
              variant="ghost"
              onClick={() => void props.document()?.load(true)}
            >
              Reload from disk
            </Button>
            <Show when={dirty()}>
              <Button
                size="xs"
                variant="outline"
                onClick={() => void save(true)}
              >
                Overwrite
              </Button>
            </Show>
          </div>
        )}
      </Show>

      <Show
        when={/\.html?$/i.test(path()) && !htmlRaw()}
        fallback={
          <Show
            when={/\.(csv|tsv|tab)$/i.test(path()) && !csvRaw()}
            fallback={
              <Show
                when={
                  /\.svg$/i.test(path()) &&
                  !svgRaw() &&
                  buffer().length <= 2 * 1024 * 1024
                }
                fallback={
                  <div class={["flex min-h-0 flex-1", diagram() && "flex-col", mermaidSplit() && "flex-col @min-[520px]/file:flex-row"]}>
                    <Show when={isMermaidPath(path()) && visual() && props.visible}>
                      <div class="min-w-0 flex-1">
                        <MermaidBuilder toolbarHost={editorState.toolbarHost} source={buffer()} dirty={dirty()}
                          save={() => void save()}
                          undo={() => editorState.view && undo(editorState.view)}
                          redo={() => editorState.view && redo(editorState.view)}
                          change={(previous,next) => {
                            if (!editorState.view || editorState.view.state.readOnly || editorState.view.state.doc.toString() !== previous) return;
                            editorState.view.dispatch({
                              changes: { from: 0, to: editorState.view.state.doc.length, insert: next },
                              annotations: isolateHistory.of("full"),
                            });
                          }}
                        />
                      </div>
                    </Show>
                    <Show when={diagram()}>
                      <DiagramEditor
                        source={buffer()}
                        dirty={dirty()}
                        raw={diagramRaw()}
                        toggle={() => setDiagramRaw(!diagramRaw())}
                        save={() => void save()}
                        undo={() => editorState.view && undo(editorState.view)}
                        redo={() => editorState.view && redo(editorState.view)}
                      />
                    </Show>
                    <div
                      class={
                        mindMap() ? "hidden" :
                        diagram() ? (diagramRaw() ? "min-h-0 flex-1" : "hidden") :
                        visual() && isMermaidPath(path()) ? "hidden" :
                        mermaidSplit()
                          ? "min-h-0 min-w-0 flex-1 border-b border-koma-border @min-[520px]/file:border-b-0 @min-[520px]/file:border-r"
                          : split() && isMarkdownPath(path())
                          ? "min-w-0 flex-1 border-r border-border/60"
                          : isMermaidPath(path()) && mermaidMode() === "rendered"
                            ? "hidden"
                            : "contents"
                      }
                    >
                      <CodeEditor
                        path={path()}
                        size={props.text.size}
                        content={buffer()}
                        preferences={preferences()}
                        overrideLanguage={props.tab.overrideLanguage}
                        extension={editorExtension()}
                        onChange={(content) => {
                          setBuffer(content);
                          props.document()?.change(content);
                        }}
                        onClose={props.onClose}
                        onSave={() => void save()}
                        onLanguageChange={setLangId}
                        onViewChange={viewChanged}
                      />
                    </div>
                    <Show when={mindMap()}>
                      <div class="min-h-0 min-w-0 flex-1">
                        <LazyMarkmapPreview code={buffer()} path={path()}
                          openFile={(target) => void props.onOpenFile?.(target)} />
                      </div>
                    </Show>
                    <Show when={split() && isMarkdownPath(path())}>
                      <div class="min-w-0 flex-1">
                        <LiveMarkdownPreview
                          path={path()}
                          workspace={props.workspace ?? null}
                          workspaceRoot={props.workspaceRoot ?? null}
                          visible={props.visible}
                          source={buffer()}
                          syncLine={syncLine()}
                          onSyncLineConsumed={() => setSyncLine(null)}
                          onOpenFile={(target) =>
                            void props.onOpenFile?.(target)
                          }
                        />
                      </div>
                    </Show>
                    <Show
                      when={
                        isMermaidPath(path()) && !visual() && mermaidMode() !== "raw"
                      }
                    >
                      <div class="min-h-0 min-w-0 flex-1">
                        <LazyMermaidPreview code={buffer()} />
                      </div>
                    </Show>
                  </div>
                }
              >
                <LazyImagePreview
                  src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(buffer())}`}
                  name={name()}
                  sizeLabel={formatBytes(props.text.size)}
                  reserveToggleSpace
                />
              </Show>
            }
          >
            <CsvPreview
              content={buffer()}
              delimiter={delimitedTextKind(path(), buffer()) ?? ","}
              onEdit={() => setCsvRaw(true)}
            />
          </Show>
        }
      >
        <HtmlPreview
          html={buffer()}
          path={path()}
          workspaceRoot={props.workspaceRoot ?? null}
          workspace={props.workspace ?? null}
        />
      </Show>
      <Show when={savingAs()}>
        <Dialog title="Save as" onDismiss={() => setSavingAs(false)}>
          <form onSubmit={saveCopy} class="flex flex-col gap-3">
            <label for="save-copy-name" class="text-xs text-muted-foreground">
              Filename relative to the workspace root
            </label>
            <Input
              id="save-copy-name"
              name="filename"
              value={name()}
              onInput={() => setCopyError("")}
            />
            <span role="status" class="text-xs text-destructive">
              {copyError()}
            </span>
            <div class="flex justify-end gap-2">
              <Button
                variant="ghost"
                type="button"
                onClick={() => setSavingAs(false)}
              >
                Cancel
              </Button>
              <Button type="submit">Save</Button>
            </div>
          </form>
        </Dialog>
      </Show>
    </div>
  );
}
