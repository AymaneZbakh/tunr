// How big the Live TV player is. The user's choice is kept as a share of the
// page height, not in pixels, so the player grows and shrinks with the window;
// and it is always 16:9, so a narrow window never leaves black bars in it.

/** Share of the page's height the player takes at first. */
export const DEFAULT_SHARE = 0.4;
const MIN_HEIGHT = 220;
/** Height left for the guide below the divider. */
const MIN_GUIDE = 240;
const DIVIDER = 12;
/** The programme beside the player always keeps this much of the width. */
const MAX_WIDTH_SHARE = 0.64;
/** In a small window it needs a larger part to stay usable. */
const NARROW_PAGE = 720;
const NARROW_WIDTH_SHARE = 0.52;

export interface PageSize {
  width: number;
  height: number;
}

function maxHeight(page: PageSize): number {
  const byHeight = Math.max(MIN_HEIGHT, page.height - MIN_GUIDE - DIVIDER);
  return Math.min(byHeight, (page.width * (page.width < NARROW_PAGE ? NARROW_WIDTH_SHARE : MAX_WIDTH_SHARE) * 9) / 16);
}

/** The player's size in a page of this size; 0×0 until the page is measured. */
export function playerSize(share: number, page: PageSize): PageSize {
  if (page.width <= 0 || page.height <= 0) return { width: 0, height: 0 };
  const height = Math.round(Math.min(Math.max(MIN_HEIGHT, share * page.height), maxHeight(page)));
  return { width: Math.round((height * 16) / 9), height };
}

/** The share that gives the player this height, within what fits. */
export function shareFor(height: number, page: PageSize): number {
  if (page.height <= 0) return DEFAULT_SHARE;
  return Math.min(Math.max(MIN_HEIGHT, height), maxHeight(page)) / page.height;
}
