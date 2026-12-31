// Window buttons in the app's own top bar (the window has no system frame):
// minimize, maximize/restore, close.
import { useEffect, useState } from "react";
import { getCurrentWindow, Window } from "@tauri-apps/api/window";
import { Copy, Minus, Square, X } from "lucide-react";

import { isTauri } from "@/lib/ipc";
import { isIOS } from "@/lib/platform";
import { IconButton } from "@/ui/Button";

/** The app's window, also when asked from the window of the player's controls. */
export async function mainWindow(): Promise<Window> {
  return (await Window.getByLabel("main")) ?? getCurrentWindow();
}

/** `tooltips`: name each button on hover (not over the player's picture). */
export function WindowControls(props: { tooltips?: boolean }) {
  // An app on a phone or a tablet has no window to minimize or close.
  return isIOS ? null : <Buttons {...props} />;
}

function Buttons({ tooltips = true }: { tooltips?: boolean }) {
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    if (!isTauri()) return;
    const off = mainWindow().then((win) => {
      const sync = () => void win.isMaximized().then(setMaximized).catch(() => undefined);
      sync();
      return win.onResized(sync);
    });
    return () => void off.then((f) => f()).catch(() => undefined);
  }, []);

  const run = (action: (win: Window) => Promise<unknown>) => () => {
    if (isTauri()) void mainWindow().then(action).catch((e: unknown) => console.error("window action failed", e));
  };

  return (
    <div className="flex items-center gap-0.5" role="group" aria-label="Window">
      <IconButton size="sm" label="Minimize" tooltip={tooltips} onClick={run((w) => w.minimize())}>
        <Minus size={15} strokeWidth={1.75} />
      </IconButton>
      <IconButton size="sm" label={maximized ? "Restore" : "Maximize"} tooltip={tooltips} onClick={run((w) => w.toggleMaximize())}>
        {maximized ? <Copy size={12} strokeWidth={1.75} className="-scale-x-100" /> : <Square size={12} strokeWidth={1.75} />}
      </IconButton>
      <IconButton
        size="sm"
        label="Close"
        tooltip={tooltips}
        onClick={run((w) => w.close())}
        className="hover:!bg-[rgb(196_43_28)] hover:!text-white"
      >
        <X size={15} strokeWidth={1.75} />
      </IconButton>
    </div>
  );
}
