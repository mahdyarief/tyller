import { type ChatItem_Serialize, commands } from "@/core/bindings";
import { Button } from "@/ui/button";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import type { WorkerSession } from "../WorkerPanel";

type MapItem = Extract<ChatItem_Serialize, { kind: "mindMap" }>;

function target(root: string | undefined, file: string) {
  if (!root || !/^[\p{L}\p{N}-]+\.mm\.md$/u.test(file)) return;
  return `${root.replace(/\/+$/, "")}/${file}`;
}

async function check(path?: string) {
  if (!path) return "Mind map unavailable";
  try {
    return (await commands.fsStat(path, null, true)).kind === "file" ? "" : "Mind map unavailable";
  } catch (error) {
    return /no such file|not found|os error 2\b|enoent/i.test(String(error))
      ? "File deleted" : "Mind map unavailable";
  }
}

export async function openCreatedMap(session: WorkerSession, file: string, current: () => boolean) {
  const path = target(session.props.worktreeRoot, file);
  if (path && !(await check(path)) && current() && target(session.props.worktreeRoot, file) === path)
    session.onOpenFile?.(path);
}

export default function MindMapCard(props: { item: MapItem; session?: WorkerSession }) {
  const [notice, setNotice] = createSignal("");
  const path = () => target(props.session?.props.worktreeRoot, props.item.file);
  let serial = 0;
  async function refresh(open = false) {
    const id = ++serial;
    const file = path();
    const reason = await check(file);
    if (id !== serial || file !== path()) return;
    setNotice(reason);
    if (open && file && !reason) props.session?.onOpenFile?.(file);
  }
  const recheck = () => void refresh();
  createEffect(path, recheck);
  window.addEventListener("focus", recheck);
  onCleanup(() => {
    serial++;
    window.removeEventListener("focus", recheck);
  });
  return (
    <div class="flex items-center gap-3 rounded-lg border border-koma-border bg-koma-panel p-3">
      <svg aria-hidden="true" class="size-6 shrink-0 text-koma-accent" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6">
        <path d="M5 12h5q2 0 2-2V7q0-2 2-2h4M10 12q2 0 2 2v3q0 2 2 2h4" />
        <circle cx="4" cy="12" r="2" /><circle cx="20" cy="5" r="2" /><circle cx="20" cy="19" r="2" />
      </svg>
      <div class="min-w-0 flex-1">
        <strong>Mind map · {props.item.title}</strong>
        <p class="mt-1 text-koma-dim">{notice() || props.item.file}</p>
      </div>
      <Show when={props.session?.onOpenFile && !notice()} fallback={
        <Button size="sm" variant="ghost" onClick={recheck}>Retry</Button>
      }>
        <Button size="sm" variant="outline" onClick={() => void refresh(true)}>Open</Button>
      </Show>
    </div>
  );
}
