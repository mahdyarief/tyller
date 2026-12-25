// OpenSSH's questions while connecting to a server (passwords, host keys),
// asked through `tyller-cli` and the control server. Answers live only in
// the dialog and the reply; they are never stored or logged.
import { createRoot, createSignal } from "solid-js";

export type AskpassKind =
  | "secret"
  | { yes_no: { host_key: boolean } }
  | "changed_host_key"
  | "confirm"
  | "notice";

export type AskpassQuestion = {
  id: string;
  host: string;
  prompt: string;
  kind: AskpassKind;
};

export type AskpassAnswer = { answer: string; confirmed: boolean };

export class AskpassParamsError extends Error {}

/** Validates what the control server sent; anything else is refused. */
export function parseAskpassQuestion(id: string, params: unknown): AskpassQuestion {
  if (typeof params !== "object" || params === null)
    throw new AskpassParamsError("askpass parameters are required");
  const value = params as Record<string, unknown>;
  if (typeof value.host !== "string" || value.host.length === 0)
    throw new AskpassParamsError("askpass host is required");
  if (typeof value.prompt !== "string")
    throw new AskpassParamsError("askpass prompt is required");
  const kind = value.kind;
  const simple = ["secret", "changed_host_key", "confirm", "notice"];
  const yesNo =
    typeof kind === "object" &&
    kind !== null &&
    typeof (kind as { yes_no?: { host_key?: unknown } }).yes_no?.host_key === "boolean";
  if (!(typeof kind === "string" && simple.includes(kind)) && !yesNo)
    throw new AskpassParamsError("askpass kind is unknown");
  return { id, host: value.host, prompt: value.prompt, kind: kind as AskpassKind };
}

export function isHostKeyQuestion(kind: AskpassKind): boolean {
  return typeof kind === "object" && kind.yes_no.host_key;
}

type Pending = { question: AskpassQuestion; resolve: (a: AskpassAnswer | null) => void };

const queue = createRoot(() => createSignal<Pending[]>([]));

/** The question on screen (the first in the queue). */
export const currentAskpass = () => queue[0]()[0]?.question ?? null;

/** Resolves with the answer, or `null` when dismissed. */
export function askAskpass(question: AskpassQuestion): Promise<AskpassAnswer | null> {
  return new Promise((resolve) => queue[1]((q) => [...q, { question, resolve }]));
}

/** Answers the question on screen. */
export function answerAskpass(answer: AskpassAnswer | null): void {
  const [current, ...rest] = queue[0]();
  if (!current) return;
  queue[1](rest);
  current.resolve(answer);
}
