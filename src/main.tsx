import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { QueryClientProvider } from "@tanstack/react-query";

import "./index.css";
import { CloseGuard } from "@/app/CloseGuard";
import { AppShell } from "@/app/AppShell";
import { ErrorBoundary } from "@/app/ErrorBoundary";
import { Intro } from "@/app/Intro";
import { PlayerOverlay } from "@/features/player/PlayerOverlay";
import { installDesktopShell } from "@/lib/desktopShell";
import { call, isTauri } from "@/lib/ipc";
import { applyMotion } from "@/lib/motion";
import { fitSmallScreen } from "@/lib/platform";
import { applyTheme, startTheme } from "@/lib/theme";
import { queryClient } from "@/lib/queryClient";

const root = document.getElementById("root");
if (!root) throw new Error("#root element missing from index.html");

// The same bundle serves the main window and the transparent player overlay window.
const isOverlay = new URLSearchParams(window.location.search).has("overlay");

installDesktopShell();
fitSmallScreen();
startTheme(isOverlay);

// Resolve motion before first paint (default until saved settings load).
applyMotion("full");
if (isTauri()) {
  void call("settings_get")
    .then((s) => {
      applyMotion(s.motion);
      if (!isOverlay) applyTheme(s.theme);
    })
    .catch(() => undefined);
}

createRoot(root).render(
  <StrictMode>
    {isOverlay ? (
      <PlayerOverlay />
    ) : (
      <ErrorBoundary>
        <QueryClientProvider client={queryClient}>
          <AppShell />
          <CloseGuard />
          <Intro />
        </QueryClientProvider>
      </ErrorBoundary>
    )}
  </StrictMode>,
);
