// The brand guidelines, as one HTML page per 1600×900 sheet. build.mjs prints it to PDF.
import { C, VERSIONS, banner, dial, icon, letterT, letters, mark, word, wordmark } from "./shapes.mjs";

const lum = (hex) => {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const v = parseInt(hex.slice(i, i + 2), 16) / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
export const contrast = (a, b) => {
  const [x, y] = [lum(a), lum(b)].sort((m, n) => n - m);
  return (x + 0.05) / (y + 0.05);
};
const ratio = (a, b) => contrast(a, b).toFixed(1) + ":1";
const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)).join(" ");

const W = (v, h) => `<span class="art" style="height:${h}px;width:${(h * 380) / 146}px">${wordmark(v)}</span>`;
const M = (v, h) => `<span class="art" style="height:${h}px;width:${(h * 74) / 146}px">${mark(v)}</span>`;
const I = (s, o) => `<span class="art" style="height:${s}px;width:${s}px">${icon(o)}</span>`;

let no = 0;
const sheet = (title, lead, body, cls = "") => {
  no++;
  return `<section class="sheet ${cls}"><header><h2>${title}</h2><p>${lead}</p></header><div class="body">${body}</div><footer><span>TUNR brand guidelines</span><span>${no + 1}</span></footer></section>`;
};

function construction() {
  const S = [];
  const line = (x1, y1, x2, y2, c = "#EDEAE3", o = 0.22) => `<path d="M${x1} ${y1}L${x2} ${y2}" stroke="${c}" stroke-opacity="${o}" stroke-width=".8" stroke-dasharray="3 3"/>`;
  const label = (x, y, t, a = "start") => `<text x="${x}" y="${y}" text-anchor="${a}" class="dim">${t}</text>`;
  for (const [y, t] of [[14, "Top"], [60, "x-height"], [160, "Baseline"]]) S.push(line(-20, y, 408, y), label(414, y + 2.8, t));
  const circle = (x, y, r) => `<circle cx="${x}" cy="${y}" r="${r}" fill="none" stroke="${C.gold}" stroke-opacity=".75" stroke-width=".8"/>`;
  for (const [x, y] of [[66, 114], [146, 114], [256, 106], [366, 106]]) S.push(circle(x, y, 46), circle(x, y, 22));
  return `<svg viewBox="-60 -12 520 196" style="width:100%"><g opacity=".9">${word("#54555A", "#6E5E42")}</g>${S.join("")}
    <path d="M-30 60V84M-34 60H-26M-34 84H-26" stroke="${C.bone}" stroke-width=".8" fill="none"/>${label(-38, 75, "24", "end")}
    <path d="M100 172H124M100 169V175M124 169V175" stroke="${C.bone}" stroke-width=".8" fill="none"/>${label(112, 183, "24", "middle")}
    <path d="M20 172H44M20 169V175M44 169V175" stroke="${C.bone}" stroke-width=".8" fill="none"/>${label(32, 183, "24", "middle")}</svg>`;
}

function clearSpace() {
  const p = 48;
  return `<svg viewBox="${4 - p} ${14 - p} ${380 + 2 * p} ${146 + 2 * p}" style="width:100%">
    <rect x="${4 - p}" y="${14 - p}" width="${380 + 2 * p}" height="${146 + 2 * p}" fill="${C.gold}" fill-opacity=".13"/>
    <rect x="4" y="14" width="380" height="146" fill="${C.night}"/>${word(C.bone, C.gold)}
    ${[[4 - p, 14 - p], [384, 14 - p], [4 - p, 160], [384, 160]].map(([x, y]) => `<rect x="${x + 0.5}" y="${y + 0.5}" width="${p - 1}" height="${p - 1}" fill="none" stroke="${C.gold}" stroke-width=".8"/><text x="${x + 24}" y="${y + 27}" text-anchor="middle" class="dim gold">2×</text>`).join("")}</svg>`;
}

