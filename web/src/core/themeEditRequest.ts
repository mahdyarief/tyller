export const THEME_EDIT_EVENT = "tyller://theme-edit";
export type ThemeEditRequest =
  | { action: "create" }
  | { action: "edit"; id: string };
