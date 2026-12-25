import { createSignal, createEffect, Switch, Match } from "solid-js";
import { commands, type WorkspaceEnv } from "@/core/commands";
import { validateOfficeArchive, MAX_OFFICE_PREVIEW_BYTES } from "@/features/editor/lib/officeArchive";
import { buildPreviewSheets, type PreviewSheet } from "@/features/editor/lib/spreadsheetPreview";
import { Select } from "@/ui/select";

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

export function SpreadsheetPreview(props: { path: string; size: number; workspace?: WorkspaceEnv | null }) {
  const [sheets, setSheets] = createSignal<PreviewSheet[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [loading, setLoading] = createSignal(true);
  const [truncated, setTruncated] = createSignal(false);
  const [activeSheet, setActiveSheet] = createSignal(0);

  createEffect(() => ({ path: props.path, size: props.size, workspace: props.workspace }), ({ path, size, workspace }) => {
    let cancelled = false;
    setSheets(null);
    setError(null);
    setLoading(true);
    setTruncated(false);
    setActiveSheet(0);

    if (size > MAX_OFFICE_PREVIEW_BYTES) {
      setError("XLSX preview is limited to 20 MB.");
      setLoading(false);
      return () => {
        cancelled = true;
      };
    }

    (async () => {
      try {
        const result = await commands.fsReadBinary(path, workspace ?? null);
        if (cancelled) return;
        if (result.kind !== "binary") throw new Error("file too large");
        const buffer = base64ToArrayBuffer(result.content);
        if (buffer.byteLength > MAX_OFFICE_PREVIEW_BYTES) {
          throw new Error("XLSX preview is limited to 20 MB.");
        }
        validateOfficeArchive(buffer, "XLSX");
        const { default: readXlsxFile } = await import("read-excel-file/browser");
        const workbook = await (readXlsxFile as any)(buffer);
        const preview = buildPreviewSheets(workbook as any);
        if (cancelled) return;
        setSheets(preview.sheets);
        setTruncated(preview.truncated);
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
  });

  const current = () => {
    const s = sheets();
    if (!s || s.length === 0) return null;
    return s[Math.min(activeSheet(), s.length - 1)];
  };

  return (
    <Switch>
      <Match when={loading() && !sheets() && !error()}>
        <PreviewMessage>Loading spreadsheet…</PreviewMessage>
      </Match>
      <Match when={error()}>
        {(message) => <PreviewMessage>{message()}</PreviewMessage>}
      </Match>
      <Match when={!current()}>
        <PreviewMessage>This workbook has no worksheets.</PreviewMessage>
      </Match>
      <Match when={true}>
        {() => {
          const cur = current()!;
          const limited = () => cur.truncated || truncated();
          return (
            <div class="flex h-full min-h-0 w-full flex-col bg-background">
              <div class="flex shrink-0 items-center justify-between gap-3 border-b border-border px-3 py-2 text-xs text-muted-foreground">
                <span>
                  {limited() ? `First ${cur.rows.length} rows` : `${cur.rows.length} rows`} · {cur.columns} columns
                  {limited() ? " · preview limited" : ""}
                </span>
                {sheets() && sheets()!.length > 1 && (
                  <Select
                    label="Worksheet"
                    class="max-w-56 text-foreground"
                    value={activeSheet()}
                    options={sheets()!.map((sheet, index) => ({ value: index, label: sheet.name }))}
                    onChange={setActiveSheet}
                  />
                )}
              </div>
              <div class="min-h-0 flex-1 overflow-auto">
                <table class="min-w-full border-separate border-spacing-0 text-left text-xs">
                  <tbody>
                    {cur.rows.map((row) => (
                      <tr>
                        {row.map((cell) => (
                          <td class="border-b border-r border-border px-2 py-1 align-top">
                            {String(cell ?? "")}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          );
        }}
      </Match>
    </Switch>
  );
}