function misuse() {
  const box = (body, t, style = "") => `<figure><div class="cell" style="${style}">${body}</div><figcaption>${t}</figcaption></figure>`;
  const s = (inner, extra = "") => `<svg viewBox="4 14 380 146" style="width:62%;overflow:visible;${extra}">${inner}</svg>`;
  return (
    `<div class="grid six">` +
    box(s(word("#5B8CFF", "#FF5A7A")), "Don’t change the colours") +
    box(s(word(C.bone, C.gold), "transform:scaleX(1.35)"), "Don’t stretch or squash it") +
    box(s(word(C.bone, C.gold), "transform:rotate(-14deg)"), "Don’t tilt it") +
    box(s(word(C.bone, C.gold), "filter:drop-shadow(0 10px 8px #C9A56Aaa)"), "Don’t add shadows or glows") +
    box(`<b style="font:800 62px Manrope;letter-spacing:.14em">TUNR</b>`, "Don’t retype it in a font") +
    box(s(word(C.bone, C.gold)), "Don’t put it on a busy or mid-tone background", "background:linear-gradient(120deg,#b98a5c,#7a8f86 45%,#d8c9a0)") +
    `</div>`
  );
}

const swatch = (hex, name, use, dark) =>
  `<div class="swatch" style="background:${hex};color:${dark ? C.bone : C.night}"><b>${name}</b><span class="use">${use}</span><span class="val">HEX ${hex}<br>RGB ${rgb(hex)}</span></div>`;

const inUse = () => {
  const bar = `<div class="taskbar">${[0, 1, 2].map(() => `<i></i>`).join("")}${I(44)}${[0, 1].map(() => `<i></i>`).join("")}</div>`;
  const window = `<div class="win"><aside>${W("on-dark", 22)}${[1, 0, 0, 0, 0].map((a) => `<u class="${a ? "on" : ""}"></u>`).join("")}</aside><main>${Array.from({ length: 8 }, () => `<i></i>`).join("")}</main></div>`;
  return `<div class="grid use"><figure><div class="cell flush">${window}</div><figcaption>The wordmark at the top of the app’s menu</figcaption></figure>
  <figure><div class="cell">${bar}</div><figcaption>The app icon on the Windows taskbar</figcaption></figure>
  <figure><div class="cell flush" style="background:${C.night};border:1px solid #ffffff14">${banner(1500, 500, { logo: 150, x: 130, dialRight: 0 })}</div><figcaption>A profile banner, with the dial</figcaption></figure>
  <figure><div class="cell" style="background:${C.bone}">${W("on-light", 74)}</div><figcaption>On paper or a light page</figcaption></figure></div>`;
};

