import { setRemoteContext } from "@/core/remoteWorkspace";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import UsagePanel, { type UsageSnapshot } from "../UsagePanel";
import type { UsageRequest } from "../usageSource";

afterEach(() => {
  cleanup();
  setRemoteContext(null);
  vi.useRealTimers();
});

type Action = Parameters<UsageRequest>[1];
type Request = (spaceId: string, action: Action) => Promise<UsageSnapshot>;

const now = () => Date.now();

function snapshot(overrides: Partial<UsageSnapshot> = {}): UsageSnapshot {
  return {
    enabled: true,
    partial: false,
    updatedAt: now(),
    clients: [],
    rows: [],
    ...overrides,
  };
}

function setup(initial?: UsageSnapshot | Error, remote = false) {
  const [spaceId, changeSpace] = createSignal("space-a");
  const request = vi.fn<Request>();
  if (initial instanceof Error) request.mockRejectedValue(initial);
  else request.mockResolvedValue(initial ?? snapshot());
  const close = vi.fn();
  const view = render(() => (
    <UsagePanel
      spaceId={spaceId()}
      remote={remote}
      close={close}
      request={request}
    />
  ));
  flush();
  return { view, request, close, spaceId, changeSpace };
}

function localStartOfDay(date = new Date()) {
  return new Date(
    date.getFullYear(),
    date.getMonth(),
    date.getDate(),
  ).getTime();
}

function row(
  overrides: Partial<UsageSnapshot["rows"][number]> = {},
): UsageSnapshot["rows"][number] {
  return {
    at: localStartOfDay() + 1000,
    provider: "claude",
    session: "sess-abc",
    worker: "worker-1",
    model: "model-a",
    input: 100,
    output: 20,
    cacheRead: 5,
    cacheWrite: 2,
    costMicros: 30_000,
    ...overrides,
  };
}

function total(view: ReturnType<typeof setup>["view"]) {
  return view.getByRole("group", { name: "Total" }).textContent;
}

async function choose(
  view: ReturnType<typeof setup>["view"],
  filter: string,
  option: string | RegExp,
) {
  fireEvent.click(view.getByRole("button", { name: new RegExp(`^${filter}`) }));
  fireEvent.click(await screen.findByRole("option", { name: option }));
  flush();
}

it("reads on mount, renders clients, quotas and explanations, and refreshes or closes", async () => {
  const data = snapshot({
    partial: true,
    missing: ["pruned", "reading"],
    updatedAt: 1_700_000_000_000,
    clients: [
      {
        provider: "claude",
        name: "Claude",
        installed: true,
        version: "2.1.0",
        auth: "unknown",
        quotas: [
          {
            windowMinutes: 300,
            usedPercent: 42.5,
            resetsAt: now() + 3_600_000,
            at: 1_700_000_000_000,
          },
          {
            windowMinutes: 10080,
            usedPercent: 10,
            resetsAt: null,
            at: 1_700_000_000_000,
            label: "Fable",
          },
        ],
      },
      {
        provider: "codex",
        name: "Codex",
        installed: false,
        version: null,
        auth: "",
        quotas: [],
      },
    ],
  });
  const { view, request, close } = setup(data);
  await waitFor(() => expect(request).toHaveBeenCalledWith("space-a", "read"));
  expect(await view.findByText("5-hour")).toBeTruthy();
  expect(view.getByText(/42\.5% used/)).toBeTruthy();
  expect(view.getByText("7-day · Fable")).toBeTruthy();
  expect(view.getByText(/^updated \d+d ago$/)).toBeTruthy();
  expect(view.getByText("Signed in")).toBeTruthy();
  expect(view.queryByText(/Auth:/)).toBeNull();
  expect(view.queryByText("Version unavailable")).toBeNull();
  expect(view.getByText("Not installed")).toBeTruthy();
  expect(
    view.getByText("Partial data: oldest records removed, still reading logs"),
  ).toBeTruthy();
  expect(
    view.getByText(/recorded spend belongs to this workspace/i),
  ).toBeTruthy();
  expect(view.queryByText("Session usage collection")).toBeNull();
  expect(view.queryByText(/% remaining/)).toBeNull();
  expect(view.queryByText("Listening on 42.5% used")).toBeNull();

  request.mockResolvedValueOnce(snapshot());
  fireEvent.click(view.getByRole("button", { name: "Refresh" }));
  await waitFor(() =>
    expect(request).toHaveBeenLastCalledWith("space-a", "refresh"),
  );
  fireEvent.click(view.getByRole("button", { name: "Close usage panel" }));
  expect(close).toHaveBeenCalledTimes(1);
});

