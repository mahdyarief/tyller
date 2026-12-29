import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { FileButton } from "@/ui/file-button";
import { Select } from "@/ui/select";
import { ToggleGroup, ToggleGroupItem } from "@/ui/toggle-group";
import { createSignal, For, Show } from "solid-js";
import { errorText } from "../approveGroup";
import type { BoardRequests, BoardSpace } from "./boardRequests";
import { canAdd, createImport, SKIP, type Target } from "./importState";
import { saveTasks } from "./saveTasks";
import { countTasks, type ExportedSpace, type TransferFormat } from "./transfer";

const INVALID = {
  title: "the title is missing, too long (80 characters) or has line breaks",
  note: "the note is too long (240 characters) or has line breaks",
};
const SHOWN = 3;

/** What an import does in one Space, in words. */
function outcome({ reply, error, added }: Target) {
  if (error) return error;
  if (added !== undefined) return `Added ${countTasks(added)}.`;
  if (!reply) return "Checking…";
  if (reply.count > reply.room)
    return `${countTasks(reply.count)}, but only ${reply.room} more fit here. Close some tasks first or choose another Space.`;
  return [
    reply.count ? `${countTasks(reply.count)} to add` : "Nothing to add",
    reply.duplicates && `${reply.duplicates} already there`,
    reply.invalid.length && `${reply.invalid.length} not valid`,
  ]
    .filter(Boolean)
    .join(" · ");
}