export function guidelines(fontUrl) {
  no = 0;
  const cover = `<section class="sheet cover">${banner(1600, 900, { logo: 230, x: 130 })}<div class="covertext"><b>Brand guidelines</b><span>Version 1.0, December 2026</span></div></section>`;

  const pages = [
    sheet(
      "The name is the logo",
      "TUNR is a player for live TV, films and series. Its logo is the word itself, drawn from scratch instead of typed in a font.",
      `<div class="grid three">
        <figure><div class="cell tall"><svg viewBox="-20 0 122 174" style="height:72%">${letterT(C.bone, C.gold)}</svg></div><figcaption><b>The needle</b>The gold bar of the t is the needle on a tuning dial. It’s the only colour in the logo.</figcaption></figure>
        <figure><div class="cell tall"><svg viewBox="90 40 222 140" style="width:78%"><g>${letters(C.bone)}</g><rect x="311" y="0" width="90" height="200" fill="${C.graphite}"/></svg></div><figcaption><b>One shape, turned</b>The n is the u upside down. The r starts like the n, so the four letters read as a family.</figcaption></figure>
        <figure><div class="cell tall">${dialCell()}</div><figcaption><b>The dial</b>A column of ticks with one in gold. It’s the pattern for banners and covers.</figcaption></figure>
      </div>`,
    ),
    sheet(
      "Three forms",
      "Start with the wordmark. Use the smaller forms only where it doesn’t fit.",
      `<div class="grid three">
        <figure><div class="cell tall">${W("on-dark", 104)}</div><figcaption><b>Wordmark</b>The first choice: the app, websites, documents, banners.</figcaption></figure>
        <figure><div class="cell tall">${M("on-dark", 190)}</div><figcaption><b>The t</b>Narrow spaces, such as the collapsed menu, where TUNR is already named nearby.</figcaption></figure>
        <figure><div class="cell tall" style="background:#34363d">${I(200)}</div><figcaption><b>App icon</b>The desktop, the taskbar, installers, profile pictures and browser tabs.</figcaption></figure>
      </div>`,
    ),
    sheet(
      "How it’s built",
      "Every stroke is 24 units wide, and every curve comes from the same two circles: radius 46 outside, 22 inside.",
      `<div class="panel">${construction()}</div>`,
    ),
    sheet(
      "Space and size",
      "Keep other things away from the logo, and don’t let it get too small to read.",
      `<div class="grid space"><figure><div class="cell flush">${clearSpace()}</div><figcaption><b>Clear space</b>Leave twice the thickness of the gold bar, or more, on every side.</figcaption></figure>
      <div class="sizes"><div><span class="s">${W("on-dark", 16)}</span><p><b>Wordmark</b>16 px or 5 mm high, at least</p></div><div><span class="s">${M("on-dark", 16)}</span><p><b>The t</b>16 px or 5 mm high, at least</p></div><div><span class="s">${I(16, { small: true })}</span><p><b>App icon</b>16 px, at least. From 16 to 48 px, use the small drawing: it’s aligned to whole pixels so it stays sharp.</p></div></div></div>`,
    ),
    sheet(
      "Colour versions",
      "Four versions cover every background. Use the two-colour ones whenever you can.",
      `<div class="grid four">${[
        ["on-dark", C.night, "On dark", "The main version."],
        ["on-light", C.bone, "On light", "The gold is darker here so it stays visible."],
        ["white", "#4b4e57", "White", "One colour only, on dark or strong colours."],
        ["black", "#ffffff", "Black", "One colour only: print, stamps, engraving."],
      ]
        .map(([v, bg, n, t]) => `<figure><div class="cell mid" style="background:${bg}">${W(v, 84)}</div><figcaption><b>${n}</b>${t}</figcaption></figure>`)
        .join("")}</div>`,
    ),
    sheet("What to avoid", "The logo works because it never changes. Always place one of the supplied files.", misuse()),
    sheet(
      "Colour",
      "Almost everything is dark and neutral, so gold means something: what’s playing, what’s selected, where you are.",
      `<div class="colours"><div style="flex:6">${swatch(C.night, "Night", "Backgrounds", true)}</div><div style="flex:2.6">${swatch(C.graphite, "Graphite", "Panels and cards", true)}</div><div style="flex:2.6">${swatch(C.bone, "Bone", "Text and the logo", false)}</div><div style="flex:2.2">${swatch(C.gold, "Gold", "The accent", false)}</div><div style="flex:2.2">${swatch(C.deep, "Deep gold", "Gold, on light", true)}</div></div>
      <div class="pairs">${[
        [C.bone, C.night, "Bone on Night", "Any text"],
        [C.gold, C.night, "Gold on Night", "Any text, sparingly"],
        [C.bone, C.graphite, "Bone on Graphite", "Any text"],
        [C.night, C.bone, "Night on Bone", "Any text"],
        [C.deep, C.bone, "Deep gold on Bone", "Headings and large text"],
      ]
        .map(([f, b, n, u]) => `<div><i style="background:${b};color:${f}">Aa</i><p><b>${n}</b>${ratio(f, b)} contrast<br>${u}</p></div>`)
        .join("")}</div>`,
    ),
    sheet(
      "Type",
      "Manrope, everywhere. It’s free under the SIL Open Font License, and it’s the typeface the app already uses.",
      `<div class="grid type"><div class="spec"><p style="font:800 92px/1.02 Manrope;letter-spacing:-.03em">Find something good to watch</p><p style="font:600 34px/1.3 Manrope">Live TV, films and series in one place</p><p style="font:400 23px/1.6 Manrope;color:#b4b2ad;max-width:30em">Body text is set in Regular, with roomy lines. Keep it short, and use SemiBold for the one thing people should notice.</p></div>
      <table><tr><th>Use</th><th>Weight</th><th>Size</th></tr><tr><td>Display</td><td>ExtraBold 800</td><td>48 px and up</td></tr><tr><td>Title</td><td>SemiBold 600</td><td>20–32 px</td></tr><tr><td>Body</td><td>Regular 400</td><td>14–20 px</td></tr><tr><td>Label</td><td>Medium 500</td><td>11–13 px</td></tr></table></div>`,
    ),
    sheet(
      "The dial",
      "The brand’s one pattern. Ticks run down the right edge, and the gold one lines up with the bar of the t.",
      `<div class="panel flush">${banner(1424, 520, { logo: 140, x: 110 })}</div><p class="note">Use it once per layout, on Night, with the wordmark. Every fifth tick is longer. Only one tick is gold.</p>`,
    ),
    sheet(
      "Name and words",
      "Short, plain sentences. Say what something does, then stop.",
      `<div class="grid words"><div><h3>Writing the name</h3><p>In text, write <b>TUNR</b>, in capitals.</p><p>Lowercase “tunr” is for the logo, folders and web addresses.</p><p>Say it like “tuner”.</p></div><div><h3>We write</h3><p>“Pick up where you left off.”</p><p>“This channel isn’t answering. Try again?”</p><p>“Added to Favorites.”</p></div><div><h3>We don’t write</h3><p class="no">“Unleash the ultimate viewing experience!”</p><p class="no">“Error 0x80004005: stream init failure.”</p><p class="no">“Oops! Something went wrong :(”</p></div></div>`,
    ),
    sheet("In use", "The same few parts, wherever TUNR appears.", inUse()),
    sheet(
      "What’s in the pack",
      "Use SVG whenever you can. PNG is for places that won’t take it.",
      `<table class="files">${[
        ["logo/wordmark", "The name in four colour versions, as SVG and as PNG up to 2,400 px wide"],
        ["logo/mark", "The t alone, in the same four versions"],
        ["logo/motion", "The wordmark drawing itself, as an animated SVG"],
        ["icon", "The app icon: SVG, PNG from 16 to 1,024 px, Windows .ico, macOS .icns and a favicon"],
        ["social", "Profile picture, wide banner, link preview and repository preview"],
        ["wallpaper", "4K desktop and phone"],
        ["colour", "The palette for CSS, JSON, Adobe apps (.ase) and GIMP or Inkscape (.gpl)"],
        ["type", "Manrope and its licence"],
        ["source", "The drawing and the script that rebuilds every file"],
      ]
        .map(([a, b]) => `<tr><td><b>${a}</b></td><td>${b}</td></tr>`)
        .join("")}</table>`,
    ),
  ];

  return `<!doctype html><html lang="en"><meta charset="utf-8"><title>TUNR brand guidelines</title><style>
@font-face{font-family:Manrope;src:url(${fontUrl}) format("woff2");font-weight:200 800}
@page{size:1600px 900px;margin:0}
*{box-sizing:border-box;margin:0}
html{-webkit-print-color-adjust:exact;print-color-adjust:exact}
body{font:400 18px/1.5 Manrope;color:${C.bone};background:${C.night}}
.sheet{width:1600px;height:900px;padding:76px 88px 84px;position:relative;overflow:hidden;break-after:page;background:${C.night};display:flex;flex-direction:column}
.sheet:last-child{break-after:auto}
header{display:grid;grid-template-columns:1fr 1fr;gap:48px;align-items:start;margin-bottom:48px}
h2{font:700 46px/1.1 Manrope;letter-spacing:-.02em}
header p{font-size:21px;line-height:1.5;color:#b4b2ad;padding-top:6px}
h3{font:600 22px/1.3 Manrope;color:${C.gold};margin-bottom:22px}
.body{flex:1;min-height:0;display:flex;flex-direction:column}
footer{position:absolute;left:88px;right:88px;bottom:34px;display:flex;justify-content:space-between;font-size:14px;color:#85847f}
.cover{padding:0}.cover>svg{display:block}
.covertext{position:absolute;left:130px;bottom:84px;display:flex;flex-direction:column;gap:4px;font-size:20px;color:#b4b2ad}.covertext b{color:${C.bone};font-weight:600;font-size:26px}
.art{display:inline-block;flex:none}.art svg,.cell.flush>svg,.panel.flush>svg{display:block;width:100%;height:100%}
.grid{display:grid;gap:32px;flex:1;min-height:0}
.three{grid-template-columns:repeat(3,1fr)}.four{grid-template-columns:repeat(4,1fr);align-items:start}
.six{grid-template-columns:repeat(3,1fr);gap:24px 32px}
figure{display:flex;flex-direction:column;min-height:0}
.cell{background:${C.graphite};border-radius:18px;display:flex;align-items:center;justify-content:center;overflow:hidden;flex:1;min-height:0}
.cell.mid{height:500px;flex:none;border:1px solid #ffffff1a}
.four .art{width:200px!important;height:77px!important}
figcaption{padding-top:16px;font-size:17px;line-height:1.5;color:#b4b2ad;min-height:60px}
.three figcaption{min-height:130px}.four figcaption{min-height:100px}.six figcaption{min-height:0;padding-top:10px}
figcaption b,.sizes b,.pairs b{display:block;color:${C.bone};font-weight:600}
.panel{background:${C.graphite};border-radius:18px;padding:40px 70px;flex:1;min-height:0;display:flex;align-items:center;justify-content:center}
.panel.flush{padding:0;overflow:hidden;flex:none;height:520px;border:1px solid #ffffff14}
.note{margin-top:22px;color:#b4b2ad}
.dim{font:500 9px Manrope;fill:${C.bone};fill-opacity:.8}.dim.gold{fill:${C.gold};font-size:11px}
.space{grid-template-columns:1.35fr 1fr;gap:72px}.space .cell{background:${C.night};border:1px solid #ffffff14}
.sizes{display:flex;flex-direction:column;justify-content:center;gap:44px}.sizes>div{display:grid;grid-template-columns:90px 1fr;align-items:start}.sizes .s{padding-top:6px}.sizes p{color:#b4b2ad}
.colours{display:flex;gap:0;height:420px;border-radius:18px;overflow:hidden;border:1px solid #ffffff1a}.swatch{height:100%;padding:24px;display:flex;flex-direction:column}.swatch b{font-size:22px;font-weight:600}.swatch .use{font-size:16px;opacity:.8}.val{margin-top:auto;font-size:15px;line-height:1.6;font-variant-numeric:tabular-nums}
.pairs{display:grid;grid-template-columns:repeat(5,1fr);gap:24px;margin-top:36px}.pairs>div{display:flex;gap:16px;font-size:15px;line-height:1.5;color:#b4b2ad}.pairs i{font:700 24px/64px Manrope;width:64px;height:64px;border-radius:12px;text-align:center;flex:none;border:1px solid #ffffff1f}
.type{grid-template-columns:1.25fr 1fr;gap:80px;align-items:start}.spec{display:flex;flex-direction:column;gap:30px}
table{width:100%;border-collapse:collapse;font-size:20px}td,th{text-align:left;padding:24px 0;border-bottom:1px solid #ffffff1a;font-weight:400;color:#b4b2ad}th{font-size:15px;color:#85847f}td:first-child{color:${C.bone}}td b{font-weight:600}
.files td{padding:15px 0}.files td:first-child{width:300px}
.words{grid-template-columns:repeat(3,1fr);gap:64px}.words p{font-size:30px;line-height:1.4;margin-bottom:44px}.words .no{color:#85847f}
.use{grid-template-columns:1fr 1fr;grid-template-rows:1fr 1fr;gap:18px 32px}.use figcaption{min-height:0;padding-top:8px}
.taskbar{display:flex;gap:18px;align-items:center;padding:12px 24px;border-radius:14px;background:#3a3d46}.taskbar i{width:44px;height:44px;border-radius:10px;background:#555964}
.win{width:100%;height:100%;display:flex;background:${C.night};padding:14px;gap:14px}.win aside{width:190px;border-radius:12px;background:${C.graphite};padding:20px;display:flex;flex-direction:column;gap:16px}.win u{height:10px;border-radius:5px;background:#34363d}.win u.on{background:${C.gold}}.win aside .art{margin-bottom:8px}.win main{flex:1;display:grid;grid-template-columns:repeat(4,1fr);gap:12px}.win main i{border-radius:10px;background:${C.graphite}}
</style>${cover}${pages.join("")}</html>`;
}

function dialCell() {
  return `<svg viewBox="0 0 400 430" style="width:100%;height:100%" preserveAspectRatio="xMaxYMid slice"><rect width="400" height="430" fill="${C.graphite}"/>${dial({ w: 400, h: 430, needle: 215, step: 22, len: 70, thick: 4 })}</svg>`;
}
export { VERSIONS };
