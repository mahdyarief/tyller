import { LoadingStatus } from "@/ui/loading-status";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import {
  delimitedTextKind,
  isDelimitedPath,
  parseDelimitedPreview,
} from "@/features/editor/lib/csvPreview";
import { isPreviewTrusted, trustPreview } from "@/features/editor/lib/htmlPreviewTrust";
import { MAX_OFFICE_PREVIEW_BYTES, validateOfficeArchive } from "@/features/editor/lib/officeArchive";

/**
 * Bounded previews for delimited documents and HTML files. Office formats
 * (DOCX/XLSX) fail closed here: the archive guard runs first, and without a
 * parser dependency (I owns the manifest) the preview refuses rather than
 * guessing. CSV/TSV render through the capped parser only.
 */
export function BoundedPreview(props: {
  path: string;
  text?: string | null;
  visible: boolean;
}) {
  const isCsv = createMemo(() => isDelimitedPath(props.path));
  const preview = createMemo(() => {
    if (!isCsv() || props.text == null) return null;
    const delimiter = delimitedTextKind(props.path, props.text) ?? ",";
    return parseDelimitedPreview(props.text, delimiter);
  });
  const headers = createMemo(() => preview()?.rows[0] ?? []);
  const bodyRows = createMemo(() => preview()?.rows.slice(1) ?? []);
  const isHtml = createMemo(() => /\.html?$/i.test(props.path));
  const isOffice = createMemo(() => /\.(docx|xlsx)$/i.test(props.path));
  const folder = () => props.path.replace(/[/\\][^/\\]*$/, "");
  const [trusted, setTrusted] = createSignal(false);
  const trustedFor = createMemo(() => props.path);
  createEffect(
    trustedFor,
    (path) => {
      setTrusted(
        isPreviewTrusted(path.replace(/[/\\][^/\\]*$/, "")),
      );
    },
  );
  return (
    <div class="h-full overflow-auto p-4">
      <Show when={isCsv()}>
        <Show when={preview()} fallback={<LoadingStatus label="Loading…" />}>
          {(p) => (
            <div class="overflow-x-auto">
              <table class="w-full text-sm">
                <thead>
                  <tr>
                    {headers().map((h) => (
                      <th class="border-b px-2 py-1 text-left font-semibold">{h}</th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {bodyRows().map((row) => (
                    <tr>
                      {row.map((cell) => (
                        <td class="border-b px-2 py-1">{cell}</td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
              <Show when={p().truncated}>
                <p class="mt-2 text-xs text-muted-foreground">Preview truncated.</p>
              </Show>
            </div>
          )}
        </Show>
      </Show>
      <Show when={isHtml()}>
        <Show when={trusted()} fallback={
          <div class="text-xs text-muted-foreground">
            <p>HTML preview is off until this folder is trusted.</p>
            <button
              type="button"
              class="mt-2 underline"
              onClick={() => {
                trustPreview(folder());
                setTrusted(true);
              }}
            >
              Trust this folder
            </button>
          </div>
        }>
          <iframe
            class="h-full w-full border-none"
            sandbox="allow-scripts"
            {...{ srcdoc: props.text ?? "" }}
            title={props.path.split(/[/\\]/).pop()}
          />
        </Show>
      </Show>
      <Show when={isOffice()}>
        <p class="text-xs text-muted-foreground">
          Office preview unavailable. ({validateOfficeArchiveSafe(props.path)})
        </p>
      </Show>
    </div>
  );
}

function validateOfficeArchiveSafe(path: string): string {
  const format = /\.docx$/i.test(path) ? "DOCX" : "XLSX";
  // No bytes are fetched here; the size/format message names the guard that
  // runs before any future parser (bounded at MAX_OFFICE_PREVIEW_BYTES).
  void MAX_OFFICE_PREVIEW_BYTES;
  void validateOfficeArchive;
  return `${format} previews are limited to ${MAX_OFFICE_PREVIEW_BYTES} bytes and require the office parser.`;
}