it("explains why no quota is shown per provider with one sentence", async () => {
  const clients = [
    {
      provider: "claude",
      name: "Claude",
      installed: true,
      version: "2.1.0",
      auth: "Authenticated",
      quotas: [],
      quotaNote: "Claude's login has expired. Open Claude once to renew it.",
    },
    {
      provider: "codex",
      name: "Codex",
      installed: true,
      version: "0.5.0",
      auth: "Authenticated",
      quotas: [],
      quotaNote: "Codex did not report its quota.",
    },
    {
      provider: "agy",
      name: "agy",
      installed: true,
      version: "1.1.10",
      auth: "Unknown",
      quotas: [],
      quotaNote: "Update agy to see its quota.",
    },
  ];
  const { view } = setup(snapshot({ clients }));
  expect(
    await view.findByText(
      "Claude's login has expired. Open Claude once to renew it.",
    ),
  ).toBeTruthy();
  expect(view.getByText("Codex did not report its quota.")).toBeTruthy();
  expect(view.getByText("Update agy to see its quota.")).toBeTruthy();
  expect(view.queryByText("Quota unavailable")).toBeNull();
});

it("shows only Not installed for a missing program", async () => {
  const { view } = setup(
    snapshot({
      enabled: true,
      clients: [
        {
          provider: "claude",
          name: "Claude",
          installed: false,
          version: null,
          auth: "Unknown",
          quotas: [],
        },
      ],
    }),
  );
  expect(await view.findByText("Not installed")).toBeTruthy();
  expect(view.getByText("Claude")).toBeTruthy();
  expect(view.queryByText("Version unavailable")).toBeNull();
  expect(view.queryByText("Auth: unknown")).toBeNull();
  expect(view.queryByText("No quota reported yet.")).toBeNull();
});

it("counts down to a reset, says a period once and marks a nearly used quota", async () => {
  vi.useFakeTimers({ now: 1_700_000_000_000 });
  const m = 60_000;
  const quota = (windowMinutes: number, left: number, label?: string, usedPercent = 5) =>
    ({ windowMinutes, usedPercent, resetsAt: now() + left, at: now() - 3 * m, label });
  const { view, request } = setup(snapshot({ enabled: false, clients: [{
    provider: "agy", name: "agy", installed: true, version: "1.6.4", auth: "authenticated",
    quotas: [quota(300, 243 * m, "Gemini 5-hour"), quota(10080, (5 * 1440 + 14 * 60 + 9) * m, "Partner weekly", 85)],
  }] }));
  await flushAll();
  const rows = () => view.getAllByRole("listitem").map((item) => item.textContent?.split(",")[0]);
  expect(rows()).toEqual([
    "5-hour · Gemini5% usedresets in 4h 3m",
    "7-day · Partner85% usedresets in 5d 14h",
  ]);
  expect(view.getByText("updated 3m ago")).toBeTruthy();
  expect(view.getAllByRole("listitem")[0].title).toMatch(/^5-hour · Gemini, 5% used, resets .*2023/);
  expect(view.getByText("85% used").className).toContain("amber");
  expect(view.getByText("5% used").className).not.toContain("amber");
  vi.advanceTimersByTime(3 * m);
  await flushAll();
  expect(rows()[0]).toBe("5-hour · Gemini5% usedresets in 4h");
  expect(view.getByText("updated 6m ago")).toBeTruthy();
  expect(request).toHaveBeenCalledTimes(1);
});

it("keeps client name, version and login state on one line", async () => {
  const { view } = setup(
    snapshot({
      clients: [
        {
          provider: "claude",
          name: "Claude",
          installed: true,
          version: "2.1.0",
          auth: "Authenticated",
          quotas: [],
        },
      ],
    }),
  );
  const name = await view.findByText("Claude");
  const line = name.parentElement as HTMLElement;
  expect(line.className).toContain("whitespace-nowrap");
  expect(line.className).not.toContain("flex-wrap");
  expect(line.contains(view.getByText("2.1.0"))).toBe(true);
  expect(line.contains(view.getByText("Signed in"))).toBe(true);
  expect(line.textContent).not.toContain("Installed");
  expect(line.textContent).not.toContain("Not installed");
});

