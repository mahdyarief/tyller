import type { ChatAction, ChatPage_Serialize, ChatReply_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import { SearchInput } from "@/ui/search-input";
import { Search01Icon } from "@hugeicons/core-free-icons";
import { createSignal, For, onCleanup, Show } from "solid-js";

type Results = Extract<ChatReply_Serialize, { kind: "search" }>;

export function historySearch(
  request: (action: ChatAction) => Promise<ChatReply_Serialize>,
  log: () => HTMLDivElement | undefined,
) {
  const [open, show] = createSignal(false);
  const [page, select] = createSignal<ChatPage_Serialize>();
  const [results, setResults] = createSignal<Results["hits"]>([]);
  const [message, setMessage] = createSignal("");
  function scroll() {
    const container = log();
    if (!container) return;
    const seq = page()?.records.at(-1)?.seq;
    const row = seq && container.querySelector(`[data-last-seq="${seq}"]`);
    if (row) row.scrollIntoView?.({ block: "start" });
    else container.scrollTop = container.scrollHeight;
  }
  let timer: ReturnType<typeof setTimeout>;
  let serial = 0;
  const [query, setQuery] = createSignal("");
  let input: HTMLInputElement | undefined;
  function cancel() {
    clearTimeout(timer);
    return ++serial;
  }
  onCleanup(() => { cancel(); });
  function close() {
    cancel();
    setQuery("");
    show(false);
    if (page()) {
      select(undefined);
      queueMicrotask(scroll);
    }
  }
  async function scan(query: string, id: number) {
    let before: number | null = null;
    const hits: Results["hits"] = [];
    try {
      do {
        const reply: ChatReply_Serialize = await request({ kind: "search", query, before });
        if (id !== serial) return;
        if (reply.kind !== "search") throw Error();
        hits.push(...reply.hits);
        before = reply.before;
        setResults(hits.slice(0, 20));
      } while (before && hits.length < 20);
      setMessage(!hits.length ? "No matches" : before || hits.length > 20 ? "Showing the latest 20 matches" : "");
    } catch {
      if (id === serial) setMessage("Could not search this chat.");
    }
  }
  function edit(value: string) {
    setQuery(value);
    const id = cancel();
    const query = value.trim();
    setResults([]);
    setMessage(query ? "Searching…" : "");
    if (new TextEncoder().encode(query).length > 256) return setMessage("Shorten your search.");
    if (query) timer = setTimeout(() => void scan(query, id), 200);
  }
  async function jump(seq: number) {
    const id = cancel();
    try {
      const reply = await request({ kind: "page", before: seq + 1 });
      if (id !== serial) return false;
      if (reply.kind !== "page" || reply.page.records.at(-1)?.seq !== seq) throw Error();
      select(reply.page);
      setQuery("");
      show(false);
      queueMicrotask(scroll);
      return true;
    } catch {
      if (id === serial) setMessage("Message unavailable. Search again.");
    }
    return false;
  }
  function toggle() {
    if (page() || open()) return close();
    edit("");
    show(true);
    queueMicrotask(() => input?.focus());
  }
  const Panel = () => (
    <Show when={open()}>
      <div class="mx-auto max-h-[38%] w-full max-w-3xl shrink-0 overflow-y-auto">
        <SearchInput ref={el => { input = el; }} aria-label="Search chat history" placeholder="Search chat history"
          value={query()} onValue={edit} onKeyDown={e => { if (e.key === "Escape") close(); }} />
        <For each={results()}>{hit => (
          <button type="button" class="block w-full border-b border-koma-border px-2 py-1 text-left hover:bg-koma-accent/10"
            onClick={() => void jump(hit.seq)}>
            <span class="text-koma-dim">{hit.who} · {new Date(hit.timestampMs).toLocaleString()}</span>
            <span class="block [overflow-wrap:anywhere]">{hit.snippet}</span>
          </button>
        )}</For>
        <p role="status">{message()}</p>
      </div>
    </Show>
  );
  const Toggle = () => (
    <Show when={page()} fallback={<IconButton label="Search" icon={Search01Icon} aria-expanded={open() ? "true" : "false"} onClick={toggle} />}>
      <Button variant="ghost" size="sm" onClick={toggle}>Latest</Button>
    </Show>
  );
  return { page, select, close, jump, Panel, Toggle };
}
