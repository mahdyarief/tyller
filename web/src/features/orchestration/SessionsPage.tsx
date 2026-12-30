import {
  type AgentEntity_Serialize,
  type AgentSessionRow_Serialize,
  commands,
  type WorkspaceView_Serialize,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { useTopic } from "@/core/state";
import { stateText } from "@/features/agents/monitor/activity";
import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import { SearchInput } from "@/ui/search-input";
import { Refresh01Icon } from "@hugeicons/core-free-icons";
import {
  createEffect,
  createSignal,
  For,
  onSettled,
  Show,
  untrack,
} from "solid-js";
import { statusLabel } from "./TaskStatus";
import type { WorkerSession } from "./WorkerPanel";
import { workerBoard } from "./workerStatus";

type Row = AgentSessionRow_Serialize;

function inFolder(cwd: string, root: string | null | undefined) {
  if (!root) return false;
  if (cwd === root) return true;
  return cwd.startsWith(root.endsWith("/") ? root : `${root}/`);
}

/** /app hands a plain text refusal over as JSON, still in its quotes. */
const reason = (error: unknown) =>
  errorMessage(error).replace(/^"(.*)"$/s, "$1");

const agentLabel = { claude: "Claude Code", codex: "Codex" } satisfies Record<
  Row["agent"],
  string
>;

export default function SessionsPage(props: {
  spaceId: string;
  session?: WorkerSession;
  focus: (tabId: number) => void;
}) {
  const workspace = useTopic("workspace") as {
    value?: WorkspaceView_Serialize;
  };
  const agents = useTopic("agents") as {
    value?: Record<string, AgentEntity_Serialize>;
  };
  const [words, setWords] = createSignal("");
  const [rows, setRows] = createSignal<Row[]>([]);
  const [more, setMore] = createSignal(false);
  const [loading, setLoading] = createSignal(true);
  const [opening, setOpening] = createSignal(false);
  const [listError, setListError] = createSignal("");
  const [openError, setOpenError] = createSignal("");
  const root = () =>
    workspace.value?.spaces.find((space) => space.id === props.spaceId)?.root;
  const board = () => workerBoard({ ...props.session?.catalog(), runs: props.session?.runs() });
  const visible = () => {
    const { children, coordinator, ended } = board();
    const managed = new Set(children.map(row => row.tabId));
    if (coordinator?.tabId != null) managed.add(coordinator.tabId);
    return rows().filter(row => row.tabId == null || (!managed.has(row.tabId) && !ended.has(row.tabId)));
  };
  const terminals = () => {
    const { children, coordinator } = board();
    const items = children.map(row => ({
      tab: row.tabId, title: row.title,
      state: row.taskStatus ? statusLabel(row.taskStatus) : stateText(row.status),
    }));
    if (coordinator?.tabId != null)
      items.unshift({ tab: coordinator.tabId, title: [coordinator.name || coordinator.provider || "Terminal", coordinator.account].filter(Boolean).join(" · "), state: "Running" });
    return items.filter(item => item.title.toLowerCase().includes(words().trim().toLowerCase()));
  };
  const current = () => visible().filter((row) => inFolder(row.cwd, root()));
  const others = () => visible().filter((row) => !inFolder(row.cwd, root()));
  let generation = 0;
  let alive = true;

  async function load() {
    const request = ++generation;
    const query = untrack(words).trim();
    setLoading(true);
    setListError("");
    try {
      const page = query
        ? {
            rows: await commands.agentSessionsSearch(props.spaceId, query),
            more: false,
          }
        : await commands.agentSessionsList(props.spaceId);
      if (!alive || request !== generation) return;
      setRows(page.rows);
      setMore(page.more);
    } catch (error) {
      if (!alive || request !== generation) return;
      setRows([]);
      setMore(false);
      setListError(reason(error));
    } finally {
      if (alive && request === generation) setLoading(false);
    }
  }

  createEffect(words, () => {
    generation++;
    setLoading(true);
    const timer = setTimeout(() => void load(), 200);
    return () => clearTimeout(timer);
  });

  const working = () =>
    Object.entries(agents.value ?? {})
      .filter(([, agent]) => agent.activity === "working")
      .map(([key]) => key);
  createEffect(working, (next, previous) => {
    if (previous?.some((key) => !next.includes(key))) void load();
  });
  onSettled(() => () => {
    alive = false;
  });

  async function open(row: Row) {
    if (untrack(opening)) return;
    setOpening(true);
    setOpenError("");
    try {
      // Even an open row goes through the host so the folder grant is checked again.
      const tabId = await commands.agentSessionContinue(row.key);
      if (alive) props.focus(tabId);
    } catch (error) {
      if (alive) setOpenError(reason(error));
    } finally {
      if (alive) setOpening(false);
    }
  }

  const group = (label: string, items: Row[]) => (
    <Show when={items.length > 0}>
      <section aria-label={label} class="grid min-w-0 gap-2">
        <h3 class="font-medium text-koma-fg">{label}</h3>
        <ul class="grid min-w-0 gap-1">
          <For each={items}>
            {(row) => (
              <li class="flex min-w-0 items-center gap-2 rounded-md border border-koma-border px-2 py-1.5">
                <div class="grid min-w-0 flex-1 gap-0.5">
                  <div class="truncate font-medium" title={row.title}>
                    {row.title}
                  </div>
                  <div class="truncate text-muted-foreground" title={row.cwd}>
                    {row.cwd}
                  </div>
                  <div
                    class="truncate text-muted-foreground"
                    title={row.branch ?? undefined}
                  >
                    {agentLabel[row.agent]}
                    {row.branch ? ` · ${row.branch}` : ""}
                    {" · "}
                    <time datetime={new Date(row.lastActiveAt).toISOString()}>
                      {new Date(row.lastActiveAt).toLocaleDateString()}
                    </time>
                  </div>
                </div>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={opening() || loading()}
                  aria-label={`${row.tabId === null ? "Continue" : "Open"} ${row.title}`}
                  onClick={() => void open(row)}
                >
                  {row.tabId === null ? "Continue" : "Open"}
                </Button>
              </li>
            )}
          </For>
        </ul>
      </section>
    </Show>
  );

  return (
    <section class="grid min-w-0 gap-3" aria-label="Sessions">
      <div class="flex min-w-0 gap-2">
        <SearchInput
          aria-label="Search sessions"
          placeholder="Search sessions"
          value={words()}
          onValue={setWords}
        />
        <IconButton label="Refresh" icon={Refresh01Icon} onClick={() => void load()} />
      </div>
      <Show when={listError() || openError()}>
        <p role="alert" class="break-words text-destructive">
          {listError() || openError()}
        </p>
      </Show>
      <Show when={terminals().length}>
        <section aria-label="Live terminals" class="grid gap-1">
          <For each={terminals()} keyed={(item) => item.tab}>
            {(item) => (
              <Button variant="outline" class="justify-between" onClick={() => {
                const tab = item().tab;
                if (tab != null) props.focus(tab);
              }}>
                <span class="truncate">{item().title}</span>
                <span class="text-koma-dim">{item().state}</span>
              </Button>
            )}
          </For>
        </section>
      </Show>
      <Show when={!visible().length && !terminals().length && !listError()}>
        <p role="status" class="text-muted-foreground">
          {loading()
            ? "Loading sessions…"
            : words().trim()
              ? "No matching sessions."
              : "No sessions found."}
        </p>
      </Show>
      {group("This Space", current())}
      {group("Other sessions", others())}
      <Show when={more() && !loading()}>
        <p class="text-muted-foreground">Search to find older sessions.</p>
      </Show>
    </section>
  );
}
