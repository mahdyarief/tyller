import { remoteContextKey } from "@/core/remoteWorkspace";
import { Button } from "@/ui/button";
import { CopyButton } from "@/ui/copy-button";
import { Icon } from "@/ui/icon";
import { IconButton } from "@/ui/icon-button";
import { ArrowTurnBackwardIcon, Cancel01Icon } from "@hugeicons/core-free-icons";
import { createSignal, Show } from "solid-js";
import { newRequestId } from "../approveGroup";
import type { Scope } from "./attachments/transfer";
import { isClear } from "./commands";
import type { HistoryEntry } from "./history";
import { type Answer, answerOf, excerpt, firstLine, type Reply, replyOf, requestFor, withReply } from "./replyQuote";
import type { historySearch } from "./Search";

export type Reveal = (answer: Answer, keyboard: boolean) => unknown;

const working = ["accepted", "queued", "running", "awaitingApproval"];

/** Copy and Reply under a finished answer. An older answer shows them on hover or focus. */
export function AnswerActions(props: { row: HistoryEntry; newest?: boolean; reply?: () => void }) {
  const settled = () => !props.row.partial && !working.includes(props.row.state ?? "");
  // The chat cuts touch areas at its left edge, so on touch they reach further right.
  return (
    <Show when={settled()}>
      <div
        role="group"
        aria-label="Answer actions"
        class={`pointer-coarse:[&>button]:after:left-[calc(50%+8px)] flex w-fit select-none gap-1 text-muted-foreground transition-opacity ${props.newest ? "" : "[@media(hover:hover)]:opacity-0 group-hover/row:opacity-100 focus-within:opacity-100"}`}
      >
        <CopyButton text={props.row.answer?.join("") ?? ""} of="answer" />
        <Show when={props.reply}>
          <IconButton label="Reply" icon={ArrowTurnBackwardIcon} onClick={() => props.reply?.()} />
        </Show>
      </div>
    </Show>
  );
}

function QuoteLine(props: { label: string; excerpt: string; open?: (keyboard: boolean) => void }) {
  const line = () => (
    <>
      <Icon icon={ArrowTurnBackwardIcon} size={12} aria-hidden="true" class="shrink-0" />
      <span class="shrink-0">{props.label}</span>
      <span aria-hidden="true">·</span>
      <span class="min-w-0 truncate">{firstLine(props.excerpt)}</span>
    </>
  );
  return (
    <Show
      when={props.open}
      fallback={<span class="flex min-w-0 items-center gap-1 text-xs text-koma-dim" title={props.excerpt}>{line()}</span>}
    >
      <Button
        variant="ghost"
        size="xs"
        class="min-w-0 max-w-full shrink justify-start px-1 font-normal text-koma-dim"
        title={`Show the original message\n\n${props.excerpt}`}
        // detail 0: pressed with a key, so the focus follows to the answer.
        onClick={(event) => props.open?.(event.detail === 0)}
      >
        {line()}
      </Button>
    </Show>
  );
}

/** What a sent message replies to, above the person's words. */
export function RepliedTo(props: { excerpt: string; request?: string | null; reveal?: Reveal }) {
  const answer = () => answerOf(props.request);
  return (
    <div class="-mx-1 flex min-w-0 whitespace-nowrap">
      <QuoteLine label="Replied to Coordinator" excerpt={props.excerpt}
        open={props.reveal && answer() && ((keyboard) => props.reveal?.(answer()!, keyboard))} />
    </div>
  );
}

// One unsent reply for each chat, in this window only. A reload starts with none.
const [targets, setTargets] = createSignal<Record<string, Reply | undefined>>({});

export function answerReplies(
  scope: Scope,
  remote: boolean,
  chat: {
    log: () => HTMLElement | undefined;
    rows: () => HistoryEntry[];
    search: ReturnType<typeof historySearch>;
    focus: () => void;
    locked: () => boolean;
    notify: (text: string) => void;
  },
) {
  const key = JSON.stringify([
    scope.spaceId,
    scope.activationEpoch,
    scope.chatId ?? "base",
    remote && remoteContextKey(),
  ]);
  const target = () => targets()[key];
  const set = (reply?: Reply) => setTargets((all) => ({ ...all, [key]: reply }));

  function start(row: HistoryEntry) {
    const { turn } = row.record;
    if (chat.locked() || !turn || !row.answer) return;
    set({ turn, seq: row.lastSeq ?? row.seq, excerpt: excerpt(row.answer.join("")) });
    chat.focus();
  }
  function cancel() {
    if (!target() || chat.locked()) return false;
    set();
    return true;
  }
  async function reveal({ turn, seq }: Answer, keyboard: boolean) {
    const row = chat.rows().find((row) => row.record.turn === turn && row.answer && !row.worker);
    if (!row && !(await chat.search.jump(seq))) return chat.notify("The original message is unavailable.");
    chat.notify("");
    requestAnimationFrame(() => {
      const found = chat.log()?.querySelector<HTMLElement>(`[data-last-seq="${row?.lastSeq ?? seq}"]`);
      if (!found) return;
      if (row) found.scrollIntoView?.({ block: "start" });
      found.animate?.([{ backgroundColor: "var(--accent)" }, { backgroundColor: "transparent" }], 1500);
      if (!keyboard) return;
      found.tabIndex = -1;
      found.focus({ preventScroll: true });
    });
  }
  const Strip = () => (
    <>
      <span class="sr-only" role="status">{target() && "Replying to Coordinator"}</span>
      <Show when={target()}>
        {(reply) => (
          <div role="group" aria-label="Replying to Coordinator"
            class="hit-dense order-first col-span-full flex min-w-0 items-center justify-between gap-1 rounded-lg bg-muted/70 px-1 whitespace-nowrap">
            <QuoteLine label="Replying to Coordinator" excerpt={reply().excerpt} open={(keyboard) => void reveal(reply(), keyboard)} />
            <IconButton size="icon-xs" class="[--hit-width:44px] pointer-coarse:ml-2" label="Cancel reply" icon={Cancel01Icon} disabled={chat.locked()}
              onClick={() => { cancel(); chat.focus(); }} />
          </div>
        )}
      </Show>
    </>
  );
  return {
    start, cancel, reveal, Strip,
    /** A command goes without the quote and keeps it for the next message. */
    message(text: string) {
      const reply = isClear(text) ? undefined : target();
      const id = newRequestId();
      return { text: withReply(text, reply), request: reply ? requestFor(reply, id) : id };
    },
    /** The words as typed. A sent reply is over. */
    settle(message: { text: string; request: string }, sent: boolean) {
      if (sent && answerOf(message.request)) set();
      return replyOf(message.text)?.rest ?? message.text;
    },
  };
}
