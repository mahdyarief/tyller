import { expect, it } from "vitest";
import { answerOf, EXCERPT_MAX, excerpt, replyOf, requestFor, withReply } from "./replyQuote";
// The host tests read the same message.
import fixture from "./replyQuote.fixture.json";

const quoted = (text: string) => ({ turn: "t", seq: 9, excerpt: excerpt(text) });

it("quotes at most 500 characters without Markdown markers and reads them back", () => {
  const quote = excerpt(fixture.answer);
  expect(Array.from(quote)).toHaveLength(EXCERPT_MAX);
  expect(quote).toMatch(/^Result\n\nThe login works again\.[\s\S]*\nfirst point\nsecond point\n\nnpm test\n\nan older note\n[\s\S]*…$/);
  expect(withReply(fixture.typed, quoted(fixture.answer))).toBe(fixture.sent);
  expect(replyOf(fixture.sent)).toEqual({ excerpt: quote, rest: fixture.typed });
});

it("keeps the person's words exactly and a quote alone for images", () => {
  for (const typed of ["> mine\n\nok ", "\nline", "a\n> b"])
    expect(replyOf(withReply(typed, quoted("Done\u2029- all")))).toEqual({ excerpt: "Done\nall", rest: typed });
  expect(replyOf(withReply("", quoted("Done")))).toEqual({ excerpt: "Done", rest: "" });
  expect(withReply("Hi")).toBe("Hi");
});

it("leaves a message alone that only looks like a reply", () => {
  for (const text of ["> Done\n\nok", "> Replying to the earlier message from Coordinator:\nok", "ok"])
    expect(replyOf(text)).toBeUndefined();
  expect(answerOf(requestFor({ turn: "ab", seq: 12 }, "id"))).toEqual({ turn: "ab", seq: 12 });
  expect(answerOf("comment/1/a") ?? answerOf(null)).toBeUndefined();
});