it("shows Coordinator replies from just after local midnight and filters by them", async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2026, 11, 30, 2, 17).getTime());
  const { view } = setup(
    snapshot({
      rows: [
        row({ workerName: "Builder" }),
        row({
          at: new Date(2026, 11, 30, 0, 47).getTime(),
          provider: "codex",
          session: "coordinator:codex",
          worker: "coordinator",
          workerName: "Coordinator",
          model: "",
          input: 80_000,
          output: 300,
          cacheRead: 6000,
          cacheWrite: 0,
          costMicros: null,
        }),
      ],
    }),
  );
  await waitFor(() => expect(view.getAllByRole("listitem")).toHaveLength(2));
  await choose(view, "Worker", "Coordinator");
  await waitFor(() => expect(view.getAllByRole("listitem")).toHaveLength(1));
  const text = view.getByRole("listitem").textContent;
  expect(text).toContain("Coordinator");
  expect(text).toContain("86.3K tokens · 1 message");
  expect(view.container.textContent).toContain("without a price");
});

it("gives the range buttons and both custom dates room for touch", async () => {
  const { view } = setup();
  const range = await view.findByRole("group", { name: "Date range" });
  expect(range.classList.contains("pointer-coarse:[&>button]:min-w-11")).toBe(
    true,
  );
  expect(range.classList.contains("pointer-coarse:[&>button]:min-h-11")).toBe(
    true,
  );
  for (const name of ["Day", "Week", "Month", "Custom"]) {
    const button = view.getByRole("button", { name });
    expect(button.parentElement).toBe(range);
    fireEvent.click(button);
    flush();
    expect(button.getAttribute("aria-pressed")).toBe("true");
  }
  for (const label of ["From date", "To date"]) {
    const date = view.getByLabelText(label);
    expect(
      date.closest('[class~="pointer-coarse:[&_input]:min-h-11"]'),
    ).toBeTruthy();
  }
});

it("filters rows by provider, model, session, worker and local date range", async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2026, 5, 15, 12).getTime());
  const data = snapshot({
    clients: [
      { ...readyClient(), quotas: [] },
      { ...readyClient(), quotas: [], provider: "codex", name: "Codex" },
    ],
    rows: [
      row({
        provider: "claude",
        model: "model-a",
        session: "s-1",
        worker: "w-1",
        workerName: "Builder",
      }),
      row({
        provider: "codex",
        model: "model-b",
        session: "s-2",
        worker: null,
        costMicros: null,
        at: localStartOfDay() - 1000,
      }),
      {
        ...row({
          provider: "claude",
          model: "model-b",
          session: "s-3",
          worker: null,
          costMicros: null,
        }),
        at: new Date(2026, 2, 10, 12).getTime(),
      },
    ],
  });
  const { view } = setup(data);
  const records = () => view.getAllByRole("listitem");
  await waitFor(() => expect(records()).toHaveLength(1));
  expect(view.getByText(/^Builder · /)).toBeTruthy();
  expect(total(view)).toContain("$0.03");
  expect(total(view)).toContain("In: 100 Out: 20");
  expect(records()[0].textContent).toContain("127 tokens · 1 message");

  fireEvent.click(view.getByRole("button", { name: "Week" }));
  flush();
  await waitFor(() => expect(records()).toHaveLength(1));

  fireEvent.click(view.getByRole("button", { name: "Month" }));
  flush();

  fireEvent.click(view.getByRole("button", { name: "Custom" }));
  flush();
  fireEvent.change(view.getByLabelText("From date"), {
    target: { value: "2026-03-10" },
  });
  flush();
  fireEvent.change(view.getByLabelText("To date"), {
    target: { value: "2026-03-10" },
  });
  flush();
  expect(await view.findByText(/^Claude · Mar 10/)).toBeTruthy();
  expect(records()).toHaveLength(1);
  expect(view.getAllByText("No price")).toHaveLength(2);
  expect(view.queryByText(/s-3/)).toBeNull();

  fireEvent.click(view.getByRole("button", { name: "Day" }));
  flush();
  // One worker only: nothing to choose.
  expect(view.queryByRole("button", { name: /^Worker/ })).toBeNull();
  await choose(view, "Provider", "Codex");
  expect(view.queryAllByRole("listitem")).toHaveLength(0);
  expect(view.getByText("No usage in this range.")).toBeTruthy();
});

