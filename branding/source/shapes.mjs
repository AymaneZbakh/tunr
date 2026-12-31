// The one drawing everything in the brand pack is made from.
// Units: every stroke is 24 wide; the wordmark fills x 4–384, y 14–160.
export const C = { night: "#0B0C10", graphite: "#1C1E24", bone: "#EDEAE3", gold: "#C9A56A", deep: "#7D6846" };

const STEM = "M20 14H44V114A22 22 0 0 0 66 136H78V160H66A46 46 0 0 1 20 114Z";
const BAR = "M4 60H78V84H4Z";
const U = "M100 60H124V114A22 22 0 0 0 168 114V60H192V160H168V154.4A46 46 0 0 1 100 114Z";
const N = "M210 60H234V65.6A46 46 0 0 1 302 106V160H278V106A22 22 0 0 0 234 106V160H210Z";
const R = "M320 60H344V65.6A46 46 0 0 1 366 60H384V84H366A22 22 0 0 0 344 106V160H320Z";

export const letterT = (ink, bar) => `<path d="${STEM}" fill="${ink}"/><path d="${BAR}" fill="${bar}"/>`;
export const letters = (ink) => `<path d="${U}${N}${R}" fill="${ink}"/>`;
export const word = (ink, bar) => letterT(ink, bar) + letters(ink);

/** The four colour versions. */
export const VERSIONS = {
  "on-dark": [C.bone, C.gold],
  "on-light": [C.night, C.deep],
  white: ["#FFFFFF", "#FFFFFF"],
  black: ["#000000", "#000000"],
};

const svg = (box, body, extra = "") => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${box}"${extra}>${body}</svg>`;
export const wordmark = (v) => svg("4 14 380 146", word(...VERSIONS[v]), ` role="img" aria-label="TUNR"`);
export const mark = (v) => svg("4 14 74 146", letterT(...VERSIONS[v]), ` role="img" aria-label="TUNR"`);

const bigT = `<g transform="translate(323.4 111.8) scale(4.6)">${letterT(C.bone, C.gold)}</g>`;
/** The app icon. `small` sits on a 16-pixel grid, so it stays sharp at 16, 32 and 48 px. */
export function icon({ small = false, square = false } = {}) {
  const tile = `<rect width="1024" height="1024"${square ? "" : ' rx="224"'} fill="${C.night}"/>`;
  const t = small
    ? `<g transform="scale(64)"><path d="M6 2H8V10A2 2 0 0 0 10 12H11V14H10A4 4 0 0 1 6 10Z" fill="${C.bone}"/><path d="M5 6H11V8H5Z" fill="${C.gold}"/></g>`
    : bigT;
  return svg("0 0 1024 1024", tile + t);
}

/** The logo drawing itself: letters rise, then the needle slides into place. */
export const animated = () =>
  svg(
    "4 14 380 146",
    `<style>
.l{opacity:0;transform:translateY(10px);animation:l .5s cubic-bezier(.2,.8,.2,1) forwards}
.b{transform:scaleX(0);transform-origin:4px 72px;animation:b .6s .45s cubic-bezier(.2,.8,.2,1) forwards}
@keyframes l{to{opacity:1;transform:none}}@keyframes b{to{transform:none}}
@media (prefers-reduced-motion:reduce){.l,.b{animation:none;opacity:1;transform:none}}
</style>` +
      [STEM, U, N, R].map((d, i) => `<path class="l" style="animation-delay:${i * 70}ms" d="${d}" fill="${C.bone}"/>`).join("") +
      `<path class="b" d="${BAR}" fill="${C.gold}"/>`,
    ` role="img" aria-label="TUNR"`,
  );

/**
 * The dial: a tall column of ticks at the right edge. Its one gold tick lies at
 * `needle`, the height of the t's bar.
 */
export function dial({ w, h, needle, step = 24, len = 46, thick = 3, right = 0 }) {
  let out = "";
  const from = Math.ceil(-needle / step);
  const to = Math.floor((h - needle) / step);
  for (let i = from; i <= to; i++) {
    const y = needle + i * step;
    const long = i % 5 === 0;
    const l = i === 0 ? len * 2.6 : long ? len * 1.5 : len;
    const fade = 1 - Math.min(1, Math.abs(y - needle) / (Math.max(needle, h - needle) * 1.05));
    const t = i === 0 ? thick * 2 : thick;
    out += `<rect x="${(w - right - l).toFixed(1)}" y="${(y - t / 2).toFixed(1)}" width="${l.toFixed(1)}" height="${t}" fill="${i === 0 ? C.gold : C.bone}" opacity="${i === 0 ? 1 : (0.06 + 0.26 * fade).toFixed(3)}"/>`;
  }
  return out;
}

/** A banner: the wordmark, with the dial tuned to it. */
export function banner(w, h, { logo, x, dark = true, dialRight = 0, showDial = true }) {
  const k = logo / 146;
  const lw = 380 * k;
  const left = x ?? (w - lw) / 2;
  const top = (h - logo) / 2;
  const needle = top + (72 - 14) * k;
  const s = Math.min(w, h);
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}"><rect width="${w}" height="${h}" fill="${dark ? C.night : C.bone}"/>${
    showDial ? dial({ w, h, needle, step: s / 26, len: s / 15, thick: Math.max(2, s / 260), right: dialRight }) : ""
  }<g transform="translate(${left - 4 * k} ${top - 14 * k}) scale(${k})">${word(...VERSIONS[dark ? "on-dark" : "on-light"])}</g></svg>`;
}
