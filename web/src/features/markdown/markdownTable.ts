import { commands } from "@/core/commands";
import { writeClipboardText } from "@/core/textClipboard";
import { isRemoteRuntime } from "@/lib/remoteRuntime";
import { toast } from "@/ui/toast";
import { isTauri } from "@tauri-apps/api/core";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { downloadText, writePngClipboard } from "./lib/pngClipboard";
import {
  type ExportKind,
  exportBaseName,
  exportFileName,
  splitDir,
} from "./lib/tableExport";
import { drawTableToPngBlob } from "./lib/tableImageDraw";
import { downloadBlob } from "./markdownDownloads";
import { previewIcon } from "./markdownIcons";

type Format = "Markdown" | "CSV" | "TSV";

function alignOf(cell: Element): "left" | "center" | "right" {
  const attr = (cell.getAttribute("align") ?? "").toLowerCase();
  const style = (cell.getAttribute("style") ?? "").toLowerCase();
  if (
    attr === "center" ||
    style.includes("text-align:center") ||
    style.includes("text-align: center")
  )
    return "center";
  if (
    attr === "right" ||
    style.includes("text-align:right") ||
    style.includes("text-align: right")
  )
    return "right";
  return "left";
}

function tableData(table: HTMLTableElement) {
  const rows = Array.from(table.rows).map((row) =>
    Array.from(row.cells, (cell) => cell.textContent?.trim() ?? ""),
  );
  const headers = rows[0] ?? [];
  const body = rows.slice(1);
  const aligns = Array.from(table.rows[0]?.cells ?? []).map(alignOf);
  return { headers, rows: body, aligns };
}