it("renders per-row estimates separately from actual cost and keeps zero distinct from unknown", async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2026, 5, 15, 12).getTime());
  const data = snapshot({
    rows: [
      row({
        session: "actual",
        workerName: "actual",
        costMicros: 30_000,
        estimatedCostMicros: 999_000,
        rateVersion: "2025-12-22",
      }),
      row({
        session: "estimated",
        workerName: "estimated",
        costMicros: null,
        estimatedCostMicros: 500_000,
        rateVersion: "2025-12-22",
      }),
    ],
  });
  const { view } = setup(data);
  const records = () => view.getAllByRole("listitem");
  await waitFor(() => expect(records()).toHaveLength(2));

  // Actual row: no estimate shown, never double counted.
  expect(view.getByText(/^actual · /)).toBeTruthy();
  const actualItem = records().find((li) =>
    li.textContent?.includes("actual"),
  )!;
  expect(actualItem.textContent).toContain("$0.03");
  expect(actualItem.textContent).not.toContain("~");
  const estimatedItem = records().find((li) =>
    li.textContent?.includes("estimated"),
  )!;
  expect(estimatedItem.textContent).toContain("~$0.50");

  // Totals: actual total stays $0.03, separate estimate sums only the
  // estimate-only row; actual row's estimate is excluded.
  expect(total(view)).toContain(
    "$0.03 + ~$0.50 estimated, not billed · rate 2025-12-22",
  );

  // Filter hides the estimated row: estimate total disappears.
  fireEvent.click(view.getByRole("button", { name: "Custom" }));
  flush();
  fireEvent.change(view.getByLabelText("From date"), {
    target: { value: "2026-06-15" },
  });
  flush();
  fireEvent.change(view.getByLabelText("To date"), {
    target: { value: "2026-06-15" },
  });
  await choose(view, "Session", /^actual/);
  await waitFor(() => expect(records()).toHaveLength(1));
  expect(view.queryByText(/~/)).toBeNull();
  expect(total(view)).toContain("$0.03");
});

it("distinguishes zero estimate from missing estimate", async () => {
  const data = snapshot({
    rows: [
      row({
        session: "zero",
        workerName: "zero",
        costMicros: null,
        estimatedCostMicros: 0,
        rateVersion: "2025-12-22",
      }),
      row({
        session: "unknown",
        workerName: "unknown",
        costMicros: null,
        estimatedCostMicros: null,
        rateVersion: null,
      }),
    ],
  });
  const { view } = setup(data);
  const records = () => view.getAllByRole("listitem");
  await waitFor(() => expect(records()).toHaveLength(2));
  const zeroItem = records().find((li) => li.textContent?.includes("zero"))!;
  expect(zeroItem.textContent).toContain("~$0.00");
  const unknownItem = records().find((li) =>
    li.textContent?.includes("unknown"),
  )!;
  expect(unknownItem.textContent).toContain("No price");
  expect(total(view)).toContain(
    "~$0.00 estimated, not billed · rate 2025-12-22 · 1 message without a price",
  );
});

it("keeps recording controls at the end of recorded spend", async () => {
  const { view, request } = setup(snapshot({ enabled: false }));
  expect(await view.findByText("Recorded spend")).toBeTruthy();
  expect(view.queryByText("Session usage collection")).toBeNull();
  expect(view.queryByText("Enable collection")).toBeNull();
  expect(view.getByRole("button", { name: "Start recording" })).toBeTruthy();

  request.mockResolvedValueOnce(snapshot({ enabled: true, rows: [row()] }));
  fireEvent.click(view.getByRole("button", { name: "Start recording" }));
  await waitFor(() =>
    expect(request).toHaveBeenLastCalledWith("space-a", "enable"),
  );
  expect(
    await view.findByRole("button", { name: "Stop recording" }),
  ).toBeTruthy();
  await waitFor(() =>
    expect(view.getByRole("button", { name: "Clear history" })).toHaveProperty(
      "disabled",
      false,
    ),
  );

  fireEvent.click(view.getByRole("button", { name: "Clear history" }));
  expect(
    await view.findByRole("group", { name: "Confirm clear history" }),
  ).toBeTruthy();
  expect(request).not.toHaveBeenCalledWith("space-a", "clear");
  request.mockResolvedValueOnce(snapshot({ enabled: true, rows: [] }));
  fireEvent.click(view.getByRole("button", { name: "Confirm clear" }));
  await waitFor(() =>
    expect(request).toHaveBeenLastCalledWith("space-a", "clear"),
  );

  request.mockResolvedValueOnce(snapshot({ enabled: false }));
  await waitFor(() =>
    expect(view.getByRole("button", { name: "Stop recording" })).toHaveProperty(
      "disabled",
      false,
    ),
  );
  fireEvent.click(view.getByRole("button", { name: "Stop recording" }));
  await waitFor(() =>
    expect(request).toHaveBeenLastCalledWith("space-a", "disable"),
  );
  expect(
    await view.findByRole("button", { name: "Start recording" }),
  ).toBeTruthy();
});

it("hides recording controls in a limited browser and asks for full access", async () => {
  const { view, request } = setup(snapshot({ enabled: false }), true);
  expect(
    await view.findByText("Changing recording needs full access."),
  ).toBeTruthy();
  expect(view.queryByText(/host desktop app/i)).toBeNull();
  expect(view.queryByRole("button", { name: "Start recording" })).toBeNull();
  expect(view.queryByRole("button", { name: "Stop recording" })).toBeNull();
  expect(view.queryByRole("button", { name: "Clear history" })).toBeNull();
  expect(request).toHaveBeenCalledWith("space-a", "read");
});