/** Saves the tasks of the shown Spaces as a file, or adds tasks from one. */
export default function TransferDialog(props: {
  /** The Spaces the board shows and could read. */
  spaces: readonly BoardSpace[];
  /** How many shown Spaces could not be read. */
  unread: number;
  /** Where this person may add. */
  addable: readonly BoardSpace[];
  requests: Pick<BoardRequests, "everyTask" | "importTasks">;
  close: () => void;
}) {
  const [format, setFormat] = createSignal<TransferFormat>("csv");
  const [exporting, setExporting] = createSignal(false);
  const [saved, setSaved] = createSignal("");
  const [failed, setFailed] = createSignal("");
  const incoming = createImport(() => props.addable, props.requests);
  const scope = () =>
    props.spaces.length === 1 ? props.spaces[0].name : `${props.spaces.length} Spaces`;

  async function save() {
    setExporting(true);
    setSaved("");
    setFailed("");
    try {
      const read: ExportedSpace[] = [];
      for (const space of props.spaces)
        read.push({ space, tasks: await props.requests.everyTask(space) });
      const count = read.reduce((sum, { tasks }) => sum + tasks.length, 0);
      setSaved(`Saved ${countTasks(count)} to ${await saveTasks(format(), read)}.`);
    } catch (error) {
      setFailed(`Nothing was saved. ${errorText(error)}`);
    } finally {
      setExporting(false);
    }
  }

  const undecided = () => incoming.chosen().some((spaceId) => !spaceId);
  const adding = () =>
    incoming.targets().reduce(
      (sum, target) => sum + (canAdd(target) ? (target.reply?.count ?? 0) : 0),
      0,
    );
  const invalid = (target: Target) =>
    (target.reply?.invalid ?? [])
      .slice(0, SHOWN)
      .map(({ index, field }) => `Row ${target.rows[index]?.row}: ${INVALID[field]}.`);

  return (
    <Dialog
      title="Export or import tasks"
      onDismiss={() => props.close()}
      class="gap-4 [font-family:system-ui,sans-serif] sm:max-w-lg"
    >
      <section aria-label="Export" class="grid min-w-0 gap-2">
        <h3 class="font-semibold">Export</h3>
        <p class="break-words text-koma-dim">
          Every task of {scope()}, also the finished ones.
          <Show when={props.unread}>
            {" "}
            {props.unread === 1 ? "1 Space" : `${props.unread} Spaces`} could not be read and will be missing.
          </Show>
        </p>
        <div class="flex min-w-0 flex-wrap items-center gap-2">
          <ToggleGroup
            type="single"
            aria-label="File type"
            value={format()}
            onValueChange={(value) => value && setFormat(value as TransferFormat)}
          >
            <ToggleGroupItem value="csv">CSV</ToggleGroupItem>
            <ToggleGroupItem value="json">JSON</ToggleGroupItem>
          </ToggleGroup>
          <Button size="sm" disabled={exporting() || !props.spaces.length} onClick={() => void save()}>
            {exporting() ? "Exporting…" : "Export"}
          </Button>
        </div>
        <p role="status" class={saved() ? "break-words" : "sr-only"}>
          {saved()}
        </p>
        <Show when={failed()}>
          <p role="alert" class="break-words text-destructive">{failed()}</p>
        </Show>
      </section>
      <section
        aria-label="Import"
        class="grid min-w-0 gap-2 border-t border-koma-border pt-4"
      >
        <h3 class="font-semibold">Import</h3>
        <p class="text-koma-dim">
          Adds titles and notes as new planned tasks, whatever their status in the file. Nothing starts.
        </p>
        <Show
          when={props.addable.length}
          fallback={<p class="text-koma-dim">You cannot add tasks in any Space here.</p>}
        >
          <div class="flex min-w-0 items-center gap-2">
            <FileButton
              size="sm"
              variant="outline"
              accept=".csv,.json,text/csv,application/json"
              label="Task file"
              disabled={incoming.busy()}
              pick={([file]) => void incoming.open(file)}
            >
              Choose file
            </FileButton>
            <span class="min-w-0 truncate text-koma-dim">{incoming.file()?.name}</span>
          </div>
        </Show>
        <Show when={incoming.error()}>
          <p role="alert" class="break-words text-destructive">{incoming.error()}</p>
        </Show>
        <Show when={incoming.file()}>
          {(file) => (
            <>
              <Show when={!incoming.started()}>
                <ul class="grid min-w-0 gap-1.5" aria-label="Where the tasks go">
                  <For each={file().groups}>
                    {(group, at) => (
                      <li class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
                        <span class="min-w-0 flex-1 basis-40 break-words">
                          {group.name || "Without a Space:"}{" "}
                          <span class="text-koma-dim">{countTasks(group.rows.length)}</span>
                        </span>
                        <Select
                          label={`Space for the tasks of ${group.name || "no Space"}`}
                          class="min-w-0 max-w-full"
                          value={incoming.chosen()[at()] ?? ""}
                          options={[
                            { value: "", label: "Choose a Space", disabled: true },
                            ...props.addable.map(({ spaceId, name }) => ({ value: spaceId, label: name })),
                            { value: SKIP, label: "Do not import" },
                          ]}
                          disabled={incoming.busy()}
                          onChange={(spaceId) => incoming.choose(at(), spaceId)}
                        />
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
              <Show when={file().broken.length}>
                <p class="break-words text-koma-dim">
                  Left out, not readable: row {file().broken.slice(0, 5).join(", ")}
                  {file().broken.length > 5 ? ` and ${file().broken.length - 5} more` : ""}.
                </p>
              </Show>
              <ul class="grid min-w-0 gap-2" aria-label="What is added" aria-live="polite">
                <For each={incoming.targets()} keyed={(target) => target.space.key}>
                  {(target) => (
                    <li
                      class={
                        target().error || (target().reply?.count ?? 0) > (target().reply?.room ?? 0)
                          ? "break-words text-destructive"
                          : "break-words"
                      }
                    >
                      <span class="font-medium">{target().space.name}:</span> {outcome(target())}
                      <For each={invalid(target())}>
                        {(line) => <p class="text-koma-dim">{line}</p>}
                      </For>
                    </li>
                  )}
                </For>
              </ul>
              <Show when={adding() || !incoming.started()}>
                <Button
                  size="sm"
                  class="justify-self-end"
                  disabled={incoming.busy() || undecided() || !adding()}
                  onClick={() => void incoming.apply()}
                >
                  {adding() ? `Import ${countTasks(adding())}` : "Import"}
                </Button>
              </Show>
            </>
          )}
        </Show>
      </section>
    </Dialog>
  );
}
