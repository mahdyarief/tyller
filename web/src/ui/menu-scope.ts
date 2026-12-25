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