it("shows recording controls in a browser with full access", async () => {
  setRemoteContext({
    session: { id: "browser", label: "remote" },
    grant: { input: true, tabs: true, app: true },
    documentNonce: "a".repeat(32),
  });
  const { view, request } = setup(snapshot({ enabled: false }), true);
  const enable = await view.findByRole("button", {
    name: "Start recording",
  });
  expect(view.queryByText("Changing recording needs full access.")).toBeNull();
  expect(view.queryByText(/host desktop app/i)).toBeNull();
  request.mockResolvedValueOnce(snapshot({ enabled: true }));
  fireEvent.click(enable);
  await waitFor(() =>
    expect(request).toHaveBeenLastCalledWith("space-a", "enable"),
  );
  expect(
    await view.findByRole("button", { name: "Stop recording" }),
  ).toBeTruthy();
  expect(view.getByRole("button", { name: "Clear history" })).toBeTruthy();
});

async function flushAll() {
  await Promise.resolve();
  flush();
  await Promise.resolve();
  flush();
}

function pendingClient() {
  return {
    provider: "claude",
    name: "Claude",
    installed: true,
    version: "2.1.0",
    auth: "Authenticated",
    quotaPending: true,
    quotas: [],
  };
}

function readyClient() {
  return {
    provider: "claude",
    name: "Claude",
    installed: true,
    version: "2.1.0",
    auth: "Authenticated",
    quotaPending: false,
    quotas: [
      {
        windowMinutes: 300,
        usedPercent: 25,
        resetsAt: now() + 3_600_000,
        at: now(),
      },
    ],
  };
}

it("polls while a provider is still reading and stops once filled in", async () => {
  vi.useFakeTimers();
  const request = vi
    .fn<Request>()
    .mockResolvedValueOnce(snapshot({ clients: [pendingClient()] }))
    .mockResolvedValueOnce(snapshot({ clients: [readyClient()] }));
  const view = render(() => (
    <UsagePanel
      spaceId="space-a"
      remote={false}
      close={vi.fn()}
      request={request}
    />
  ));
  await flushAll();
  expect(request).toHaveBeenCalledTimes(1);
  expect(view.getByText("Reading quota…")).toBeTruthy();

  vi.advanceTimersByTime(1000);
  await flushAll();
  expect(request).toHaveBeenCalledTimes(2);
  expect(view.getByText(/25% used/)).toBeTruthy();
  expect(view.queryByText("Reading quota…")).toBeNull();

  request.mockResolvedValue(snapshot());
  vi.advanceTimersByTime(5000);
  await flushAll();
  expect(request.mock.calls.map(([, action]) => action)).toEqual([
    "read",
    "read",
    "follow",
  ]);
  expect(view.getByText(/25% used/)).toBeTruthy();
});

it("reads once when the panel closes while a provider is pending", async () => {
  vi.useFakeTimers();
  const request = vi
    .fn<Request>()
    .mockResolvedValue(snapshot({ clients: [pendingClient()] }));
  const view = render(() => (
    <UsagePanel
      spaceId="space-a"
      remote={false}
      close={vi.fn()}
      request={request}
    />
  ));
  await flushAll();
  expect(request).toHaveBeenCalledTimes(1);
  view.unmount();
  vi.advanceTimersByTime(60 * 60 * 1000);
  await flushAll();
  expect(request).toHaveBeenCalledTimes(1);
});

it("refreshes every 15 minutes while open and visible, not while hidden", async () => {
  vi.useFakeTimers();
  const request = vi
    .fn<Request>()
    .mockResolvedValue(snapshot({ enabled: false, clients: [] }));
  const view = render(() => (
    <UsagePanel
      spaceId="space-a"
      remote={false}
      close={vi.fn()}
      request={request}
    />
  ));
  await flushAll();
  expect(request).toHaveBeenCalledTimes(1);
  vi.advanceTimersByTime(15 * 60 * 1000);
  await flushAll();
  expect(request).toHaveBeenCalledTimes(2);
  expect(request).toHaveBeenLastCalledWith("space-a", "read");
  view.unmount();

  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    get: () => "hidden",
  });
  const hiddenRequest = vi
    .fn<Request>()
    .mockResolvedValue(snapshot({ enabled: false, clients: [] }));
  const hiddenView = render(() => (
    <UsagePanel
      spaceId="space-a"
      remote={false}
      close={vi.fn()}
      request={hiddenRequest}
    />
  ));
  await flushAll();
  expect(hiddenRequest).not.toHaveBeenCalled();
  vi.advanceTimersByTime(15 * 60 * 1000);
  await flushAll();
  expect(hiddenRequest).not.toHaveBeenCalled();
  Reflect.deleteProperty(document, "visibilityState");
  document.dispatchEvent(new Event("visibilitychange"));
  await flushAll();
  expect(hiddenRequest).toHaveBeenCalledTimes(1);
  hiddenView.unmount();
});

