import { Icon } from "@/ui/icon";
import { Alert02Icon, CancelCircleIcon } from "@hugeicons/core-free-icons";
import { createMemo, For, Show } from "solid-js";
import { diagnosticsByPath } from "./lib/diagnosticsStore";

function basename(path: string): string {
  const clean = path.replace(/[\\/]+$/, "");
  const idx = Math.max(clean.lastIndexOf("/"), clean.lastIndexOf("\\"));
  return idx >= 0 ? clean.slice(idx + 1) : clean;
}

/** The sidebar's Problems panel: every open file's errors and warnings. */
export function ProblemsPanel(props: { onOpenAt: (path: string, line: number) => void }) {
  const groups = createMemo(() =>
    Object.entries(diagnosticsByPath())
      .filter(([, c]) => c.items.length || c.errors || c.warnings)
      .map(([path, c]) => ({
        path,
        errors: c.errors,
        warnings: c.warnings,
        items: c.items.filter((i) => i.severity !== "info"),
      }))
      .sort(
        (a, b) =>
          b.errors - a.errors || b.warnings - a.warnings || a.path.localeCompare(b.path),
      ),
  );
  return (
    <Show
      when={groups().length}
      fallback={
        <div class="flex h-full min-h-0 flex-col items-center justify-center gap-2 text-center text-[11px] text-muted-foreground">
          <Icon icon={CancelCircleIcon} size={22} strokeWidth={1.5} class="opacity-40" />
          <span>No problems detected</span>
        </div>
      }
    >
      <div class="tyller-visible-scrollbar h-full min-h-0 overflow-auto px-1.5 py-1 text-[11px]">
        <For each={groups()}>
          {(group) => (
            <div class="mb-1">
              <div class="flex items-center gap-1.5 rounded px-1 py-0.5 font-medium text-foreground/90">
                <span class="truncate">{basename(group.path)}</span>
                <span class="shrink-0 truncate text-[10px] font-normal text-muted-foreground/80">
                  {group.path}
                </span>
              </div>
              <For each={group.items}>
                {(item) => (
                  <button
                    type="button"
                    onClick={() => props.onOpenAt(group.path, item.line)}
                    class="flex w-full items-start gap-1.5 rounded-md px-2 py-1 text-left text-muted-foreground outline-none transition-colors hover:bg-foreground/[0.05] focus-visible:bg-foreground/[0.06] focus-visible:ring-1 focus-visible:ring-primary/40"
                  >
                    <Icon
                      icon={item.severity === "error" ? CancelCircleIcon : Alert02Icon}
                      size={12}
                      strokeWidth={2}
                      class={
                        item.severity === "error"
                          ? "mt-0.5 shrink-0 text-destructive"
                          : "mt-0.5 shrink-0 text-amber-700 dark:text-amber-400"
                      }
                    />
                    <span class="min-w-0 flex-1">
                      <span class="line-clamp-2 leading-snug">{item.message}</span>
                      <span class="block text-[10px] tabular-nums text-muted-foreground/70">
                        Line {item.line}:{item.column}
                      </span>
                    </span>
                  </button>
                )}
              </For>
            </div>
          )}
        </For>
      </div>
    </Show>
  );
}
