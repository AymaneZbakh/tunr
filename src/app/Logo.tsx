// The TUNR logo: the name itself, drawn rather than typed. One stroke weight
// and one arch make every letter (the n is the u turned around), and the
// gold bar of the t is the needle on a tuning dial. Alone, the t is the app's
// icon (src-tauri/icons/source.svg has the same shapes).
import { cn } from "@/ui/cn";

export const STROKE = { fill: "none", stroke: "currentColor", strokeWidth: 24 } as const;

/** The wordmark's strokes, in the order a hand would draw them (the intro draws them so). */
export const WORDMARK = {
  stem: "M32 14V114a34 34 0 0 0 34 34h12",
  needle: "M4 72H78",
  u: "M180 60V160M112 60V114a34 34 0 0 0 68 0",
  n: "M222 160V60M222 106a34 34 0 0 1 68 0V160",
  r: "M332 160V60M332 106a34 34 0 0 1 34-34h18",
} as const;

/** The box the wordmark is drawn in. */
export const WORDMARK_VIEWBOX = "4 14 380 146";

function LetterT() {
  return (
    <>
      <path d={WORDMARK.stem} {...STROKE} />
      <path d={WORDMARK.needle} {...STROKE} className="stroke-gold" />
    </>
  );
}

/** The app's icon: the t on its tile. */
export function LogoMark({ size = 28 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 1024 1024" aria-hidden className="on-picture">
      <rect width="1024" height="1024" rx="224" fill="#0B0C10" />
      <rect x="1" y="1" width="1022" height="1022" rx="223" fill="none" stroke="rgb(237 234 227 / 0.12)" strokeWidth="14" />
      <g transform="translate(323.4 111.8) scale(4.6)">
        <LetterT />
      </g>
    </svg>
  );
}

/** The wordmark; `compact` leaves only its t. */
export function Logo({ compact = false, height = 24 }: { compact?: boolean; height?: number }) {
  return (
    <svg role="img" aria-label="TUNR" viewBox={WORDMARK_VIEWBOX} height={height} width={(height * 380) / 146} className="block text-ink">
      <LetterT />
      <g className={cn("transition-opacity duration-[var(--duration-slow)]", compact && "opacity-0")} {...STROKE}>
        <path d={WORDMARK.u} />
        <path d={WORDMARK.n} />
        <path d={WORDMARK.r} />
      </g>
    </svg>
  );
}
