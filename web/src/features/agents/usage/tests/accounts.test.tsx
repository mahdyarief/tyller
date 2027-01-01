import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { quotaEntries } from "../QuotaButton";
import UsagePanel, { type UsageSnapshot } from "../UsagePanel";
import { type Account, type AccountChange, type Action, limitAdvice } from "../usageDisplay";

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
        name: "Codex",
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

const used = (percent: number) => [
  { usedPercent: percent, windowMinutes: 300, resetsAt: at + 9e6, at },
];

it("suggests the emptiest account once the chosen one is used up, and waits for the person", async () => {
  const spent = account("Work", { selected: true, accountState: "exhausted", quotas: used(100) });
  const accounts = [spent, account("Home", { quotas: used(2) }), account("Club", { quotas: used(80) })];
  const { request, change } = await setup(snapshot(accounts));
  expect(screen.getByRole("status").textContent).toContain("Work has reached its limit.");
  expect(screen.getByRole("status").textContent).toContain("Home has room: 2% used.");
  // Nothing is switched by itself.
  expect(request).toHaveBeenCalledTimes(1);
  press("Use Home");
  await waitFor(() =>
    expect(change()).toEqual({ type: "select", provider: "codex", account: "ref-Home" }),
  );
});

it("suggests only what a recent reading proves", () => {
  const spent = account("Work", { selected: true, accountState: "exhausted", quotas: used(100) });
  const advice = (other: Partial<Account>, chosen = spent) => {
    const [client] = snapshot([chosen, account("Home", other)]).clients;
    // The default login is out of the way here.
    return limitAdvice({ ...client, accountState: "signedOut" }, at);
  };
  expect(advice({})?.next?.label).toBe("Home");
  for (const accountState of ["exhausted", "throttled", "stale", "signedOut", "unknown"] as const)
    expect(advice({ accountState })?.next).toBeUndefined();
  const old = advice({ observedAt: at - 2 * 3600_000 });
  expect([old?.next, old?.unsure]).toEqual([undefined, true]);
  expect(advice({ accountState: "exhausted" })?.unsure).toBe(false);
  // Not known to be used up: no advice.
  for (const accountState of ["ok", "throttled", "unknown", "stale"] as const)
    expect(advice({}, account("Work", { selected: true, accountState }))).toBeUndefined();
  expect(limitAdvice(snapshot(undefined).clients[0], at)).toBeUndefined();
});

it("says that a new account was not checked yet", async () => {
  await setup(
    snapshot([account("Work", { accountState: "unknown", quotas: [], plan: null, observedAt: null })]),
  );
  expect(screen.getByText("Not checked yet. Refresh to see its status.")).toBeTruthy();
});

it("keeps every account header in one order: choice, name, plan, age, state, actions", async () => {
  const long = "Personal account for weekend work";
  await setup(
    snapshot([account(long, { selected: true, accountState: "exhausted", quotas: used(100) }), account("Home")]),
  );
  const header = (name: string) =>
    screen.getByRole("radio", { name }).closest("label")!.parentElement!;
  const parts = (name: string) =>
    [...header(name).querySelectorAll("input, strong, button, span:not(:has(*))")].map(
      (part) => part.getAttribute("type") === "radio" ? "radio" : part.ariaLabel ?? part.textContent,
    );
  const actions = (name: string) => [
    `Open a terminal to sign in to ${name}`,
    `Rename ${name}`,
    `Forget ${name}`,
  ];
  expect(parts("Default login")).toEqual(["radio", "Default login", "Pro", "just now"]);
  expect(parts(long)).toEqual(["radio", long, "Plus", "just now", "Limit reached", ...actions(long)]);
  expect(parts("Home")).toEqual(["radio", "Home", "Plus", "just now", ...actions("Home")]);
  // A cut name is still there in full, and the windows come right below.
  expect(screen.getByTitle(long).tagName).toBe("LABEL");
  expect(header(long).nextElementSibling?.tagName).toBe("UL");
  for (const button of header(long).querySelectorAll("button"))
    expect(button.title).toBe(button.getAttribute("aria-label"));

  press("Rename Home");
  flush();
  expect(header("Home").contains(screen.getByRole("textbox", { name: "Account name" }))).toBe(true);
  expect(header("Home").textContent).not.toContain("Plus");
});

it("says that the default login was not read, beside an account that was", async () => {
  const first = snapshot([account("Work")]);
  Object.assign(first.clients[0], { accountState: "unknown", plan: undefined, quotas: [] });
  await setup(first);
  expect(screen.getByText("Not checked yet. Refresh to see its status.")).toBeTruthy();
  expect(screen.getAllByText("30% used")).toHaveLength(1);
});

it("tells that the default login was replaced, and never puts its old numbers back", async () => {
  for (const accounts of [undefined, [account("Work")]]) {
    const { request } = await setup(snapshot(accounts));
    expect(screen.getByText("5% used")).toBeTruthy();
    const show = async (more: Partial<UsageSnapshot["clients"][number]>, text: string) => {
      const next = snapshot(accounts);
      Object.assign(next.clients[0], { plan: undefined, quotas: [], accountState: "unknown" }, more);
      request.mockResolvedValue(next);
      const refresh = screen.getByRole<HTMLButtonElement>("button", { name: "Refresh" });
      await waitFor(() => expect(refresh.disabled).toBe(false));
      fireEvent.click(refresh);
      expect(await screen.findByText(text)).toBeTruthy();
    };
    // This page did not see the change happen, only the reading that failed after it.
    await show({ defaultLogin: "unchecked", quotaNote: "No answer.", observedAt: at }, "No answer.");
    expect(screen.queryByText("5% used")).toBeNull();
    await show({ defaultLogin: "unchecked", quotaPending: true }, "Not checked yet");
    expect(screen.queryByText("Reading quota…")).toBeNull();
    const { plan, quotas, accountState } = snapshot([]).clients[0];
    const line = "Default login changed outside Tyller";
    await show({ plan, quotas, accountState, defaultLogin: "changed" }, line);
    expect(screen.getByText("5% used")).toBeTruthy();
    await show({ plan, quotas: [{ ...quotas[0], usedPercent: 6 }], accountState, defaultLogin: "same" }, "6% used");
    expect(screen.queryByText(line)).toBeNull();
    cleanup();
  }
});
