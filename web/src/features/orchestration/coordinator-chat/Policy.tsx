import type {
  ChatAction,
  ChatItem_Serialize,
  ChatReply_Serialize,
  ChatSnapshot_Serialize,
} from "@/core/bindings";
import { Select } from "@/ui/select";
import { Button } from "@/ui/button";
import { createEffect, createSignal, For, Show, onCleanup } from "solid-js";

type Edit = Extract<ChatAction, { kind: "policy" }>["edit"];
type Row = Extract<ChatReply_Serialize, { kind: "policy" }>["rows"][number];
const field =
  "min-w-0 rounded border border-koma-border bg-transparent px-2 py-1";
const programs = [
  "make",
  "cmake",
  "ctest",
  "ninja",
  "pytest",
  "eslint",
  "cargo",
  "npm",
];

export function directTitle(item: ChatItem_Serialize) {
  if (
    item.kind !== "tool" ||
    !["file_read", "file_write", "recipe_run"].includes(item.name)
  )
    return;
  return item.name === "recipe_run"
    ? "Recipe"
    : item.name === "file_read"
      ? "File read"
      : "File replacement";
}

export function PolicyPanel(props: {
  snapshot: ChatSnapshot_Serialize;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
}) {
  const [rows, setRows] = createSignal<Row[]>([]);
  const [available, setAvailable] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [message, setMessage] = createSignal("");
  const [program, setProgram] = createSignal("/usr/bin/make");
  const [recipe, setRecipe] = createSignal(false);
  const [open, setOpen] = createSignal(false);
  const [now, setNow] = createSignal(Date.now());
  let sequence = 0;
  let received = 0;
  const generation = () => props.snapshot.change.generation;
  async function send(edit: Edit) {
    if (busy()) return;
    const serial = ++sequence;
    const current = generation();
    setBusy(edit.kind !== "list");
    try {
      const reply = await props.request({
        kind: "policy",
        generation: current,
        edit,
      });
      if (serial !== sequence || current !== generation()) return;
      if (reply.kind !== "policy") throw Error();
      received = Date.now();
      setNow(received);
      setAvailable(!reply.unavailable);
      setRows(reply.unavailable ? [] : reply.rows);
      setMessage(reply.unavailable ?? "");
    } catch (error) {
      if (serial !== sequence) return;
      setMessage(
        String(error).includes("not available on this platform")
          ? "Direct actions are not available on this platform."
          : "Could not update permissions. Check access, expiry and paths.",
      );
    } finally {
      if (sequence === serial) setBusy(false);
    }
  }
  const list = () => void send({ kind: "list" });
  createEffect(generation, () => {
    sequence++;
    setRows([]);
    setAvailable(false);
    setBusy(false);
    setMessage("");
    if (open()) list();
  });
  createEffect(
    () =>
      props.snapshot.page.records.filter((r) => r.item.kind === "tool").at(-1)
        ?.seq,
    (seq) => {
      if (seq) list();
    },
  );
  createEffect(
    () => rows().length > 0,
    (active) => {
      if (!active) return;
      const timer = setInterval(() => setNow(Date.now()), 1000);
      onCleanup(() => clearInterval(timer));
    },
  );
  const remaining = (row: Row) =>
    row.remaining - Math.floor((now() - received) / 1000);
  const visible = () => rows().filter((row) => remaining(row) > 0);
  function submit(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault();
    if (!available()) return;
    const form = new FormData(event.currentTarget);
    const get = (name: string) => String(form.get(name) ?? "").trim();
    const minutes = Number(get("minutes"));
    const path = get("path");
    void send(
      recipe()
        ? {
            kind: "recipe",
            name: get("name"),
            program: program(),
            args: get("args").split(/\s+/).filter(Boolean),
            seconds: Number(get("seconds")),
            cwd: path,
            automatic: form.has("automatic"),
            minutes,
          }
        : { kind: "files", path, minutes },
    );
  }
  return (
    <section aria-label="Direct actions" class="grid min-w-0 gap-2">
      <For each={visible().filter((row) => row.pending)}>
        {(row) => (
          <fieldset
            class="grid min-w-0 gap-2 rounded border border-koma-border p-3"
            aria-label="Approval request"
          >
            <strong>Allow this action? · {remaining(row)}s left</strong>
            <pre class="max-h-48 overflow-auto whitespace-pre-wrap [overflow-wrap:anywhere]">
              {row.detail}
            </pre>
            <div class="flex flex-wrap gap-2">
              <Button
                disabled={busy() || !props.snapshot.canAssign}
                onClick={() =>
                  void send({ kind: "decide", id: row.id, choice: "once" })
                }
              >
                Allow once
              </Button>
              <Show when={row.task != null}>
                <Button
                  variant="outline"
                  disabled={busy() || !props.snapshot.canAssign}
                  onClick={() =>
                    void send({ kind: "decide", id: row.id, choice: "task" })
                  }
                >
                  Allow for this task (10 min)
                </Button>
              </Show>
              <Button
                variant="outline"
                disabled={busy() || !props.snapshot.canAssign}
                onClick={() =>
                  void send({ kind: "decide", id: row.id, choice: "deny" })
                }
              >
                Deny
              </Button>
            </div>
          </fieldset>
        )}
      </For>
      <details
        onToggle={(event) => {
          setOpen(event.currentTarget.open);
          if (event.currentTarget.open) list();
        }}
      >
        <summary class="cursor-pointer">Direct action permissions</summary>
        <Show when={available()}>
          <p>
            Coordination only by default. Permissions expire on engine switch,
            deactivation or restart. Project scripts can read and print copied
            files. The engine can quote results in shared chat. File edits may
            affect commands you run later. Never include secrets.
          </p>
          <For each={visible().filter((row) => !row.pending)}>
            {(row) => (
              <div class="my-2 flex flex-wrap items-center gap-2 [overflow-wrap:anywhere]">
                <span>
                  {row.detail} · {remaining(row)}s left
                </span>
                <Button
                  variant="outline"
                  disabled={busy()}
                  onClick={() => void send({ kind: "remove", id: row.id })}
                >
                  Revoke
                </Button>
              </div>
            )}
          </For>
          <form onSubmit={submit} class="mt-2 grid min-w-0 gap-2">
            <fieldset class="flex flex-wrap gap-2">
              <legend>Grant type</legend>
              <label>
                <input
                  type="radio"
                  name="grant"
                  checked={!recipe()}
                  onChange={() => setRecipe(false)}
                />{" "}
                Read and replace existing files
              </label>
              <label>
                <input
                  type="radio"
                  name="grant"
                  checked={recipe()}
                  onChange={() => setRecipe(true)}
                />{" "}
                Named recipe
              </label>
            </fieldset>
            <input
              class={field}
              required
              name="path"
              aria-label="Space-relative path"
              placeholder={
                recipe()
                  ? "Working directory (. for Space root)"
                  : "File or folder (. for entire Space)"
              }
            />
            <Show when={recipe()}>
              <input
                class={field}
                required
                name="name"
                aria-label="Recipe name"
                placeholder="Recipe name"
              />
              <Select
                label="Program"
                value={program()}
                options={programs.map((name) => ({
                  label: `/usr/bin/${name}`,
                  value: `/usr/bin/${name}`,
                }))}
                onChange={(value) => setProgram(value)}
              />
              <input
                class={field}
                name="args"
                aria-label="Fixed arguments"
                placeholder="Space-separated arguments, no quotes"
              />
              <label>
                Timeout (seconds){" "}
                <input
                  class={field}
                  type="number"
                  name="seconds"
                  min="1"
                  max="60"
                  required
                  value="30"
                />
              </label>
              <p>
                Runs offline in a read-only copy of this directory. Hidden
                files, dependencies in node_modules and target are excluded.
              </p>
              <label>
                <input type="checkbox" name="automatic" /> Allow without asking
                until expiry
              </label>
            </Show>
            <label>
              Expires in minutes{" "}
              <input
                class={field}
                type="number"
                name="minutes"
                min="1"
                max="60"
                required
                value="10"
              />
            </label>
            <Button type="submit" disabled={busy() || props.snapshot.readOnly}>
              {recipe() ? "Add recipe" : "Grant file access"}
            </Button>
          </form>
        </Show>
      </details>
      <Show when={message()}>
        <p role="alert">{message()}</p>
      </Show>
    </section>
  );
}
