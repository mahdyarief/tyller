import { createContext, type Element } from "solid-js";

export type Submenu = {
  trigger: HTMLButtonElement;
  id: string;
  children: () => Element;
  class?: string;
};

export const MenuScope = createContext<{
  close: () => void;
  submenu: () => Submenu | undefined;
  openSubmenu: (submenu: Submenu, focus: boolean) => void;
}>();

/** A menu is drawn beside the dialog or popover that opened it, and belongs to it. */
export const inMenuLayer = (event: {
  detail: { originalEvent: Event };
}) =>
  event.detail.originalEvent.target instanceof globalThis.Element &&
  !!event.detail.originalEvent.target.closest("[data-kb-top-layer]");