it("counts new messages of a running session without moving or folding its row", async () => {
  vi.useFakeTimers();
  const start = localStartOfDay();
  const older = row({ session: "s-1", workerName: "Older", at: start + 1000 });
  const newer = row({ session: "s-2", workerName: "Newer", at: start + 2000 });
  const request = vi
    .fn<Request>()
    .mockResolvedValueOnce(snapshot({ rows: [older, newer] }))
    .mockResolvedValueOnce(snapshot({ rows: [{ ...older }, { ...newer }] }))
    .mockResolvedValue(
      snapshot({
        rows: [
          { ...older },
          { ...newer },
          row({
            session: "s-1",
            workerName: "Older",
            at: start + 3000,
            model: "model-b",
            input: 1,
            output: 7,
          }),
        ],
      }),
    );
  const view = render(() => (
    <UsagePanel
      spaceId="space-a"
      remote={true}
      close={vi.fn()}
      request={request}
    />
  ));
  await flushAll();
  const shown = view.getAllByRole("listitem");
  expect(shown.map((item) => item.textContent?.slice(0, 5))).toEqual([
    "Newer",
    "Older",
  ]);
  const details = shown[1].querySelector("details") as HTMLDetailsElement;
  details.open = true;
  fireEvent(details, new Event("toggle"));
  flush();
  expect(shown[1].textContent).toContain("In: 100 Out: 20");

  vi.advanceTimersByTime(5000);
  await flushAll();
  expect(request).toHaveBeenLastCalledWith("space-a", "follow");
  vi.advanceTimersByTime(5000);
  await flushAll();
  const after = view.getAllByRole("listitem");
  expect(after).toHaveLength(2);
  expect(after[0]).toBe(shown[0]);
  expect(after[1]).toBe(shown[1]);
  expect(details.open).toBe(true);
  expect(after[1].textContent).toContain("2 messages");
  expect(after[1].textContent).toContain("model-a +1");
  // The session, then each model.
  expect(after[1].textContent).toContain("In: 101 Out: 27");
  expect(after[1].textContent).toMatch(/model-b.*In: 1 Out: 7/);
  view.unmount();
  vi.advanceTimersByTime(60_000);
  expect(request).toHaveBeenCalledTimes(3);
});

it("shows cents, and says when an amount is smaller", async () => {
  const { view } = setup(
    snapshot({
      rows: [
        row({ session: "a", workerName: "tiny", costMicros: 9_999 }),
        row({ session: "b", workerName: "cent", costMicros: 10_000 }),
        row({ session: "c", workerName: "more", costMicros: 1_234_567 }),
      ],
    }),
  );
  await view.findByText(/^tiny/);
  const text = (name: string) =>
    view
      .getAllByRole("listitem")
      .find((item) => item.textContent?.startsWith(name))?.textContent;
  expect(text("tiny")).toContain("<$0.01");
  expect(text("cent")).toMatch(/[^<]\$0\.01/);
  expect(text("more")).toContain("$1.23127 tokens");
});

it("tells two sessions of one minute apart", async () => {
  const at = localStartOfDay() + 1000;
  const { view } = setup(
    snapshot({
      clients: [readyClient()],
      rows: [
        row({ at, session: "a".repeat(64), worker: null }),
        row({ at, session: "b".repeat(64), worker: null }),
      ],
    }),
  );
  expect(await view.findByText(/^Claude · .*\(2\)$/)).toBeTruthy();
  expect(view.queryByText(/aaaa|bbbb/)).toBeNull();
});

it("shows a denied state without exposing rows", async () => {
  const { view, request } = setup(new Error("Permission denied"));
  expect(await view.findByText("Access denied")).toBeTruthy();
  expect(
    view.getByText(/Nothing is read until permission is granted/i),
  ).toBeTruthy();
  expect(view.queryByRole("list", { name: "Sessions" })).toBeNull();
  expect(view.getByRole("button", { name: "Refresh" })).toHaveProperty(
    "disabled",
    true,
  );
  expect(request).toHaveBeenCalledTimes(1);
});

