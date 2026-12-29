import { commands } from "@/core/commands";
import { cn } from "@/core/utils";
import { Button } from "@/ui/button";
import { CommandInput, commandHeadingClass, commandItemClass } from "@/ui/command";
import { CopyButton } from "@/ui/copy-button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import { IconButton } from "@/ui/icon-button";
import { Input } from "@/ui/input";
import { LoadingStatus } from "@/ui/loading-status";
import { toast } from "@/ui/toast";
import {
  ArrowUp01Icon,
  Clock01Icon,
  Folder01Icon,
  Refresh01Icon,
  ServerStack03Icon,
} from "@hugeicons/core-free-icons";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import {
  type AskpassQuestion,
  answerAskpass,
  currentAskpass,
  isHostKeyQuestion,
} from "./askpass";
import {
  childPath,
  describeState,
  ensureConnected,
  openSshFolderPicker,
  type PickerEntry,
  parentPath,
  pickerEntries,
  setSshPickerOpen,
  showSshLog,
  sshFolderHandler,
  sshFolderPickerHost,
  sshHosts,
  sshLogHost,
  sshPickerOpen,
  sshRecents,
  startSshState,
} from "./connections";

const GROUPS: { source: PickerEntry["source"]; heading: string }[] = [
  { source: "recent", heading: "Recent" },
  { source: "config", heading: "~/.ssh/config" },
  { source: "typed", heading: "Connect to" },
];

/** Every SSH dialog the app can show; each renders only while it is open. */
export function SshDialogs() {
  startSshState();
  return (
    <>
      <Show when={sshPickerOpen()}>
        <ConnectSshDialog />
      </Show>
      <Show when={sshFolderPickerHost()} keyed>
        {(host) => <FolderPicker host={host} />}
      </Show>
      <Show when={sshLogHost()} keyed>
        {(host) => <LogDialog host={host} />}
      </Show>
      <Show when={currentAskpass()} keyed>
        {(question) => <AskpassDialog question={question} />}
      </Show>
    </>
  );
}

/** "Connect to SSH Host…": recent hosts, the config's, or a typed one. */
function ConnectSshDialog() {
  const [configHosts, setConfigHosts] = createSignal<string[]>([]);
  const [query, setQuery] = createSignal("");
  const [active, setActive] = createSignal(0);
  let live = true;
  onCleanup(() => {
    live = false;
  });
  void commands
    .remoteSshHosts()
    .then((hosts) => live && setConfigHosts(hosts))
    .catch(() => {});
  const entries = createMemo(() => pickerEntries(sshRecents(), configHosts(), query()));
  const close = () => setSshPickerOpen(false);
  // The folder picker connects (asking through askpass if ssh needs to),
  // then browses the server.
  const pick = (host: string) => {
    close();
    openSshFolderPicker(host);
  };
  return (
    <Dialog
      title="Connect to SSH Host"
      description="Pick a host from ~/.ssh/config or type user@host"
      hideHeader
      showCloseButton={false}
      onDismiss={close}
      class="top-1/3 translate-y-0 overflow-hidden p-0"
    >
      <div class="flex flex-col overflow-hidden rounded-lg p-1">
        <CommandInput
          autofocus
          value={query()}
          onInput={(e) => {
            setQuery(e.currentTarget.value);
            setActive(0);
          }}
          onKeyDown={(e) => {
            const list = entries();
            if (e.key === "ArrowDown") {
              e.preventDefault();
              setActive((i) => Math.min(list.length - 1, i + 1));
            } else if (e.key === "ArrowUp") {
              e.preventDefault();
              setActive((i) => Math.max(0, i - 1));
            } else if (e.key === "Enter") {
              e.preventDefault();
              const entry = list[active()];
              if (entry) pick(entry.host);
            }
          }}
          placeholder="Host from ~/.ssh/config, or user@host"
          aria-label="SSH host"
        />
        <div
          class="no-scrollbar max-h-72 scroll-py-1 overflow-x-hidden overflow-y-auto"
          role="listbox"
        >
          <Show
            when={entries().length}
            fallback={
              <div class="py-6 text-center text-xs">
                No hosts in ~/.ssh/config. Type user@host to connect.
              </div>
            }
          >
            <For each={GROUPS}>
              {(group) => (
                <Show when={entries().some((e) => e.source === group.source)}>
                  <div class="overflow-hidden p-1.5">
                    <div class={commandHeadingClass}>{group.heading}</div>
                    <For each={entries().filter((e) => e.source === group.source)}>
                      {(entry) => (
                        <button
                          type="button"
                          role="option"
                          tabindex={-1}
                          aria-selected={entries()[active()] === entry ? "true" : "false"}
                          ref={(el) =>
                            createEffect(
                              () => entries()[active()] === entry,
                              (selected) => {
                                if (selected) el.scrollIntoView?.({ block: "nearest" });
                              },
                            )
                          }
                          onPointerMove={() => setActive(entries().indexOf(entry))}
                          onClick={() => pick(entry.host)}
                          class={cn(commandItemClass, "aria-selected:bg-muted")}
                        >
                          <Icon
                            icon={group.source === "recent" ? Clock01Icon : ServerStack03Icon}
                            strokeWidth={1.75}
                          />
                          <span class="truncate">{entry.host}</span>
                        </button>
                      )}
                    </For>
                  </div>
                </Show>
              )}
            </For>
          </Show>
        </div>
      </div>
    </Dialog>
  );
}

