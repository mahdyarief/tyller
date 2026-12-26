import {
  Delete02Icon,
  Edit02Icon,
  UserMultiple02Icon,
} from "@hugeicons/core-free-icons";
import { RowActions } from "../RowActions";
import { Button } from "@/ui/button";
import { For } from "solid-js";
import { CARD } from "../SettingsForm";
import { summary, type View } from "./mcpTools";
import {
  differences,
  fileLabel,
  type ToolGroup,
  type ToolRow,
  type ToolTarget,
} from "./tools";

export function ToolComparison(props: {
  group: ToolGroup;
  targets: ToolTarget[];
  onView: (view: View) => void;
}) {
  const fields = differences(props.group.variants);
  const target = (id: string) => props.targets.find((t) => t.id === id);
  return (
    <div class="flex min-w-0 flex-col gap-3 text-xs break-words">
      <p>
        {fields.length
          ? `Different settings · ${fields.join(", ")}.`
          : "Hidden settings differ. Check the agent files."}
      </p>
      <div class={CARD}>
        <For each={props.group.variants}>
          {(row) => {
            const readers = row.agents
              .map((id) => target(id)?.label ?? id)
              .join(", ");
            return (
              <section class="flex flex-col gap-2 p-3">
                <For each={row.agents}>
                  {(id) => (
                    <p>
                      {target(id)?.label ?? id} · {fileLabel(target(id)?.file)}
                    </p>
                  )}
                </For>
                <code class="whitespace-pre-wrap text-[11px]">
                  {summary(row.entry)}
                </code>
                <div class="flex flex-wrap gap-2">
                  <Button
                    type="button"
                    variant="outline"
                    aria-label={`Apply to selected agents from ${readers}`}
                    onClick={() => props.onView({ kind: "apply", row })}
                  >
                    Apply to selected agents
                  </Button>
                  <ToolActions
                    label={readers}
                    row={row}
                    onView={props.onView}
                  />
                </div>
              </section>
            );
          }}
        </For>
      </div>
    </div>
  );
}

export function ToolActions(props: {
  row: ToolRow;
  onView: (view: View) => void;
  label: string;
}) {
  return (
    <RowActions
      always
      label={props.label}
      actions={[
        {
          label: "Edit",
          icon: Edit02Icon,
          select: () => props.onView({ kind: "edit", row: props.row }),
        },
        {
          label: "Agents",
          icon: UserMultiple02Icon,
          select: () => props.onView({ kind: "agents", row: props.row }),
        },
        {
          label: "Remove",
          icon: Delete02Icon,
          destructive: true,
          select: () => props.onView({ kind: "remove", row: props.row }),
        },
      ]}
    />
  );
}