it("treats a plain structured forbidden error on refresh as denied and clears prior data", async () => {
  const { view, request } = setup(
    snapshot({ rows: [row({ workerName: "stale-after-denial" })] }),
  );
  expect(await view.findByText(/^stale-after-denial/)).toBeTruthy();

  request.mockRejectedValueOnce({
    code: "forbidden",
    message: "usage permission required",
  });
  fireEvent.click(view.getByRole("button", { name: "Refresh" }));
  expect(await view.findByText("Access denied")).toBeTruthy();
  expect(view.queryByText(/^stale-after-denial/)).toBeNull();
  expect(view.queryByText("usage permission required")).toBeNull();
  expect(view.getByRole("button", { name: "Refresh" })).toHaveProperty(
    "disabled",
    true,
  );
});

it("keeps a plain structured non-forbidden error retryable", async () => {
  const request = vi
    .fn<Request>()
    .mockRejectedValue({ code: "unavailable", message: "host unavailable" });
  const view = render(() => (
    <UsagePanel
      spaceId="space-a"
      remote={false}
      close={vi.fn()}
      request={request}
    />
  ));
  flush();
  expect(await view.findByText("host unavailable")).toBeTruthy();
  expect(view.queryByText("Access denied")).toBeNull();
  expect(view.getByRole("button", { name: "Refresh" })).toHaveProperty(
    "disabled",
    false,
  );
});

it("keeps non-denial errors retryable and shows stale quota wording", async () => {
  const { view } = setup(new Error("host unavailable"));
  expect(await view.findByText("host unavailable")).toBeTruthy();
  expect(view.queryByText("Access denied")).toBeNull();

  cleanup();
  const data = snapshot({
    clients: [
      {
        provider: "claude",
        name: "Claude",
        installed: true,
        version: "1.0.0",
        auth: "authenticated",
        quotas: [
          {
            windowMinutes: 45,
            usedPercent: 100,
            resetsAt: now() - 1000,
            at: now() - 5000,
          },
        ],
      },
    ],
  });
  const second = setup(data);
  expect(await second.view.findByText("45-minute")).toBeTruthy();
  expect(second.view.getByText(/reset time passed/)).toBeTruthy();
  expect(second.view.getByText("Signed in")).toBeTruthy();
  expect(second.view.queryByText(/Auth:/)).toBeNull();
});

it("ignores a stale response after switching spaces", async () => {
  const [spaceId, changeSpace] = createSignal("space-a");
  const pending = new Map<string, (data: UsageSnapshot) => void>();
  const request = vi.fn(
    (id: string, action: Action) =>
      new Promise<UsageSnapshot>((resolve) => {
        pending.set(`${id}:${action}`, resolve);
      }),
  );
  const view = render(() => (
    <UsagePanel
      spaceId={spaceId()}
      remote={false}
      close={vi.fn()}
      request={request}
    />
  ));
  flush();
  await waitFor(() => expect(request).toHaveBeenCalledWith("space-a", "read"));
  changeSpace("space-b");
  flush();
  await waitFor(() => expect(request).toHaveBeenCalledWith("space-b", "read"));
  pending.get("space-b:read")!(
    snapshot({ rows: [row({ workerName: "fresh" })] }),
  );
  expect(await view.findByText(/^fresh/)).toBeTruthy();
  pending.get("space-a:read")!(
    snapshot({ rows: [row({ workerName: "stale" })] }),
  );
  await Promise.resolve();
  flush();
  expect(view.queryByText(/^stale/)).toBeNull();
  expect(view.getByText(/^fresh/)).toBeTruthy();
});

it("shows Signed in, Not signed in or no login words at all", async () => {
  const { view } = setup(
    snapshot({
      clients: [
        {
          provider: "claude",
          name: "Claude",
          installed: true,
          version: "2.1.0",
          auth: "Unknown",
          quotas: [
            {
              windowMinutes: 300,
              usedPercent: 10,
              resetsAt: now() + 3_600_000,
              at: now(),
            },
          ],
        },
      ],
    }),
  );
  expect(await view.findByText("Signed in")).toBeTruthy();
  expect(view.queryByText(/Auth:/)).toBeNull();
  cleanup();

  const second = setup(
    snapshot({
      clients: [
        {
          provider: "codex",
          name: "Codex",
          installed: true,
          version: "0.5.0",
          auth: "NotAuthenticated",
          quotas: [],
          quotaNote: "Codex is not signed in. Run codex login once.",
        },
        {
          provider: "agy",
          name: "agy",
          installed: true,
          version: "1.5.22",
          auth: "Unknown",
          quotas: [],
          quotaNote: "agy reported no quota.",
        },
      ],
    }),
  );
  expect(await second.view.findByText("Not signed in")).toBeTruthy();
  expect(second.view.queryByText("Signed in")).toBeNull();
  expect(second.view.queryByText(/Auth:/)).toBeNull();
});

