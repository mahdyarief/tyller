import type { Tab_Serialize } from "@/core/commands";
import { toast } from "@/ui/toast";

type Snapshot = { text: string; version: object };
const readers = new Map<number, () => Snapshot | undefined>();
export function selectionReader(id: number, read: () => Snapshot | undefined) {
  readers.set(id, read);
  return () => {
    if (readers.get(id) === read) readers.delete(id);
  };
}
export type ToolView = {
  space: string;
  tabs: readonly Tab_Serialize[];
  active?: number;
  secondary: number | null;
  ratio: number;
  focus: (id: number) => Promise<unknown>;
  split: (id: number | null) => void;
  resize: (ratio: number) => void;
};
const deny = () => ({
  ok: false as const,
  error: { code: "permission_denied", message: "Workspace action unavailable" },
});
const ok = (result: import("@/core/bindings").Value) => ({ ok: true as const, result });
let pending = false;
let lastStatus = 0;
export async function workspaceTool(
  view: () => ToolView | undefined,
  space: string,
  caller: number | null,
  method: string,
  args: { message?: string; action?: string; tabId?: number; percent?: number },
) {
  const v = view();
  if (!v || v.space !== space) return deny();
  const terminals = v.tabs.filter((t) => t.kind === "terminal" && !t.private);
  if (!terminals.some((t) => t.id === caller)) return deny();
  if (method === "list_terminals")
    return ok(
      terminals.map((t) => ({
        tabId: t.id,
        title: t.title.replace(/[\u0000-\u001f\u007f]/g, "").slice(0, 80),
        paneId: t.kind === "terminal" ? t.activeLeafId : null,
        status: t.cold ? "cold" : "open",
        position:
          t.id === v.active
            ? "primary"
            : t.id === v.secondary
              ? "secondary"
              : "background",
      })),
    );
  if (method === "notify") {
    const now = Date.now();
    if (now - lastStatus < 1500) return ok({ coalesced: true });
    lastStatus = now;
    toast("Terminal " + caller, {
      id: "status-" + space,
      description: args.message,
    });
    return ok({ coalesced: false });
  }
  if (method === "get_selection") {
    const tab = v.tabs.find((t) => t.kind === "editor" && t.id === v.active);
    if (!tab || pending || !document.hasFocus()) return deny();
    const read = readers.get(tab.id);
    const snapshot = read?.();
    if (
      !snapshot?.text ||
      new TextEncoder().encode(snapshot.text).length > 8192
    )
      return deny();
    pending = true;
    return new Promise<ReturnType<typeof deny> | ReturnType<typeof ok>>(
      (resolve) => {
        let done = false;
        const finish = (share = false) => {
          if (done) return;
          done = true;
          pending = false;
          clearTimeout(timer);
          const current = view();
          const valid =
            share &&
            document.hasFocus() &&
            current?.space === space &&
            current.active === tab.id &&
            current.tabs.some(
              (t) => t.id === caller && t.kind === "terminal" && !t.private,
            ) &&
            readers.get(tab.id) === read &&
            read?.()?.version === snapshot.version;
          resolve(valid ? ok({ text: snapshot.text }) : deny());
        };
        const timer = setTimeout(() => finish(), 4200);
        toast("Share this selection with terminal " + caller + "?", {
          description: tab.title + " · " + snapshot.text.length + " characters",
          duration: 4000,
          action: { label: "Share once", onClick: () => finish(true) },
          cancel: { label: "Deny", onClick: () => finish() },
          onDismiss: () => finish(),
          onAutoClose: () => finish(),
        });
      },
    );
  }
  if (
    method !== "manage_layout" ||
    v.active !== caller ||
    (v.secondary !== null && !terminals.some((t) => t.id === v.secondary))
  )
    return deny();
  const target = terminals.find((t) => t.id === args.tabId && !t.cold);
  switch (args.action) {
    case "focus":
      if (!target) return deny();
      await v.focus(target.id);
      break;
    case "split":
      if (
        !target ||
        target.id === caller ||
        (v.secondary !== null && v.secondary !== target.id)
      )
        return deny();
      v.split(target.id);
      break;
    case "resize":
      if (
        !v.secondary ||
        !args.percent ||
        args.percent < 20 ||
        args.percent > 80
      )
        return deny();
      v.resize(args.percent / 100);
      break;
    case "restore":
      v.split(null);
      v.resize(0.5);
      break;
    default:
      return deny();
  }
  return ok({ action: args.action });
}
