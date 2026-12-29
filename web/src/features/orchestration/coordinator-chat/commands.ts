import type { RulesPlace } from "../rules";
import type { recalledDraft } from "./recall";

export type InputContext = {
  recall: ReturnType<typeof recalledDraft>["recall"];
  manage: boolean;
  clear?: () => void;
  place?: RulesPlace;
  tasks?: () => void;
  model?: () => void;
  search?: () => void;
  settings?: () => void;
};

const actions = [
  ["model", "Choose agent and model"],
  ["search", "Search chat history"],
  ["tasks", "Toggle tasks"],
  ["clear", "Start a new conversation"],
  ["settings", "Chat settings"],
] as const;

export function commandRows(value: string, context: InputContext) {
  if (!value.startsWith("/") || value.length > 9) return [];
  const prefix = value.slice(1).toLowerCase();
  return actions.flatMap(([name, description]) => {
    const run = context[name];
    if (
      !run ||
      !name.startsWith(prefix) ||
      ((name === "settings" || name === "model") && !context.manage)
    )
      return [];
    return [{ name, description, run }];
  });
}

export function isClear(text: string) {
  return text.trim().toLowerCase() === "/clear";
}

export function localCommand(value: string) {
  return /^\/(model|tasks|settings|search)\s*$/i.test(value);
}

export function openChatSearch(trigger: HTMLElement) {
  const section = trigger.closest("section");
  const input = section?.querySelector<HTMLInputElement>(
    '[aria-label="Search chat history"]',
  );
  if (input) input.focus();
  else trigger.querySelector("button")?.click();
}

export function openChatSettings(trigger: HTMLElement) {
  trigger
    .closest("header")
    ?.querySelector<HTMLButtonElement>('[aria-label="Chat settings"]')
    ?.click();
}