it("says what state the account is in, with its plan, and drops only a signed-out login's windows", async () => {
  const words = {
    signedOut: "Not signed in",
    stale: "Login expired",
    throttled: "Status limited",
    exhausted: "Limit reached",
    ok: "Signed in",
  } as const;
  for (const [accountState, label] of Object.entries(words)) {
    const { view } = setup(
      snapshot({
        clients: [
          {
            ...readyClient(),
            plan: "Pro",
            accountState: accountState as keyof typeof words,
            quotaNote: accountState === "stale" ? "Claude's login has expired." : null,
          },
        ],
      }),
    );
    expect(await view.findByText(label)).toBeTruthy();
    expect(view.getByText("Pro")).toBeTruthy();
    expect(view.queryAllByText(/% used/).length > 0).toBe(accountState !== "signedOut");
    cleanup();
  }
});

it("shows the reason beside old windows, drops absurd reset times and marks buttons", async () => {
  const { view } = setup(
    snapshot({
      clients: [
        {
          provider: "claude",
          name: "Claude",
          installed: true,
          version: "2.1.0",
          auth: "Authenticated",
          quotaNote: "Claude's quota reply could not be read.",
          quotas: [
            {
              windowMinutes: 300,
              usedPercent: 25,
              resetsAt: 1e16,
              at: now() - 60_000,
            },
          ],
        },
      ],
    }),
  );
  expect(await view.findByText("5-hour")).toBeTruthy();
  expect(view.getByText("25% used")).toBeTruthy();
  expect(view.getByText("no reset time")).toBeTruthy();
  expect(
    view.getByText("Claude's quota reply could not be read."),
  ).toBeTruthy();
  expect(view.getByText("Signed in")).toBeTruthy();
  for (const button of view.getAllByRole("button")) {
    expect(button.getAttribute("data-slot")).toBe("button");
  }
});

it("keeps polling after an ordinary quiet-read error", async () => {
  vi.useFakeTimers();
  const request = vi
    .fn<Request>()
    .mockResolvedValueOnce(snapshot({ clients: [pendingClient()] }))
    .mockRejectedValueOnce(new Error("host unavailable"))
    .mockResolvedValueOnce(snapshot({ clients: [readyClient()] }));
  const view = render(() => (
    <UsagePanel
      spaceId="space-a"
      remote={false}
      close={vi.fn()}
      request={request}
    />
  ));
  await flushAll();
  expect(request).toHaveBeenCalledTimes(1);
  vi.advanceTimersByTime(1000);
  await flushAll();
  expect(request).toHaveBeenCalledTimes(2);
  expect(view.getByText("Reading quota…")).toBeTruthy();
  vi.advanceTimersByTime(1000);
  await flushAll();
  expect(request).toHaveBeenCalledTimes(3);
  expect(view.getByText(/25% used/)).toBeTruthy();
});

it("shows rows at once and fills version and login state on a poll", async () => {
  vi.useFakeTimers();
  const loading = snapshot({
    clients: [
      {
        provider: "claude",
        name: "Claude",
        installed: true,
        version: null,
        auth: "Unknown",
        quotas: [],
        inventoryPending: true,
      },
    ],
  });
  const loaded = snapshot({
    clients: [
      {
        provider: "claude",
        name: "Claude",
        installed: true,
        version: "2.1.0",
        auth: "NotAuthenticated",
        quotas: [],
        quotaNote:
          "Claude is not signed in with a Claude account, so there is no quota to show.",
        inventoryPending: false,
      },
    ],
  });
  const request = vi
    .fn<Request>()
    .mockResolvedValueOnce(loading)
    .mockResolvedValueOnce(loaded);
  const view = render(() => (
    <UsagePanel
      spaceId="space-a"
      remote={false}
      close={vi.fn()}
      request={request}
    />
  ));
  await flushAll();
  expect(view.getByText("Claude")).toBeTruthy();
  expect(view.getByText("Reading version…")).toBeTruthy();
  vi.advanceTimersByTime(1000);
  await flushAll();
  expect(request).toHaveBeenCalledTimes(2);
  expect(view.getByText("2.1.0")).toBeTruthy();
  expect(view.getByText("Not signed in")).toBeTruthy();
  expect(view.queryByText(/Auth:/)).toBeNull();
  vi.advanceTimersByTime(3000);
  await flushAll();
  expect(request).toHaveBeenCalledTimes(2);
});
