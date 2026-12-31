/** An iPhone or an iPad (whose web view calls itself a Mac, one with a touch screen). */
export const isIOS = /iPhone|iPad/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1);

/** The narrowest page the desktop layout fits in, px. */
const DESKTOP_WIDTH = 960;

/**
 * First iPhone test only: there is no phone layout yet, so a small screen shows
 * the desktop one scaled down. Zooming is off: the picture is not part of the page.
 */
export function fitSmallScreen(): void {
  if (!isIOS) return;
  const fit = () => {
    const portrait = window.matchMedia("(orientation: portrait)").matches;
    const [short, long] = [Math.min(screen.width, screen.height), Math.max(screen.width, screen.height)];
    const width = (portrait ? short : long) < DESKTOP_WIDTH ? String(DESKTOP_WIDTH) : "device-width";
    document.querySelector('meta[name="viewport"]')?.setAttribute("content", `width=${width}, user-scalable=no`);
  };
  fit();
  window.matchMedia("(orientation: portrait)").addEventListener("change", fit);
}

/** Physical pixels per page pixel, counting a page shown scaled down. */
export const pixelScale = (): number => window.devicePixelRatio * (isIOS ? (window.visualViewport?.scale ?? 1) : 1);
