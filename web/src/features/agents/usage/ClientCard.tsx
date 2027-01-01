import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import { Add01Icon } from "@hugeicons/core-free-icons";
import { createSignal, For, Show } from "solid-js";
import { AccountForm, AccountRow } from "./AccountRow";
import { QuotaList, QuotaRow, since } from "./QuotaRow";
import {
  type AccountChange,
  authLabel,
  type Client,
  DEFAULT_LOGIN,
  formatDateTime,
  limitAdvice,
  quotaAsOf,
  quotaLabel,
  quotaSentence,
  type Reading,
  stateTone,
} from "./usageDisplay";

export type ChangeAccount = (change: AccountChange) => Promise<boolean>;

/** How old the shown windows are. */
export function Age(props: { reading: Reading; now: number; stale: boolean; short?: boolean }) {
  const words = () => {
    if (props.stale || props.reading.quotaNote) return props.short ? "old, " : "old reading, ";
    return props.short ? "" : "updated ";
  };
  return (
    <Show when={props.reading.quotas.length > 0}>
      <span title={formatDateTime(quotaAsOf(props.reading.quotas))}>
        {words()}
        {since(quotaAsOf(props.reading.quotas), props.now)}
      </span>
    </Show>
  );
}

/** The windows of one login, and why there are none or only old ones. */
export function Windows(props: {
  provider: string;
  reading: Reading & Pick<Client, "defaultLogin">;
  note?: string;
  now: number;
}) {
  const note = () => props.note ?? props.reading.quotaNote?.trim();
  const empty = () => props.reading.quotas.length === 0;
  return (
    <>
      <Show when={!empty()}>
        <QuotaList>
          <For each={props.reading.quotas}>
            {(quota) => (
              <QuotaRow
                label={quotaLabel(quota)}
                usedPercent={quota.usedPercent}
                resetsAt={quota.resetsAt}
                now={props.now}
              />
            )}
          </For>
        </QuotaList>
      </Show>
      <Show when={note()}>
        <p class="text-koma-dim">{note()}</p>
      </Show>
      <Show when={props.reading.quotaPending && empty()}>
        <p class="text-koma-dim">
          {props.reading.defaultLogin === "unchecked" ? "Not checked yet" : "Reading quota…"}
        </p>
      </Show>
      <Show when={props.reading.defaultLogin === "changed"}>
        <p class="text-koma-dim">Default login changed outside Tyller</p>
      </Show>
      <Show when={!props.reading.quotaPending && !note() && empty()}>
        <p class="text-koma-dim">{quotaSentence({ ...props.reading, provider: props.provider })}</p>
      </Show>
    </>
  );
}

export function StateWord(props: { reading: Reading; auth?: string }) {
  const label = () =>
    authLabel(props.auth ?? "", props.reading.quotas.length > 0, props.reading.accountState);
  return (
    <Show when={label()}>
      <span class={`shrink-0 ${stateTone(props.reading.accountState)}`}>{label()}</span>
    </Show>
  );
}

/** One agent of this computer: its own login, and the accounts added to it. */
export function ClientCard(props: {
  client: Client;
  now: number;
  stale: boolean;
  busy: boolean;
  /** Absent for a page that may only look. */
  change?: ChangeAccount;
}) {
  const [adding, setAdding] = createSignal(false);
  const name = () => props.client.name ?? props.client.provider;
  const accounts = () => props.client.accounts ?? [];
  const many = () => accounts().length > 0;
  const version = () =>
    props.client.version ??
    (props.client.inventoryPending ? "Reading version…" : "Version unavailable");
  const select = (account: string | null) =>
    void props.change?.({ type: "select", provider: props.client.provider, account });

  return (
    <div class="grid min-w-0 grid-cols-subgrid gap-y-1! border border-koma-border px-2 py-1.5 *:col-span-4">
      <div class="flex min-w-0 items-center gap-x-2 whitespace-nowrap">
        <strong class="truncate">{name()}</strong>
        <Show when={!many() && props.client.plan}>
          <span class="shrink-0">{props.client.plan}</span>
        </Show>
        {/* Not flex-1: the panel's own rule would let it wrap. */}
        <span class="min-w-0 grow basis-0 truncate text-koma-dim">
          <Show when={props.client.installed && !many()}>
            <Age
              short={!!props.client.accounts}
              reading={props.client}
              now={props.now}
              stale={props.stale}
            />
          </Show>
        </span>
        <Show when={props.client.installed} fallback={<span class="shrink-0">Not installed</span>}>
          <span class="min-w-0 truncate">{version()}</span>
          <Show when={!many()}>
            <StateWord reading={props.client} auth={props.client.auth} />
          </Show>
          <Show when={props.change && props.client.accounts}>
            <IconButton
              label={`Add ${name()} account`}
              icon={Add01Icon}
              size="icon-xs"
              disabled={props.busy || adding()}
              onClick={() => setAdding(true)}
            />
          </Show>
        </Show>
      </div>
      <Show when={adding() && props.change}>
        {(change) => (
          <AccountForm
            agent={name()}
            busy={props.busy}
            cancel={() => setAdding(false)}
            add={async (label) => {
              const added = await change()({ type: "add", provider: props.client.provider, label });
              if (added) setAdding(false);
            }}
          />
        )}
      </Show>
      <Show when={props.client.installed}>
        <Show
          when={many()}
          fallback={<Windows provider={props.client.provider} reading={props.client} now={props.now} />}
        >
          <p class="text-koma-dim">
            New {name()} workers use the chosen account. Running ones keep theirs.
          </p>
          <Show when={limitAdvice(props.client, props.now)}>
            {(advice) => (
              <div role="status" class="flex flex-wrap items-center gap-2 border border-koma-border px-2 py-1.5">
                <p class="min-w-0 flex-1">
                  {advice().label} has reached its limit.{" "}
                  <Show
                    when={advice().next}
                    fallback={
                      advice().unsure
                        ? "Refresh to see whether another account has room."
                        : "No other account is known to have room."
                    }
                  >
                    {(next) => `${next().label} has room: ${Math.round(next().used)}% used.`}
                  </Show>
                </p>
                <Show when={props.change && advice().next}>
                  {(next) => (
                    <Button disabled={props.busy} onClick={() => select(next().account)}>
                      Use {next().label}
                    </Button>
                  )}
                </Show>
              </div>
            )}
          </Show>
          <div
            role="radiogroup"
            aria-label={`${name()} account for new workers`}
            class="grid grid-cols-subgrid gap-y-2! *:col-span-4 pointer-coarse:pt-1"
          >
            <AccountRow
              agent={name()}
              label={DEFAULT_LOGIN}
              reading={props.client}
              auth={props.client.auth}
              selected={!accounts().some((account) => account.selected)}
              now={props.now}
              stale={props.stale}
              busy={props.busy}
              select={props.change && (() => select(null))}
            />
            <For each={accounts()} keyed={(account) => account.account}>
              {(account) => (
                <AccountRow
                  agent={name()}
                  label={account().label}
                  reading={account()}
                  account={account()}
                  selected={account().selected}
                  now={props.now}
                  stale={props.stale}
                  busy={props.busy}
                  select={props.change && (() => select(account().account))}
                  change={props.change}
                />
              )}
            </For>
          </div>
        </Show>
      </Show>
    </div>
  );
}
