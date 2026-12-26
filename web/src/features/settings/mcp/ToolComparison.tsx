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
  const labels = differences(props.group.variants).map((field) =>
    field === "other options"
      ? "a hidden option differs"
      : `${field} differ${field.endsWith("s") ? "" : "s"}`,
  );
  return (
    <div class="space-y-3 text-xs break-words">
      <p>
        {labels.length
          ? `Different settings · ${labels.join(", ")}.`
          : "Check files."}
      </p>
      <div class={CARD}>
        <For each={props.group.variants}>
          {(row) => {
            const targets = row.agents.map((id) =>
              props.targets.find((t) => t.id === id),
            );
            const readers = targets.map((t) => t?.label).join(", ");
            return (
              <section class="space-y-2 p-3">
                <p class="whitespace-pre-line">
                  {targets
                    .map((t) => `${t?.label} · ${fileLabel(t?.file)}`)
                    .join("\n")}
                </p>
                <code class="whitespace-pre-wrap">{summary(row.entry)}</code>
                <div class="flex flex-wrap gap-2">
                  <Button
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
