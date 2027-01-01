import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import { InlineRename } from "@/ui/inline-rename";
import { Input } from "@/ui/input";
import { Radio } from "@/ui/radio";
import { ComputerTerminal01Icon, Delete02Icon, PencilEdit02Icon } from "@hugeicons/core-free-icons";
import { createSignal, createUniqueId, onSettled, Show } from "solid-js";
import { Age, type ChangeAccount, StateWord, Windows } from "./ClientCard";
import type { Account, Client, Reading } from "./usageDisplay";

export function AccountForm(props: {
  agent: string;
  busy: boolean;
  add: (label: string) => void;
  cancel: () => void;
}) {
  const [label, setLabel] = createSignal("");
  let input!: HTMLInputElement;
  onSettled(() => input.focus());
  return (
    <form
      class="flex flex-col gap-1.5"
      onSubmit={(event) => {
        event.preventDefault();
        if (label().trim()) props.add(label());
      }}
    >
      <div class="flex gap-1.5">
        <Input
          ref={input}
          aria-label={`Name of the ${props.agent} account`}
          placeholder="Name, for example Work"
          maxlength={40}
          value={label()}
          onInput={(event) => setLabel(event.currentTarget.value)}
          onKeyDown={(event) => event.key === "Escape" && props.cancel()}
        />
        <Button type="submit" disabled={props.busy || !label().trim()}>Add</Button>
        <Button type="button" variant="ghost" onClick={() => props.cancel()}>Cancel</Button>
      </div>
      <p class="text-koma-dim">
        It gets a login of its own on this computer. You sign in yourself, in its terminal.
      </p>
    </form>
  );
}

/** One login of an agent: chosen or not, its state, and its windows below. */
export function AccountRow(props: {
  agent: string;
  label: string;
  reading: Reading & Pick<Client, "defaultLogin">;
  auth?: string;
  /** Absent for the CLI's own login, which Tyller does not manage. */
  account?: Account;
  selected: boolean;
  now: number;
  stale: boolean;
  busy: boolean;
  select?: () => void;
  change?: ChangeAccount;
}) {
  const id = createUniqueId();
  const [editing, setEditing] = createSignal<"name" | "forget">();
  const changes = () =>
    props.change && props.account
      ? { make: props.change, account: props.account.account }
      : undefined;
  const note = () => {
    const account = props.account;
    const state = props.reading.accountState;
    // Only a refresh asks an account that is not in use.
    const { observedAt, quotaPending } = props.reading;
    if (state === "unknown" && !observedAt && !quotaPending)
      return "Not checked yet. Refresh to see its status.";
    if (!account || (state !== "signedOut" && state !== "stale")) return undefined;
    return props.change
      ? `To sign in, open its terminal, run "${account.loginCommand}", then refresh.`
      : "Not signed in. Sign in on the computer that runs Tyller.";
  };

  return (
    <div class="grid grid-cols-subgrid gap-y-1! *:col-span-4">
      {/* One line. A long name gives way first, then the age and the plan. */}
      <div class="flex h-6 min-w-0 items-center gap-x-1.5 whitespace-nowrap">
        <label
          for={id}
          title={props.label}
          class={`relative hit-area flex min-h-0! shrink-[9999] items-center gap-1.5 ${editing() === "name" ? "min-w-4!" : "min-w-11"}`}
        >
          <Radio
            id={id}
            aria-label={props.label}
            name={`${props.agent}-account`}
            checked={props.selected}
            disabled={props.busy || !props.select}
            onChange={() => props.select?.()}
          />
          <Show when={editing() !== "name"}>
            <strong class={`truncate ${props.selected ? "font-semibold" : "font-normal"}`}>
              {props.label}
            </strong>
          </Show>
        </label>
        <Show
          when={editing() === "name"}
          fallback={
            <>
              <Show when={props.reading.plan}>
                {(plan) => <span class="truncate text-koma-dim" title={plan()}>{plan()}</span>}
              </Show>
              <span class="truncate text-koma-dim empty:hidden max-[22rem]:hidden">
                <Age short reading={props.reading} now={props.now} stale={props.stale} />
              </span>
            </>
          }
        >
          <InlineRename
            initial={props.label}
            label="Account name"
            class="flex-1"
            onCancel={() => setEditing()}
            onCommit={(label) => {
              setEditing();
              const to = changes();
              if (label && to) void to.make({ type: "rename", account: to.account, label });
            }}
          />
        </Show>
        <Show when={props.reading.accountState !== "ok" || !props.reading.quotas.length}>
          <StateWord reading={props.reading} auth={props.auth} />
        </Show>
        <Show when={changes()}>
          {(to) => (
            <span class="ml-auto grid shrink-0 grid-flow-col [--hit-width:32px] pointer-coarse:gap-x-2">
              <IconButton
                label={`Open a terminal to sign in to ${props.label}`}
                icon={ComputerTerminal01Icon}
                size="icon-xs"
                disabled={props.busy}
                onClick={() => void to().make({ type: "signIn", account: to().account })}
              />
              <IconButton
                label={`Rename ${props.label}`}
                icon={PencilEdit02Icon}
                size="icon-xs"
                disabled={props.busy}
                onClick={() => setEditing("name")}
              />
              <IconButton
                label={`Forget ${props.label}`}
                icon={Delete02Icon}
                size="icon-xs"
                disabled={props.busy}
                onClick={() => setEditing("forget")}
              />
            </span>
          )}
        </Show>
      </div>
      <Show when={editing() === "forget" && changes()}>
        {(to) => (
          <div
            role="group"
            aria-label={`Confirm forgetting ${props.label}`}
            class="flex flex-col gap-2 border border-koma-border p-2"
          >
            <p>
              Forget the {props.agent} account “{props.label}”? Only this entry
              goes. Its folder and login stay on this computer, and this list cannot bring
              them back.
            </p>
            <div class="flex gap-1.5">
              <Button
                variant="destructive"
                disabled={props.busy}
                onClick={() => {
                  setEditing();
                  void to().make({ type: "forget", account: to().account });
                }}
              >
                Forget
              </Button>
              <Button variant="ghost" onClick={() => setEditing()}>Cancel</Button>
            </div>
          </div>
        )}
      </Show>
      <Windows provider={props.agent} reading={props.reading} note={note()} now={props.now} />
    </div>
  );
}
