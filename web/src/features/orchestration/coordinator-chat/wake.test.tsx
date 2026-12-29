// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { record } from "./fixtures";
import { WakeSettings, wakeLabel, wakeText } from "./Wake";

afterEach(cleanup);
function panel(canManage: boolean, enabled = false, paused: string | null = null) {
  const request = vi.fn().mockResolvedValue({ kind: "changed" });
  const refresh = vi.fn();
  render(() => (
    <WakeSettings
      status={{ enabled, paused, hourly: 12, daily: 48, hourUsed: 3, dayUsed: 5, canManage }}
      canAssign={canManage}
      generation={2}
      disabled={false}
      tasks={[
        { id: 3, title: "Check", revision: 4, status: "planned" },
        { id: 4, title: "Closed", revision: 5, status: "done" },
      ]}
      request={request}
      refresh={refresh}
    />
  ));
  return { request, refresh };
}
it("shows usage and pause to viewers without spending controls", () => {
  panel(false, true, "Login required");
  expect(screen.getByText(/paused · Login required/).textContent).toContain("3 of 12");
  expect(screen.queryByText("Apply")).toBeNull();
  expect(screen.queryByText(/Assign #/)).toBeNull();
});
it("requires an explicit opt-in and submits the chosen limits", async () => {
  const { request, refresh } = panel(true);
  fireEvent.click(screen.getByLabelText("Enable automatic turns"));
  fireEvent.input(screen.getByLabelText("Per hour"), { target: { value: "7" } });
  fireEvent.click(screen.getByText("Apply"));
  await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
  expect(request).toHaveBeenCalledWith({
    kind: "configureWake", enabled: true, hourly: 7, daily: 48, generation: 2,
  });
});
it("assigns only open tasks at the displayed revision", async () => {
  const { request, refresh } = panel(true, true);
  expect(screen.queryByText(/Assign #4/)).toBeNull();
  fireEvent.click(screen.getByText(/Assign #3/));
  await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
  expect(request).toHaveBeenCalledWith({ kind: "assignWake", task: 3, revision: 4, generation: 2 });
});
it("uses host provenance to mark automatic turns", () => {
  const item = { kind: "user" as const, text: "Automatic turn", fingerprint: "fixture" };
  expect(wakeLabel({ ...record(1, ""), item })).toBeUndefined();
  expect(wakeLabel({ ...record(1, ""), item, source: "automatic" })).toBe("Automatic turn");
});

it.each([
  ["Automatic turn · 1 worker updates · 0 task updates . Review current work and follow up where needed.", "1 worker update"],
  ["Automatic turn · 0 worker updates · 2 task updates #3, #5. Review current work and follow up where needed.", "2 task updates #3, #5"],
  ["Missed work after restart · 10 worker updates · 1 task updates #3. Review current work and follow up where needed.", "Missed work after restart · 10 worker updates · 1 task update #3"],
  ["Worker update · Review task #7", "Review task #7"],
])("says what an automatic turn is about without its instruction", (text, shown) => {
  expect(wakeText(text)).toBe(shown);
});

it("allows the manager to opt out of delegated reviews separately",async()=>{
 const request=vi.fn().mockResolvedValue({kind:"changed"});
 render(()=><WakeSettings status={{follow:{enabled:true,pending:[],asked:[]},enabled:false,paused:null,hourly:12,daily:48,hourUsed:0,dayUsed:0,canManage:true}} canAssign generation={1} disabled={false} request={request} refresh={vi.fn()}/>);
 fireEvent.click(screen.getByLabelText("Automatically review delegated worker reports"));
 await waitFor(()=>expect(request).toHaveBeenCalledWith({kind:"configureFollow",enabled:false,generation:1}));
});

it("turns automatic tidying off for the Space, and only for a manager", async () => {
  const request = vi.fn().mockResolvedValue({ kind: "changed" });
  const status = { tidy: true, enabled: false, paused: null, hourly: 12, daily: 48, hourUsed: 0, dayUsed: 0, canManage: true };
  const view = render(() => <WakeSettings status={status} canAssign generation={3} disabled={false} request={request} refresh={vi.fn()} />);
  fireEvent.click(screen.getByRole("checkbox", { name: "Automatically tidy old memory notes", checked: true }));
  await waitFor(() => expect(request).toHaveBeenCalledWith({ kind: "configureTidy", enabled: false, generation: 3 }));
  view.unmount();
  render(() => <WakeSettings status={{ ...status, canManage: false }} canAssign={false} generation={3} disabled={false} request={request} refresh={vi.fn()} />);
  expect(screen.queryByText("Automatically tidy old memory notes")).toBeNull();
});

it.each([
  [{ enabled: false, follow: false }, "Off. Tyller asks you about open work."],
  [{ enabled: false, follow: true }, "Each report gets its own review. 9 automatic turns left now."],
  [{ enabled: true, follow: true }, "Reports are reviewed together in one turn. 9 automatic turns left now."],
  [{ enabled: true, follow: true, paused: "Login required" }, "Paused. Tyller asks you about open work."],
  [{ enabled: true, follow: true, paused: "Hourly limit reached" }, "Paused until the limit has room, then it goes on by itself."],
  [{ enabled: false, follow: true, dayUsed: 47 }, "Each report gets its own review. 1 automatic turn left now."],
  [{ enabled: false, follow: true, hourUsed: 12 }, "No turns left. Reports wait until there is room. 0 automatic turns left now."],
])("shows the mode that can run and the shared allowance", ({ follow, ...state }, text) => {
  render(() => <WakeSettings status={{ paused: null, hourly: 12, daily: 48, hourUsed: 3, dayUsed: 5, canManage: false, ...state, follow: { enabled: follow, pending: [], asked: [] } }} canAssign={false} generation={2} disabled={false} request={vi.fn()} refresh={vi.fn()} />);
  const line = screen.getByText(/Each review uses one model turn/);
  expect(line.textContent).toContain(text);
  expect(screen.queryByText("Stop automatic reviews")).toBeNull();
});

it("does not call reviews off while each report still gets one", () => {
  render(() => <WakeSettings status={{ enabled: false, paused: null, hourly: 12, daily: 48, hourUsed: 3, dayUsed: 5, canManage: true, follow: { enabled: true, pending: [], asked: [] } }} canAssign generation={2} disabled={false} request={vi.fn()} refresh={vi.fn()} />);
  expect(screen.getByText(/3 of 12 this hour/).textContent).toContain("Automatic turns for worker reports");
});

it("stops both modes and keeps the chosen limits", async () => {
  const request = vi.fn().mockResolvedValue({ kind: "changed" });
  const refresh = vi.fn();
  render(() => <WakeSettings status={{ enabled: true, paused: null, hourly: 7, daily: 9, hourUsed: 0, dayUsed: 0, canManage: true, follow: { enabled: true, pending: [], asked: [] } }} canAssign generation={2} disabled={false} request={request} refresh={refresh} />);
  fireEvent.click(screen.getByText("Stop automatic reviews"));
  await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
  expect(request.mock.calls.map(([action]) => action)).toEqual([
    { kind: "configureFollow", enabled: false, generation: 2 },
    { kind: "configureWake", enabled: false, hourly: 7, daily: 9, generation: 2 },
  ]);
});
