import { installWindowErrorLogging } from "@/core/windowErrors";
import "@/app/styles/globals.css";
import { ThemeProvider } from "@/features/theme";
import { SettingsWindow } from "@/features/settings";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import WindowOverlays from "@/ui/window-overlays";
import { render } from "@solidjs/web";

installWindowErrorLogging();
const root = document.getElementById("settings-root");
if (root) {
  render(
    () => (
      <ThemeProvider>
        <SettingsWindow />
        <WindowOverlays />
      </ThemeProvider>
    ),
    root,
  );
  if (isTauri()) {
    const show = () => void getCurrentWindow().show().catch(console.error);
    setTimeout(show, 50);
    setTimeout(show, 500);
  }
}
