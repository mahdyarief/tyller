// @vitest-environment jsdom

import * as markdown from "@/features/markdown/markdownContent";
import { cleanup, render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { ChatMarkdown } from "./ChatMarkdown";
import { record } from "./fixtures";
import { HistoryRow } from "./HistoryRow";
import { rows } from "./history";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("parses only the changed answer when history objects are replaced", () => {
  const parse = vi.spyOn(markdown, "parseMarkdown");
  const [rows, update] = createSignal(["history", "stream"]);
  render(() => (
    <>
      <ChatMarkdown text={rows()[0]} />
      <ChatMarkdown text={rows()[1]} />
    </>
  ));
  flush();
  expect(parse).toHaveBeenCalledTimes(2);
  update(["history", "streaming"]);
  flush();
  expect(parse.mock.calls.map(([text]) => text)).toEqual([
    "history",
    "stream",
    "streaming",
  ]);
});

it("matches bubble type and leaves room for double-digit markers", () => {
  const text = "## Results\n\n" + Array.from({ length: 12 }, (_, i) => (i + 1) + ". Result").join("\n");
  const { container } = render(() => <HistoryRow row={rows([record(1, text)])[0]} />);
  const box = container.querySelector("ol")?.parentElement;
  expect(box?.querySelectorAll("li")).toHaveLength(12);
  expect(box?.parentElement?.className).toContain("text-[13px] leading-5 text-koma-fg");
  expect(box?.className).toContain("text-[1.05em]");
  expect(box?.className).toContain("[&_ol]:pl-8");
});

it("highlights inline code without painting strips on fenced code", () => {
  const { container } = render(() => <ChatMarkdown text={"`inline`\n\n```text\n├── A\n└── B\n```"} />);
  expect(container.querySelector("p code")?.classList.contains("bg-koma-active")).toBe(true);
  expect(container.querySelector("pre code")?.classList.contains("bg-koma-active")).toBe(false);
});
