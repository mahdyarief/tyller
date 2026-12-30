import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { quotaEntries } from "../QuotaButton";
import UsagePanel, { type UsageSnapshot } from "../UsagePanel";
import type { Account, AccountChange, Action } from "../usageDisplay";

afterEach(cleanup);

const at = Date.now();
const account = (label: string, more: Partial<Account> = {}): Account => ({
  account: `ref-${label}`,
  label,
  selected: false,
  loginCommand: "codex login",
  accountState: "ok",
  plan: "Plus",
  observedAt: at,
  quotas: [{ usedPercent: 30, windowMinutes: 300, resetsAt: at + 9e6, at }],
  ...more,
});

function snapshot(accounts: Account[] | undefined, more: Partial<UsageSnapshot> = {}) {
  return {
    enabled: false,
    partial: false,
    updatedAt: at,
    rows: [],
    canChangeAccounts: true,
    clients: [
      {
        provider: "codex",
        installed: true,
        version: "1",
        auth: "Authenticated",
        accountState: "ok",
        plan: "Pro",
        quotas: [{ usedPercent: 5, windowMinutes: 300, resetsAt: at + 9e6, at }],
        accounts,
      },
    ],
    ...more,
  } satisfies UsageSnapshot as UsageSnapshot;
}

async function setup(first: UsageSnapshot) {
  const request = vi.fn<
    (space: string, action: Action, change?: AccountChange) => Promise<UsageSnapshot>
  >();
  request.mockResolvedValue(first);
  const openTab = vi.fn();
  render(() => (
    <UsagePanel spaceId="a" remote={false} close={() => {}} request={request} openTab={openTab} />
  ));
  flush();
  await screen.findByText("Codex");
  const change = () => request.mock.lastCall?.[2];
  return { request, openTab, change };
}

const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

it("adds an account by name and then lists it beside the default login", async () => {
  const { request, change } = await setup(snapshot([]));
  expect(screen.queryByRole("radiogroup")).toBeNull();
  press("Add Codex account");
  flush();
  const name = screen.getByRole("textbox", { name: "Name of the Codex account" });
  fireEvent.input(name, { target: { value: "Work" } });
  flush();
  request.mockResolvedValue(snapshot([account("Work")]));
  press("Add");
  await screen.findByRole("radio", { name: "Work" });
  expect(change()).toEqual({ type: "add", provider: "codex", label: "Work" });
  expect(screen.getByRole<HTMLInputElement>("radio", { name: "Default login" }).checked).toBe(true);
  await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull());
});

it("chooses the account of the next start, and the default login again", async () => {
  const { request, change } = await setup(snapshot([account("Work")]));
  request.mockResolvedValue(snapshot([account("Work", { selected: true })]));
  fireEvent.click(screen.getByRole("radio", { name: "Work" }));
  await waitFor(() =>
    expect(screen.getByRole<HTMLInputElement>("radio", { name: "Work" }).checked).toBe(true),
  );
  expect(change()).toEqual({ type: "select", provider: "codex", account: "ref-Work" });
  await waitFor(() =>
    expect(screen.getByRole<HTMLInputElement>("radio", { name: "Default login" }).disabled).toBe(false),
  );
  fireEvent.click(screen.getByRole("radio", { name: "Default login" }));
  await waitFor(() =>
    expect(change()).toEqual({ type: "select", provider: "codex", account: null }),
  );
});

it("opens a terminal for the sign-in and says what to run there", async () => {
  const signedOut = account("Work", { accountState: "signedOut", quotas: [], plan: null });
  const { request, change, openTab } = await setup(snapshot([signedOut]));
  expect(screen.getByText(/run "codex login"/)).toBeTruthy();
  request.mockResolvedValue(snapshot([signedOut], { openedTab: 7 }));
  press("Open a terminal to sign in to Work");
  await waitFor(() => expect(openTab).toHaveBeenCalledWith(7));
  expect(change()).toEqual({ type: "signIn", account: "ref-Work" });
});

it("forgets only after saying that the folder stays, and shows a refusal", async () => {
  const { request, change } = await setup(snapshot([account("Work")]));
  press("Forget Work");
  flush();
  expect(request).toHaveBeenCalledTimes(1);
  expect(screen.getByText(/folder and login stay on this computer/)).toBeTruthy();
  request.mockRejectedValue(new Error("Work is used by a running worker: Fix login."));
  press("Forget");
  expect((await screen.findByRole("alert")).textContent).toContain("Fix login");
  expect(change()).toEqual({ type: "forget", account: "ref-Work" });
  // Nothing was lost of what the panel showed.
  expect(screen.getByRole("radio", { name: "Work" })).toBeTruthy();
});

it("only shows accounts to a page that may not change them", async () => {
  await setup(snapshot([account("Work")], { canChangeAccounts: false }));
  expect(screen.queryByRole("button", { name: /Codex account|Work/ })).toBeNull();
  for (const radio of screen.getAllByRole<HTMLInputElement>("radio", { name: /Work|Default/ }))
    expect(radio.disabled).toBe(true);
});

it("counts the chosen account in the header, with its name", () => {
  const chosen = account("Work", { selected: true });
  const [entry] = quotaEntries(snapshot([chosen]).clients, at, false);
  expect(entry.used).toBe(30);
  expect(entry.title).toContain("Codex Work");
});