function serialize(table: HTMLTableElement, format: Format) {
  const allRows = Array.from(table.rows, (row) =>
    Array.from(row.cells, (cell) => cell.textContent?.trim() ?? ""),
  );
  if (format === "CSV") {
    return allRows
      .map((row) =>
        row
          .map((cell) =>
            /[",\r\n]/.test(cell) ? `"${cell.replace(/"/g, '""')}"` : cell,
          )
          .join(","),
      )
      .join("\n");
  }
  if (format === "TSV") {
    return allRows
      .map((row) =>
        row.map((cell) => cell.replace(/[\t\r\n]+/g, " ")).join("\t"),
      )
      .join("\n");
  }
  const header = allRows[0];
  if (!header) return "";
  const aligns = (
    table.rows[0]
      ? Array.from(table.rows[0].cells, (cell) => {
          const a = cell.style.textAlign || cell.getAttribute("align");
          return a === "center" || a === "right" ? a : "left";
        })
      : []
  ) as ("left" | "center" | "right")[];
  const separator = header.map((_, i) =>
    aligns[i] === "center" ? ":---:" : aligns[i] === "right" ? "---:" : "---",
  );
  const rows = [...allRows];
  rows.splice(1, 0, separator);
  return rows
    .map(
      (row) =>
        `| ${row.map((cell) => cell.replace(/\|/g, "\\|").replace(/\n/g, " ")).join(" | ")} |`,
    )
    .join("\n");
}

export function exportTable(table: HTMLTableElement) {
  const copy = table.cloneNode(true) as HTMLTableElement;
  for (const image of copy.querySelectorAll("img"))
    image.removeAttribute("src");
  for (const control of copy.querySelectorAll(
    "[hidden], .markdown-table-action, .markdown-image-download",
  ))
    control.remove();
  return copy;
}

function setOpenState(trigger: HTMLElement, menu: HTMLElement, open: boolean) {
  trigger.setAttribute("aria-expanded", String(open));
  menu.hidden = !open;
}

function formatMenu(
  label: string,
  iconNode: Node,
  items: { label: string; value: string }[],
  select: (value: string) => Promise<void> | void,
  signal: AbortSignal,
) {
  const wrapper = document.createElement("div");
  wrapper.className = "markdown-table-menu";
  const trigger = document.createElement("button");
  trigger.type = "button";
  trigger.className =
    "flex items-center gap-1 rounded-md px-1.5 py-1 text-[11px] text-muted-foreground hover:text-foreground disabled:opacity-40";
  trigger.title = label;
  trigger.setAttribute("aria-label", label);
  trigger.append(
    iconNode.cloneNode(true),
    document.createTextNode(label === "Copy table" ? " Copy" : " Download"),
  );
  const menu = document.createElement("div");
  menu.className = "markdown-table-formats";
  menu.hidden = true;
  let open = false;
  function close() {
    open = false;
    setOpenState(trigger, menu, false);
    document.removeEventListener("pointerdown", dismissOutside);
    document.removeEventListener("keydown", dismissOnEscape, true);
  }
  function dismissOutside(event: PointerEvent) {
    if (!event.composedPath().includes(wrapper)) close();
  }
  function dismissOnEscape(event: KeyboardEvent) {
    if (event.key !== "Escape") return;
    close();
    trigger.focus();
    event.preventDefault();
    event.stopPropagation();
  }
  trigger.addEventListener("click", () => {
    open = !open;
    setOpenState(trigger, menu, open);
    if (open) {
      document.addEventListener("pointerdown", dismissOutside, { signal });
      document.addEventListener("keydown", dismissOnEscape, {
        capture: true,
        signal,
      });
    } else {
      document.removeEventListener("pointerdown", dismissOutside);
      document.removeEventListener("keydown", dismissOnEscape, true);
    }
  });
  for (const item of items) {
    const option = document.createElement("button");
    option.type = "button";
    option.className = "markdown-table-action";
    option.textContent = item.label;
    option.title = `${label} as ${item.label}`;
    option.setAttribute("aria-label", `${label} as ${item.label}`);
    option.addEventListener("click", async () => {
      try {
        await select(item.value);
        close();
        if (!signal.aborted) trigger.focus();
      } catch (error) {
        toast.error("Table export failed", {
          description: error instanceof Error ? error.message : String(error),
        });
      }
    });
    menu.append(option);
  }
  wrapper.append(trigger, menu);
  return wrapper;
}

export function wrapMarkdownTable(
  table: HTMLTableElement,
  signal: AbortSignal,
  docPath = "",
  tableIndex = 1,
) {
  const wrapper = document.createElement("div");
  wrapper.className =
    "markdown-table";
  wrapper.setAttribute("data-streamdown", "table-wrapper");
  const viewport = document.createElement("div");
  viewport.className = "markdown-table-viewport";
  viewport.append(table);

  const controls = document.createElement("div");
  controls.className = "flex items-center justify-end gap-1";

  const copy = formatMenu(
    "Copy table",
    previewIcon("copy"),
    [
      { label: "Markdown", value: "md" },
      { label: "CSV", value: "csv" },
      { label: "TSV", value: "tsv" },
      { label: "PNG", value: "png" },
    ],
    async (value) => {
      const exported = exportTable(table);
      if (value === "md" || value === "csv" || value === "tsv") {
        const fmt =
          value === "md" ? "Markdown" : value === "csv" ? "CSV" : "TSV";
        const serialized = serialize(exported, fmt as Format);
        if (!serialized) throw new Error("Nothing to copy");
        try {
          const clipboard = navigator.clipboard as Clipboard | undefined;
          if (clipboard?.write && typeof ClipboardItem !== "undefined") {
            const html = `<table>${exported.innerHTML}</table>`;
            const item = new ClipboardItem({
              "text/plain": new Blob([serialized], { type: "text/plain" }),
              "text/html": new Blob([html], { type: "text/html" }),
            });
            // The rich copy waits its turn among the copies of this window.
            await writeClipboardText(serialized, {
              write: () => clipboard.write([item]),
            });
          } else {
            await writeClipboardText(serialized);
          }
        } catch {
          await writeClipboardText(serialized);
        }
        toast.success(
          value === "csv"
            ? "Copied as CSV"
            : value === "tsv"
              ? "Copied as TSV"
              : "Copied as Markdown",
        );
        return;
      }
      const blob = await drawTableToPngBlob(tableData(table));
      try {
        await writePngClipboard(blob);
        toast.success("Copied as PNG");
      } catch (error) {
        downloadBlob(blob, exportFileName(docPath, tableIndex, "png"));
        toast(`Copied as PNG is not available here — downloaded instead`, {
          description: error instanceof Error ? error.message : String(error),
        });
      }
    },
    signal,
  );

  const download = formatMenu(
    "Download table",
    previewIcon("download"),
    [
      { label: "CSV", value: "csv" },
      { label: "Markdown", value: "md" },
      { label: "PNG", value: "png" },
    ],
    async (value) => {
      const kind = value as ExportKind;
      const filename = exportFileName(docPath, tableIndex, kind);
      const exported = exportTable(table);
      const tauri = isTauri() && !isRemoteRuntime();
      if (!tauri) {
        if (kind === "png") {
          downloadBlob(await drawTableToPngBlob(tableData(table)), filename);
        } else if (kind === "csv") {
          downloadText(
            `\uFEFF${serialize(exported, "CSV")}`,
            filename,
            "text/csv;charset=utf-8",
          );
        } else {
          downloadText(
            serialize(exported, "Markdown"),
            filename,
            "text/markdown;charset=utf-8",
          );
        }
        toast.success(`Downloaded ${filename}`);
        return;
      }
      const { dir } = splitDir(docPath);
      const ext = kind === "csv" ? "csv" : kind === "md" ? "md" : "png";
      const base = exportBaseName(docPath, tableIndex);
      const exists = async (name: string) => {
        try {
          await commands.fsStat(dir + name, null, true);
          return true;
        } catch {
          return false;
        }
      };
      const plain = `${base}.${ext}`;
      let candidate = plain;
      if (await exists(plain)) {
        for (let suffix = 2; suffix < 10000; suffix += 1) {
          const c = `${base} (${suffix}).${ext}`;
          if (!(await exists(c))) {
            candidate = c;
            break;
          }
        }
      }
      const target = dir + candidate;
      if (kind === "png") {
        const blob = await drawTableToPngBlob(tableData(table));
        const bytes = Array.from(new Uint8Array(await blob.arrayBuffer()));
        await commands.fsSaveExport(dir, target, bytes, null);
      } else {
        const body =
          kind === "csv"
            ? `\uFEFF${serialize(exported, "CSV")}`
            : serialize(exported, "Markdown");
        await commands.fsWriteFile(target, body, null, "markdown-export");
      }
      toast.success(`Saved ${candidate}`, {
        action: {
          label: "Reveal",
          onClick: () => {
            void revealItemInDir(target).catch(() => {});
          },
        },
      });
    },
    signal,
  );

  controls.append(copy, download);
  wrapper.append(controls, viewport);
  return wrapper;
}
