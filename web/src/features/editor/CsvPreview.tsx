import { parseDelimitedPreview } from "@/features/editor/lib/csvPreview";
import { createMemo, Show } from "solid-js";

type Props = {
  content: string;
  delimiter: "," | ";" | "\t";
  onEdit?: () => void;
  editLabel?: string;
  partialOf?: string;
};

export function csvSummary(
  dataRows: number,
  columns: number,
  truncated: boolean,
  partialOf?: string,
): string {
  const rows =
    truncated || partialOf
      ? `First ${dataRows} rows`
      : `${dataRows} ${dataRows === 1 ? "row" : "rows"}`;
  const tail = partialOf ? ` · of a ${partialOf} file` : "";
  return `${rows} · ${columns} columns${tail}`;
}

export function CsvPreview(props: Props) {
  const preview = createMemo(() => parseDelimitedPreview(props.content, props.delimiter));
  const header = () => preview().rows[0] ?? [];
  const body = () => preview().rows.slice(1);

  return (
    <div class="flex h-full min-h-0 w-full flex-col bg-background">
      <div class="flex shrink-0 items-center justify-between border-b border-border px-3 py-2 text-xs text-muted-foreground">
        <span>
          {csvSummary(
            body().length,
            preview().columns,
            preview().truncated,
            props.partialOf,
          )}
        </span>
        <Show when={props.onEdit}>
          {(open) => (
            <button
              type="button"
              onClick={() => open()()}
              class="rounded-md border border-border px-2 py-1 text-foreground hover:bg-accent"
            >
              {props.editLabel ?? "Edit as text"}
            </button>
          )}
        </Show>
      </div>
      <div class="min-h-0 flex-1 overflow-auto">
        <table class="min-w-full border-separate border-spacing-0 text-left text-xs">
          <thead class="sticky top-0 z-[1] bg-muted text-foreground">
            <tr>
              {header()
                .slice(0, preview().columns)
                .map((cell) => (
                  <th
                    scope="col"
                    class="max-w-[28rem] whitespace-pre-wrap border-b border-r border-border px-3 py-2 font-semibold"
                  >
                    {cell}
                  </th>
                ))}
            </tr>
          </thead>
          <tbody>
            {body().map((row) => (
              <tr class="even:bg-muted/30">
                {Array.from({ length: preview().columns }, (_, columnIndex) => (
                  <td class="select-text max-w-[28rem] whitespace-pre-wrap border-b border-r border-border/70 px-3 py-1.5 align-top text-foreground">
                    {row[columnIndex] ?? ""}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

