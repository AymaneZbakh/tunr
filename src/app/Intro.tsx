// The intro: the TUNR wordmark draws itself stroke by stroke (the gold needle
// sweeping like a tuning dial), then lifts away to the app, which has been
// loading underneath all along. Once per launch (a reload of the page does not
// replay it); a click or any key skips it; with reduced motion it only fades.
import { useEffect, useState, type CSSProperties } from "react";

import { prefersReducedMotion } from "@/lib/motion";
import { cn } from "@/ui/cn";
import { STROKE, WORDMARK, WORDMARK_VIEWBOX } from "./Logo";

/** Kept for the page's session: a reload is the same launch. */
const SHOWN = "tunr.intro-shown";
/** The strokes, each from \`at\` ms for \`for\` ms. */
const STROKES = [
  { d: WORDMARK.stem, at: 0, for: 420 },
  { d: WORDMARK.needle, at: 260, for: 420, gold: true },
  { d: WORDMARK.u, at: 420, for: 380 },
  { d: WORDMARK.n, at: 560, for: 380 },
  { d: WORDMARK.r, at: 700, for: 360 },
] as const;
/** When it starts to leave, and how long leaving takes. */
export const INTRO_HOLD_MS = 1250;
export const INTRO_LEAVE_MS = 420;
const REDUCED_HOLD_MS = 450;

function shownBefore(): boolean {
  try {
    return sessionStorage.getItem(SHOWN) === "1";
  } catch {
    return false;
  }
}

export function Intro() {
  const [phase, setPhase] = useState<"play" | "leave" | "gone">(() => (shownBefore() ? "gone" : "play"));

  useEffect(() => {
    if (phase !== "play") return;
    try {
      sessionStorage.setItem(SHOWN, "1");
    } catch {
      // Then it may play again on a reload: harmless.
    }
    const leave = () => setPhase("leave");
    const timer = window.setTimeout(leave, prefersReducedMotion() ? REDUCED_HOLD_MS : INTRO_HOLD_MS);
    window.addEventListener("keydown", leave, { once: true });
    window.addEventListener("pointerdown", leave, { once: true });
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("keydown", leave);
      window.removeEventListener("pointerdown", leave);
    };
  }, [phase]);

  useEffect(() => {
    if (phase !== "leave") return;
    const timer = window.setTimeout(() => setPhase("gone"), INTRO_LEAVE_MS);
    return () => window.clearTimeout(timer);
  }, [phase]);

  if (phase === "gone") return null;
  return (
    <div data-testid="intro" aria-hidden className={cn("intro", phase === "leave" && "intro-leave")}>
      <div className="intro-glow" />
      <svg viewBox={WORDMARK_VIEWBOX} className="intro-mark text-ink">
        {STROKES.map((s) => (
          <path
            key={s.d}
            d={s.d}
            pathLength={1}
            {...STROKE}
            className={cn("intro-stroke", "gold" in s && "stroke-gold intro-needle")}
            style={{ "--at": `${s.at}ms`, "--for": `${s.for}ms` } as CSSProperties}
          />
        ))}
      </svg>
    </div>
  );
}
