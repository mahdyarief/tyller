import { commands, type WorkspaceEnv } from "@/core/commands";
import {
  base64ToArrayBuffer,
  MAX_OFFICE_PREVIEW_BYTES,
  validateOfficeArchive,
} from "@/features/editor/lib/officeArchive";
import { renderDocxNodes } from "@/features/editor/lib/RenderDocxNodes";
import { PreviewMessage } from "@/features/editor/PreviewMessage";
import { LoadingStatus } from "@/ui/loading-status";
import { createEffect, createSignal, Match, Switch } from "solid-js";
import "./docx-preview.css";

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
        <LoadingStatus label="Loading Word document…" shape="document" />
      </Match>
      <Match when={true}>
        <div class="h-full w-full overflow-auto bg-background px-8 py-6">
          <article class="docx-preview">
            {renderDocxNodes(new DOMParser().parseFromString(props.content ?? "", "text/html").body.childNodes)}
          </article>
        </div>
      </Match>
    </Switch>
  );
}