type Listing =
  | { phase: "connecting" }
  | { phase: "loading"; path: string | null }
  | { phase: "ready"; path: string; dirs: string[] }
  | { phase: "error"; message: string; path: string | null };

/** "Open Folder" on a server: connects, then browses from the home folder. */
function FolderPicker(props: { host: string }) {
  const host = props.host;
  const [listing, setListing] = createSignal<Listing>({ phase: "connecting" });
  const [typed, setTyped] = createSignal("");
  const [opening, setOpening] = createSignal(false);
  let seq = 0;
  let live = true;
  onCleanup(() => {
    live = false;
  });
  const close = () => openSshFolderPicker(null);
  const browse = (path: string | null) => {
    const mine = ++seq;
    setListing({ phase: "loading", path });
    const target = path === null ? commands.remoteHome(host) : Promise.resolve(path);
    target
      .then((p) => commands.remoteBrowseDirs(host, p))
      .then((result) => {
        if (!live || mine !== seq) return;
        setListing({ phase: "ready", path: result.path, dirs: result.dirs });
        setTyped(result.path);
      })
      .catch((e) => {
        if (!live || mine !== seq) return;
        setListing({ phase: "error", message: String(e), path });
      });
  };
  ensureConnected(host)
    .then(() => live && browse(null))
    .catch((e) => live && setListing({ phase: "error", message: String(e?.message ?? e), path: null }));
  const open = async () => {
    const current = listing();
    const handler = sshFolderHandler();
    if (current.phase !== "ready" || !handler) return;
    setOpening(true);
    try {
      await handler(host, current.path);
      close();
    } catch (e) {
      toast.error(`SSH: ${host}`, { description: String(e) });
      setOpening(false);
    }
  };
  const frame = "h-72 overflow-auto rounded-md border bg-muted/30 p-1 text-[12px]";
  const row = (icon: typeof Folder01Icon, label: string, onClick: () => void) => (
    <button
      type="button"
      onClick={onClick}
      class="flex w-full items-center gap-2 rounded-md px-2 py-1 text-left hover:bg-accent"
    >
      <Icon icon={icon} size={14} strokeWidth={1.75} />
      <span class="truncate">{label}</span>
    </button>
  );
  return (
    <Dialog
      title={`Open Folder on ${host}`}
      description="Pick a folder on the server. It opens as a new space."
      onDismiss={close}
      class="sm:max-w-lg"
    >
      <form
        class="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          const path = typed().trim();
          if (path) browse(path);
        }}
      >
        <Input
          value={typed()}
          onInput={(e) => setTyped(e.currentTarget.value)}
          placeholder="/home/me/project"
          class="font-mono"
          disabled={listing().phase === "connecting"}
          aria-label="Folder path"
        />
        <Button type="submit" variant="outline" disabled={listing().phase === "connecting"}>
          Go
        </Button>
      </form>
      {(() => {
        const l = listing();
        if (l.phase === "connecting") {
          const state = sshHosts()[host];
          return (
            <div class={cn(frame, "grid place-items-center text-muted-foreground")}>
              {state ? describeState(state).label : "Connecting…"}
            </div>
          );
        }
        if (l.phase === "loading")
          return <div class={cn(frame, "text-muted-foreground")}><LoadingStatus label="Loading…" shape="list" /></div>;
        if (l.phase === "error")
          return (
            <div class={cn(frame, "flex flex-col items-center justify-center gap-2 p-4 text-center")}>
              <span class="text-red-600 dark:text-red-400">{l.message}</span>
              <Button size="sm" variant="outline" onClick={() => browse(l.path)}>
                Try again
              </Button>
            </div>
          );
        return (
          <div class={frame} role="listbox" aria-label={l.path}>
            <div class="truncate px-2 py-1 font-mono text-muted-foreground" title={l.path}>
              {l.path}
            </div>
            <Show when={l.path !== "/"}>{row(ArrowUp01Icon, "..", () => browse(parentPath(l.path)))}</Show>
            <Show
              when={l.dirs.length}
              fallback={<div class="px-2 py-1 text-muted-foreground">No folders here.</div>}
            >
              <For each={l.dirs}>{(name) => row(Folder01Icon, name, () => browse(childPath(l.path, name)))}</For>
            </Show>
          </div>
        );
      })()}
      <div class="flex justify-end gap-2">
        <Button variant="outline" onClick={close}>
          Cancel
        </Button>
        <Button
          onClick={() => void open()}
          disabled={listing().phase !== "ready" || opening() || !sshFolderHandler()}
        >
          {opening() ? "Opening…" : "Open"}
        </Button>
      </div>
    </Dialog>
  );
}

