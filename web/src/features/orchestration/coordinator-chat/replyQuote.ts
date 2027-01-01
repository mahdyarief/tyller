// A reply quotes the answer in the message itself, so every engine, the history
// and a restart carry it like any other words. The host knows this format too:
// coordinator_bot/quote.rs.

/** Enough to identify the answer without sending it again. */
export const EXCERPT_MAX = 500;
const HEAD = "> Replying to the earlier message from Coordinator:";

/** The answer a message replies to. `seq` is its last record, for a page that is not loaded. */
export type Answer = { turn: string; seq: number };
export type Reply = Answer & { excerpt: string };

/** The answer without code fences and line markers, cut to the limit in characters. */
export function excerpt(text: string) {
  const words = text
    .split(/\r\n|[\r\n\u2028\u2029]/)
    .filter((line) => !/^\s*(```|~~~)/.test(line))
    .map((line) => line.replace(/^\s{0,3}(#{1,6}\s+|>\s?|[-*+]\s+)/, ""))
    .join("\n")
    .trim();
  const characters = Array.from(words);
  return characters.length <= EXCERPT_MAX
    ? words
    : `${characters.slice(0, EXCERPT_MAX - 1).join("").trimEnd()}…`;
}

export function withReply(text: string, reply?: Reply) {
  if (!reply) return text;
  const quote = reply.excerpt.split("\n").map((line) => (line.trim() ? `> ${line}` : ">"));
  return [HEAD, ...quote].join("\n") + (text.trim() ? `\n\n${text}` : "");
}

/** Splits a sent message into the quote and the words the person typed. */
export function replyOf(text: string) {
  const quote = text.startsWith(`${HEAD}\n>`) && /^(?:>.*(?:\n|$))+/.exec(text)?.[0];
  if (!quote) return;
  return {
    excerpt: quote.slice(HEAD.length + 1).replace(/^> ?/gm, "").trim(),
    rest: text.slice(quote.length).replace(/^\n/, ""),
  };
}

export const requestFor = ({ turn, seq }: Answer, id: string) => `reply/${turn}/${seq}/${id}`;

export function answerOf(request?: string | null): Answer | undefined {
  const found = /^reply\/([^/]+)\/(\d+)\//.exec(request ?? "");
  return found ? { turn: found[1], seq: Number(found[2]) } : undefined;
}

export const firstLine = (text: string) => text.split("\n").find((line) => line.trim()) ?? "";
