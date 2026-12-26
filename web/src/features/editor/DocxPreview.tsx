import { createSignal, createEffect, Switch, Match } from "solid-js";
import { commands, type WorkspaceEnv } from "@/core/commands";
import { validateOfficeArchive, MAX_OFFICE_PREVIEW_BYTES } from "@/features/editor/lib/officeArchive";
import { renderDocxNodes } from "@/features/editor/lib/RenderDocxNodes";


function PreviewMessage(props: { children: any }) {
  return (
    <div class="flex h-full items-center justify-center px-6 text-center text-xs text-muted-foreground">
      {props.children}
    </div>
  );
}

function base64ToArrayBuffer(b64: string): ArrayBuffer {
  const binary = atob(b64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes.buffer;
}

export function DocxPreview(props: { path: string; size: number; workspace?: WorkspaceEnv | null }) {
  const [content, setContent] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [loading, setLoading] = createSignal(true);

  createEffect(
    () => ({ path: props.path, size: props.size, workspace: props.workspace }),
    ({ path, size, workspace }) => {
      let cancelled = false;
      setContent(null);
      setError(null);
      setLoading(true);

      if (size > MAX_OFFICE_PREVIEW_BYTES) {
        setError("DOCX preview is limited to 20 MB.");
        setLoading(false);
        return () => {
          cancelled = true;
        };
      }

      (async () => {
        try {
          const result = await commands.fsReadBinary(path, workspace ?? null);
          if (cancelled) return;
          if (result.kind !== "binary") {
            throw new Error("file too large");
          }
          const buffer = base64ToArrayBuffer(result.content);
          if (buffer.byteLength > MAX_OFFICE_PREVIEW_BYTES) {
            throw new Error("DOCX preview is limited to 20 MB.");
          }
          validateOfficeArchive(buffer, "DOCX");
          const mammoth = await import("mammoth");
          const converter = (mammoth as any).default ?? mammoth;
          const r = await converter.convertToHtml(
            { arrayBuffer: buffer },
            { externalFileAccess: false },
          );
          if (cancelled) return;
          setContent(r.value);
          setLoading(false);
        } catch (e) {
          if (cancelled) return;
          const message = e instanceof Error ? e.message : String(e);
          setError(message);
          setLoading(false);
        }
      })();

      return () => {
        cancelled = true;
      };
    },
  );

  return (
    <ShowFallback
      loading={loading()}
      error={error()}
      content={content()}
    />
  );
}

function ShowFallback(props: { loading: boolean; error: string | null; content: string | null }) {
  return (
    <Switch>
      <Match when={props.error}>
        {(message) => <PreviewMessage>{message()}</PreviewMessage>}
      </Match>
      <Match when={!props.content}>
        <PreviewMessage>Loading Word document…</PreviewMessage>
      </Match>
      <Match when={true}>
        <div class="h-full w-full overflow-auto bg-background px-8 py-6">
          <article class="select-text mx-auto max-w-4xl space-y-3 text-sm leading-7 text-foreground [&_h1]:text-2xl [&_h1]:font-semibold [&_h2]:text-xl [&_h2]:font-semibold [&_h3]:text-lg [&_h3]:font-semibold [&_a]:text-primary [&_a]:underline [&_blockquote]:border-l-2 [&_blockquote]:border-border [&_blockquote]:pl-4 [&_li]:ml-6 [&_ol]:list-decimal [&_p]:whitespace-pre-wrap [&_table]:w-full [&_table]:border-collapse [&_td]:border [&_td]:border-border [&_td]:p-2 [&_th]:border [&_th]:border-border [&_th]:bg-muted [&_th]:p-2 [&_ul]:list-disc">
            {renderDocxNodes(new DOMParser().parseFromString(props.content ?? "", "text/html").body.childNodes)}
          </article>
        </div>
      </Match>
    </Switch>
  );
}
