// @vitest-environment jsdom
import { cleanup, render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import * as markdown from "@/features/markdown/markdownContent";
import { ChatMarkdown } from "./ChatMarkdown";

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
