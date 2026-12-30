// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { record, reply } from "./fixtures";
import { HistoryRow } from "./HistoryRow";
import { rows } from "./history";
import { latestMessages } from "./JumpToLatest";
import { historySearch } from "./Search";

afterEach(() => {
  cleanup();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  window.getSelection()?.removeAllRanges();
});

const jump = () => screen.getByRole("button", { name: "Jump to latest" });

function conversation(height = 3443, end = 1881) {
  let resize!: () => void;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: () => void) {
        resize = callback;
      }
      observe() {}
      disconnect() {}
    },
  );
  const input = document.createElement("textarea");
  const log = document.createElement("div");
  const content = document.createElement("div");
  log.append(content);
  document.body.append(input, log);
  log.scrollIntoView = vi.fn();
  Object.defineProperty(log, "scrollTo", {
    value: ({ top }: ScrollToOptions) => scroll(top ?? 0),
  });
  let position = 0;
  let viewport = 128;
  Object.defineProperties(log, {
    scrollTop: {
      get: () => position,
      set: (value: number) => {
        position = Math.min(height - viewport, value);
      },
    },
    scrollHeight: { get: () => height },
    clientHeight: { get: () => viewport },
  });
  const row = rows([record(1, "reply", true)])[0];
  render(() => <HistoryRow row={{ ...row, user: "request" }} />, {
    container: content,
  });
  const answer = screen.getByText("reply").closest("article > div");
  const bubble = screen.getByText("request");
  Object.defineProperties(bubble, {
    offsetTop: { value: 1400 },
    offsetHeight: { value: 50 },
  });
  if (!answer) throw Error("Missing answer");
  Object.defineProperties(answer, {
    offsetTop: { value: 1480 },
    offsetHeight: { get: () => end - 1480 },
  });
  const decisions = Array.from({ length: 7 }, (_, index) => {
    const field = document.createElement("textarea");
    field.dataset.ownerQuestion = String(index);
    content.append(field);
    return field;
  });
  let latest!: ReturnType<typeof latestMessages>;
  let search!: ReturnType<typeof historySearch>;
  render(() => {
    search = historySearch(vi.fn(), () => log);
    latest = latestMessages(
      () => log,
      search,
      () => input,
    );
    return <latest.Jump />;
  });
  flush();
  function scroll(top: number) {
    log.scrollTop = top;
    fireEvent.scroll(log);
    flush();
  }
  function grow(amount: number, frame = viewport) {
    height += amount;
    end += amount;
    viewport = frame;
    resize();
    flush();
  }
  function visible() {
    expect(log.scrollTop).toBeLessThan(end);
    expect(log.scrollTop + viewport).toBeGreaterThanOrEqual(end);
    expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();
  }
  return {
    input,
    log,
    grow,
    scroll,
    visible,
    decisions,
    latest,
    search,
    answer,
  };
}

// At 200% the reviewer's screen coordinates are twice the log's layout units.
// Convert the end of the reply back to its position in the unscrolled history.
it.each([
  [360, 3443, 1154, 341, 1675.5, 120],
  [390, 2942, 2742.5, 341, -1703.75, 80],
  [844, 3268, 3068, 32, -2571.5, 120],
])(
  "reaches the reply from either side and the decision list end at %i",
  (_, height, top, y, replyY, size) => {
    const { log, scroll, visible } = conversation(
      height,
      top + (replyY + size - y) / 2,
    );
    for (const position of [top, height - 128]) {
      scroll(position);
      fireEvent.click(jump(), { detail: 1 });
      flush();
      visible();
      expect(log.scrollIntoView).toHaveBeenCalledWith({ block: "end" });
    }
  },
);

it("follows only the latest text across sends, streaming, zoom and a chat reset", async () => {
  const { log, scroll, visible, latest, grow, input } = conversation();
  visible();
  scroll(3315);
  input.focus();
  latest.sent();
  flush();
  expect(log.scrollIntoView).toHaveBeenCalledOnce();
  expect(document.activeElement).toBe(input);
  visible();
  grow(1800, 320);
  visible();
  grow(63, 128);
  visible();
  expect(log.scrollIntoView).toHaveBeenCalledOnce();
  scroll(100);
  latest.received(undefined, reply().snapshot);
  await Promise.resolve();
  flush();
  visible();
});

it("keeps the reading position, selection and question draft during a stream", () => {
  const { log, grow, scroll, decisions, visible } = conversation();
  const before = log.scrollTop;
  window.getSelection()?.selectAllChildren(screen.getByText("reply"));
  grow(200);
  expect(log.scrollTop).toBe(before);
  window.getSelection()?.removeAllRanges();
  scroll(2800);
  decisions[3].focus();
  decisions[3].value = "still typing";
  grow(210);
  expect(log.scrollTop).toBe(2800);
  expect(document.activeElement).toBe(decisions[3]);
  expect(decisions[3].value).toBe("still typing");
  fireEvent.click(jump(), { detail: 0 });
  flush();
  visible();
  expect(log.querySelectorAll("[data-owner-question]")).toHaveLength(7);
});

it("returns from an older search result to the live reply", async () => {
  const { search, visible, scroll } = conversation();
  search.select({ records: [record(1, "older")], nextBefore: null });
  flush();
  scroll(100);
  fireEvent.click(jump());
  flush();
  await Promise.resolve();
  flush();
  visible();
});

it("targets the sent message before the assistant starts replying", () => {
  const { log, answer, grow, latest } = conversation();
  answer.remove();
  latest.sent();
  grow(0);
  expect(log.scrollTop).toBeLessThan(1450);
  expect(log.scrollTop + log.clientHeight).toBeGreaterThanOrEqual(1450);
  expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();
});

it("keeps the question focused even if its editor opens close to the reply", () => {
  const { decisions, grow, log, input, visible } = conversation();
  const top = log.scrollTop;
  decisions[0].focus();
  grow(240);
  expect(log.scrollTop).toBe(top);
  expect(document.activeElement).toBe(decisions[0]);
  fireEvent.click(jump(), { detail: 0 });
  flush();
  visible();
  expect(document.activeElement).toBe(input);
});

it("hides the arrow when the reply end is readable, then points back up from decisions", () => {
  const { scroll, visible, grow, log } = conversation();
  scroll(1840);
  visible();
  scroll(2000);
  expect(jump().querySelector("svg")?.classList.contains("rotate-180")).toBe(
    false,
  );
  grow(24);
  expect(log.scrollTop).toBe(2000);
  scroll(900);
  expect(jump().querySelector("svg")?.classList.contains("rotate-180")).toBe(
    true,
  );
  grow(400);
  expect(log.scrollTop).toBe(900);
});
