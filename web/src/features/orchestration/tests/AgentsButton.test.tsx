import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal, flush, onCleanup } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import AgentsButton from "../AgentsButton";

const topics = vi.hoisted(() => ({
  names: [] as string[],
  value: ((_name: string) => undefined) as (name: string) => unknown,
}));
vi.mock("@/core/state", () => ({
  useTopic: (name: string) => {
    topics.names.push(name);
    onCleanup(() => topics.names.splice(topics.names.indexOf(name), 1));
    return {
      get value() {
        return topics.value(name);
      },
    };
  },
}));

type Topic = { activationEpoch: number; revision: number; waiting: number };
let publish: (next: Record<string, Topic>) => void;
beforeEach(() => {
  const [value, setValue] = createSignal<Record<string, Topic>>({});
  topics.value = (name) => value()[name];
  publish = (next) => {
    setValue(next);
    flush();
  };
});
afterEach(cleanup);
const settle = async () => {
  await new Promise((resolve) => setTimeout(resolve));
  flush();
};
const at = (revision: number, waiting: number, activationEpoch = 1) => ({
  activationEpoch,
  revision,
  waiting,
});

function setup(options: { on?: boolean } = {}) {
  const [space, change] = createSignal("A");
  const [on, setOn] = createSignal(options.on ?? true);
  const send = vi.fn().mockResolvedValue({ waiting: 0 });
  const toggle = vi.fn();
  const view = render(() => (
    <AgentsButton
      key={`boot:${space()}:1`}
      spaceId={space()}
      activationEpoch={1}
      bootId="boot"
      on={on()}
      open={false}
      toggle={toggle}
      send={send}
    />
  ));
  flush();
  const name = (expected: string) =>
    view.getByRole("button", { name: expected });
  return { view, send, toggle, name, change, setOn };
}

it("asks for its own count only while on and something waits, and names it", async () => {
  const { view, send, toggle, name, setOn } = setup();
  publish({ "workers:A": at(1, 0) });
  await settle();
  expect(send).not.toHaveBeenCalled();
  name("Open Coordinator");

  send.mockResolvedValue({ waiting: 2 });
  publish({ "workers:A": at(2, 3) });
  await settle();
  expect(send.mock.calls).toEqual([
    [{ spaceId: "A", activationEpoch: 1, bootId: "boot", kind: "waiting" }],
  ]);
  // The badge is for the eye only. The name has the count in words.
  expect(view.getByText("2").getAttribute("aria-hidden")).toBe("true");
  fireEvent.click(name("Open Coordinator, 2 decisions waiting"));
  expect(toggle).toHaveBeenCalledOnce();

  send.mockResolvedValue({ waiting: 1 });
  publish({ "workers:A": at(3, 2) });
  await settle();
  name("Open Coordinator, 1 decision waiting");

  // Nothing waits any more: the count goes without another request.
  publish({ "workers:A": at(4, 0) });
  await settle();
  name("Open Coordinator");
  expect(send).toHaveBeenCalledTimes(2);

  setOn(false);
  flush();
  publish({ "workers:A": at(5, 2) });
  await settle();
  expect(view.getByRole("button", { name: "Open Coordinator" })).toBeTruthy();
  expect(send).toHaveBeenCalledTimes(2);
});

it("shows nothing for another activation or a device that may decide nothing", async () => {
  const { send, name } = setup();
  publish({ "workers:A": at(1, 1, 9) });
  await settle();
  expect(send).not.toHaveBeenCalled();
  publish({ "workers:A": at(2, 1) });
  await settle();
  expect(send).toHaveBeenCalledOnce();
  name("Open Coordinator");
});

it("never shows a count or a late reply of one Space in another", async () => {
  const { view, send, name, change } = setup();
  send.mockResolvedValueOnce({ waiting: 1 });
  publish({ "workers:A": at(1, 1) });
  await settle();
  name("Open Coordinator, 1 decision waiting");
  let late!: (result: { waiting: number }) => void;
  send.mockImplementationOnce(() => new Promise((r) => (late = r)));
  publish({ "workers:A": at(2, 3) });
  change("B");
  flush();
  expect(topics.names).toEqual(["workers:B"]);
  name("Open Coordinator");
  late({ waiting: 3 });
  await settle();
  name("Open Coordinator");
  view.unmount();
  expect(topics.names).toEqual([]);
});

it("keeps the word for wide headers and hides it visually when compact", () => {
  const { view } = setup();
  expect(view.getByText("Coordinator").className).toContain("max-sm:hidden");
  expect(view.getByText("Open Coordinator").className).toContain("sr-only");
  const button = view.getByRole("button", { name: /Open Coordinator/ });
  expect(button.className).not.toContain("max-sm:h-11");
  expect(button.className).toContain("agents-button");
  expect(button.className).not.toContain("max-sm:min-w-7");
});
