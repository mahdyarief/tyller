import { Button } from "@/ui/button";
import { createSignal, For, onSettled, untrack } from "solid-js";
import type { SidebarView } from "./Sidebar";

export default function RailSettings(props: {
  items: readonly { id: SidebarView; label: string }[];
  order: SidebarView[];
  onSave(ids: SidebarView[]): void;
  onClose(): void;
}) {
  let dialog!: HTMLDialogElement;
  const [order, setOrder] = createSignal(untrack(() => props.order));
  const available = () => props.items.map((v) => v.id);
  const rows = () => {
    const all = available();
    const selected = order().filter((id) => all.includes(id));
    return [...selected, ...all.filter((id) => !selected.includes(id))];
  };
  function move(id: SidebarView, by: number) {
    const next = [...order()];
    const i = next.indexOf(id);
    next.splice(i, 1);
    next.splice(i + by, 0, id);
    setOrder(next);
  }
  onSettled(() => {
    dialog.showModal();
    return () => dialog.close();
  });
  return (
    <dialog
      ref={dialog}
      aria-label="Customize sidebar"
      class="m-auto w-72 max-w-full rounded-lg border border-koma-border bg-koma-panel p-4 text-xs text-koma-fg shadow-xl backdrop:bg-black/40"
      onCancel={props.onClose}
    >
      <h2 class="mb-3 font-bold">Customize sidebar</h2>
      <For each={rows()} keyed>
        {(id) => {
          const label = props.items.find((item) => item.id === id)?.label ?? id;
          const index = () => order().indexOf(id);
          return (
            <div class="flex h-10 items-center border-t border-koma-border pointer-coarse:h-11 pointer-coarse:gap-4">
              <label class="flex flex-1 items-center gap-2">
                <input
                  type="checkbox"
                  checked={index() >= 0}
                  disabled={index() >= 0 && order().length === 1}
                  onChange={(event) =>
                    setOrder(
                      event.currentTarget.checked
                        ? [...order(), id]
                        : order().filter((v) => v !== id),
                    )
                  }
                />
                {label}
              </label>
              <button
                type="button"
                class="hit-area relative size-7 rounded-md hover:bg-koma-hover disabled:opacity-25"
                aria-label={`Move ${label} up`}
                disabled={index() <= 0}
                onClick={() => move(id, -1)}
              >
                ↑
              </button>
              <button
                type="button"
                class="hit-area relative size-7 rounded-md hover:bg-koma-hover disabled:opacity-25"
                aria-label={`Move ${label} down`}
                disabled={index() < 0 || index() === order().length - 1}
                onClick={() => move(id, 1)}
              >
                ↓
              </button>
            </div>
          );
        }}
      </For>
      <div class="mt-4 flex items-center gap-3">
        <Button
          type="button"
          variant="ghost"
          class="mr-auto text-koma-dim"
          onClick={() => setOrder(available())}
        >
          Reset
        </Button>
        <Button type="button" variant="ghost" onClick={props.onClose}>
          Cancel
        </Button>
        <button
          type="button"
          class="h-7 rounded-md bg-koma-accent px-2.5 text-koma-bg"
          onClick={() => props.onSave(order())}
        >
          Save
        </button>
      </div>
    </dialog>
  );
}