/** The last lines of a host's connection log: ssh's stderr and our steps. */
function LogDialog(props: { host: string }) {
  const [lines, setLines] = createSignal<string[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const refresh = () =>
    void commands
      .remoteLog(props.host)
      .then((l) => {
        setLines(l);
        setError(null);
      })
      .catch((e) => setError(String(e)));
  refresh();
  const text = () =>
    error() ??
    (lines()?.length ? lines()?.join("\n") : "Nothing logged yet.");
  return (
    <Dialog
      title={`SSH log: ${props.host}`}
      description="The last 500 lines from ssh and the connection. Answers to prompts are never logged."
      class="sm:max-w-2xl"
      onDismiss={() => showSshLog(null)}
    >
      <Show when={error() || lines()} fallback={<LoadingStatus label="Loading…" />}>
      <pre class="max-h-[50vh] select-text overflow-auto whitespace-pre-wrap break-all rounded-md bg-muted p-3 font-mono text-[11px] leading-relaxed">
        {text()}
      </pre>
      </Show>
      <div class="flex justify-end gap-2">
        <CopyButton
          label="Copy log"
          size="default"
          text={error() ?? `SSH log: ${props.host}\n${(lines() ?? []).join("\n")}`}
        />
        <IconButton label="Refresh" icon={Refresh01Icon} onClick={refresh} />
        <Button onClick={() => showSshLog(null)}>Close</Button>
      </div>
    </Dialog>
  );
}

/** OpenSSH's question for the server being connected, one at a time. */
function AskpassDialog(props: { question: AskpassQuestion }) {
  const { kind, host, prompt } = props.question;
  const [secret, setSecret] = createSignal("");
  const cancel = () => {
    setSecret("");
    answerAskpass(null);
  };
  const reply = (text: string, confirmed = false) => {
    setSecret("");
    answerAskpass({ answer: text, confirmed });
  };
  const hostKey = typeof kind === "object" && isHostKeyQuestion(kind);
  const title =
    kind === "changed_host_key"
      ? `The host key of ${host} has changed`
      : hostKey
        ? `Trust the host key of ${host}?`
        : `SSH: ${host}`;
  return (
    <Dialog
      title={title}
      // OpenSSH's own text, verbatim: fingerprints must be exact.
      description={
        <span class="block select-text whitespace-pre-wrap break-words font-mono text-xs">
          {prompt.trim()}
        </span>
      }
      class="sm:max-w-lg"
      onDismiss={cancel}
    >
      <Show when={kind === "changed_host_key"}>
        <div class="text-xs text-destructive">
          This can mean someone is intercepting the connection. Tyller will not
          connect. If the server was reinstalled, remove its old key from
          known_hosts yourself.
        </div>
      </Show>
      <Show when={kind === "secret"}>
        <Input
          type="password"
          autofocus
          autocomplete="off"
          spellcheck={false}
          aria-label="Answer"
          value={secret()}
          onInput={(e) => setSecret(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              reply(secret());
            }
          }}
        />
      </Show>
      <div class="flex justify-end gap-2">
        {kind === "secret" ? (
          <>
            <Button variant="ghost" onClick={cancel}>
              Cancel
            </Button>
            <Button onClick={() => reply(secret())}>Continue</Button>
          </>
        ) : kind === "changed_host_key" ? (
          <Button variant="ghost" onClick={cancel} autofocus>
            Close
          </Button>
        ) : kind === "confirm" ? (
          <>
            <Button variant="ghost" onClick={() => reply("", false)}>
              Deny
            </Button>
            <Button onClick={() => reply("", true)} autofocus>Allow</Button>
          </>
        ) : kind === "notice" ? (
          <Button variant="ghost" onClick={() => reply("")} autofocus>
            OK
          </Button>
        ) : (
          <>
            <Button variant="ghost" onClick={() => reply("no")} autofocus>
              {hostKey ? "Cancel" : "No"}
            </Button>
            <Button onClick={() => reply("yes")}>{hostKey ? "Trust and connect" : "Yes"}</Button>
          </>
        )}
      </div>
    </Dialog>
  );
}
