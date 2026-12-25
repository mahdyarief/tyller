import { commands, type WorkspaceEnv } from "@/core/commands";
import { openPinnedEditor } from "@/features/panes";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/Icon";
import { Input } from "@/ui/input";
import { File02Icon } from "@hugeicons/core-free-icons";
import { createSignal, Show } from "solid-js";

export function NewFileDialog(props: {
  root: string | null;
  spaceId: string;
  env: WorkspaceEnv;
  dismiss(): void;
}) {
  let input!: HTMLInputElement;
  let submitting = false;
  let created: { path: string; spaceId: string } | undefined;
  const [error, setError] = createSignal("");
  const [typed, setTyped] = createSignal("untitled.txt");
  const target = (root: string, name: string) =>
    /^(?:[\\/]|[a-z]:[\\/])/i.test(name)
      ? name
      : `${root.replace(/[\\/]+$/, "")}/${name}`;
  async function create(event: SubmitEvent) {
    event.preventDefault();
    if (submitting) return;
    const name = input.value.trim();
    if (!props.root || !name || name.includes("..")) {
      setError(
        !props.root
          ? "No workspace root"
          : !name
            ? "Name is required"
            : "Path must be relative",
      );
      return;
    }
    const path = target(props.root, name);
    const { spaceId, root, env } = props;
    submitting = true;
    try {
      if (created?.path !== path || created.spaceId !== spaceId) {
        await commands.fsCreateFile(path, env);
        created = { path, spaceId };
      }
      await openPinnedEditor(spaceId, root, env, path);
      props.dismiss();
    } catch (reason) {
      setError(String(reason));
    } finally {
      submitting = false;
    }
  }
  return (
    <Dialog
      title={
        <>
          <Icon icon={File02Icon} size={16} strokeWidth={1.75} />
          New file
        </>
      }
      titleClass="flex gap-1.75"
      description="Filename (relative to workspace root). The extension determines the language mode."
      onDismiss={props.dismiss}
      initialFocus={() => {
        input.setSelectionRange(0, 8);
        return input;
      }}
    >
      <form onSubmit={create} class="flex min-w-0 flex-col gap-6">
        <Input
          id="shell-filename"
          aria-label="Filename"
          placeholder="example.ts"
          ref={input}
          value="untitled.txt"
          onInput={(event) => {
            setTyped(event.currentTarget.value.trim());
            setError("");
          }}
        />
        <Show
          when={error()}
          fallback={
            <div class="truncate text-xs text-muted-foreground">
              {props.root ? target(props.root, typed() || "…") : "—"}
            </div>
          }
        >
          <div role="status" class="text-xs text-destructive">
            {error()}
          </div>
        </Show>
        <div class="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={props.dismiss}>
            Cancel
          </Button>
          <Button type="submit">Create</Button>
        </div>
      </form>
    </Dialog>
  );
}
