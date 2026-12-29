import type { ChatAction, ChatReply_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { createSignal, Show } from "solid-js";

export function StorageWarning(props: {
  local: boolean;
  disabled: boolean;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  notify: (text: string) => void;
}) {
  const [saving, setSaving] = createSignal(false);
  async function archive() {
    if (saving()) return;
    setSaving(true);
    try {
      const result = await props.request({ kind: "archive" });
      if (result.kind !== "archived") throw Error();
      props.notify(`Saved a private copy in ${result.path}`);
    } catch {
      props.notify("Could not archive this chat.");
    } finally {
      setSaving(false);
    }
  }
  return (
    <div class="mx-auto flex w-full max-w-3xl flex-wrap items-center gap-2">
      <p role="alert">Chat storage is nearly full.</p>
      <Show when={props.local}>
        <Button variant="outline" disabled={props.disabled || saving()} onClick={() => void archive()}>
          Archive a local copy
        </Button>
      </Show>
    </div>
  );
}
