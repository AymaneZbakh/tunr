import { useEffect, type RefObject } from "react";

import { call } from "@/lib/ipc";
import { pixelScale } from "@/lib/platform";

/**
 * How many mounted players currently own the video. When one hands it to
 * another (the Live TV player to the full player, or back), both changes land
 * in the same React commit: every cleanup runs before any new effect. So the
 * hide waits only for the end of that commit (a microtask), and is skipped
 * when a new owner has mounted; it then reports its own rectangle. Leaving
 * the page with no new owner hides the video and its controls at once.
 */
let owners = 0;

let lastSeq = 0;
/**
 * Number for a position update. The backend keeps only the newest (updates
 * can arrive out of order). Based on the clock in microseconds, so it keeps
 * growing across page reloads too; exact as a JS number until year 2255.
 */
export function boundsSeq(): number {
  lastSeq = Math.max(lastSeq + 1, Math.floor((performance.timeOrigin + performance.now()) * 1000));
  return lastSeq;
}

/** Floating layers the native video would paint over (it always draws above the page). */
export const OCCLUDERS = '.glass-menu, [role="dialog"], [data-occludes-video]';

/** Transitions that can move or resize the video's box. */
const LAYOUT_PROPS = /^(width|height|max-width|min-width|flex|flex-basis|left|right|top|bottom|margin|padding|transform|translate|inset)/;
/** How long after a layout animation starts the video follows it frame by frame. */
const FOLLOW_MS = 700;
const CHECK_MS = 1000;
const RESEND_MS = 3000;
/**
 * A measure waits for the next frame, unless the page draws none for this
 * long: a page busy laying out a large library while the window is resized
 * (or one the system takes for hidden) can go a long while without a frame,
 * and the picture stayed where an older size had put it.
 */
const FRAME_WAIT_MS = 120;

/**
 * Whether a floating layer is over `video`. Glass inside the page underneath
 * doesn't count: the player covers it (an episode's play badge hid the video).
 * Nor does a hover label: hiding the whole picture for a moment's hint (the
 * Back button's, a few pixels over it) looked like the video had broken.
 */
export function isCovered(video: DOMRect): boolean {
  return Array.from(document.querySelectorAll(OCCLUDERS)).some(
    (o) => !o.closest("[data-under-player]") && !o.closest('[role="tooltip"]') && overlaps(o.getBoundingClientRect(), video),
  );
}

export function overlaps(a: DOMRect, b: DOMRect): boolean {
  return a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
}

/**
 * Keeps the native video surface aligned with `ref`'s on-screen rectangle
 * (converted to physical pixels). While a menu, dialog or dropdown overlaps it
 * the picture is hidden (playback continues), so the layer stays readable.
 * Hides the surface on unmount. Change `layout` when `ref` moves to another
 * element (the hook reads it when it starts). `radius` rounds the picture's corners.
 */
export function useVideoSurface(ref: RefObject<HTMLElement | null>, enabled: boolean, layout?: unknown, radius = 0): void {
  useEffect(() => {
    const el = ref.current;
    if (!el || !enabled) return;

    let frame = 0;
    let late = 0;
    let last = "";
    let sentAt = 0;
    const measure = () => {
      const r = el.getBoundingClientRect();
      const covered = isCovered(r);
      const dpr = pixelScale();
      const rect = covered || r.width < 2 || r.height < 2 ? null : { x: r.left * dpr, y: r.top * dpr, width: r.width * dpr, height: r.height * dpr };
      const key = JSON.stringify(rect);
      // An unchanged box is still re-sent now and then: the backend may have
      // been given another box in between (a hand-off between players), and
      // the picture must never stay stuck at a stale size.
      const now = performance.now();
      if (key === last && now - sentAt < RESEND_MS) return;
      last = key;
      sentAt = now;
      // The window size it was measured at: the backend corrects a place
      // measured before the page caught up with a resize.
      const viewport: [number, number] = [window.innerWidth * dpr, window.innerHeight * dpr];
      call("player_set_bounds", { rect, seq: boundsSeq(), viewport, ...(radius > 0 ? { radius: radius * dpr } : {}) }).catch((e: unknown) =>
        console.error("player_set_bounds failed", e),
      );
    };
    const sync = () => {
      cancelAnimationFrame(frame);
      window.clearTimeout(late);
      frame = requestAnimationFrame(() => {
        window.clearTimeout(late);
        measure();
      });
      late = window.setTimeout(() => {
        cancelAnimationFrame(frame);
        measure();
      }, FRAME_WAIT_MS);
    };
    // Layout animations (the menu collapsing, a page sliding in) move the
    // video without resizing it or scrolling anything: follow them frame by
    // frame until they end.
    let followUntil = 0;
    let following = 0;
    const follow = () => {
      measure();
      following = performance.now() < followUntil ? requestAnimationFrame(follow) : 0;
    };
    const onMotion = (e: TransitionEvent | AnimationEvent) => {
      if (e instanceof TransitionEvent && !LAYOUT_PROPS.test(e.propertyName)) return;
      followUntil = performance.now() + FOLLOW_MS;
      if (!following) following = requestAnimationFrame(follow);
    };
    const onMotionEnd = (e: TransitionEvent | AnimationEvent) => {
      if (e instanceof TransitionEvent && !LAYOUT_PROPS.test(e.propertyName)) return;
      sync();
    };
    document.addEventListener("transitionrun", onMotion, true);
    document.addEventListener("animationstart", onMotion, true);
    document.addEventListener("transitionend", onMotionEnd, true);
    document.addEventListener("animationend", onMotionEnd, true);
    // Safety net for any other move: a cheap check once a second.
    const check = window.setInterval(sync, CHECK_MS);

    const observer = new ResizeObserver(sync);
    observer.observe(el);
    // Menus and dialogs mount and unmount anywhere in the page. Only those
    // matter: rows of a virtualized list come and go on every scroll.
    const isLayer = (n: Node) => n instanceof Element && (n.matches(OCCLUDERS) || n.querySelector(OCCLUDERS) !== null);
    const layers = new MutationObserver((records) => {
      if (records.some((r) => Array.from(r.addedNodes).some(isLayer) || Array.from(r.removedNodes).some(isLayer))) sync();
    });
    layers.observe(document.body, { childList: true, subtree: true });
    window.addEventListener("resize", sync);
    // Moves without a size change (a column reflow above it) still need a
    // sync, but only scrolling something that contains the video can move it.
    const onScroll = (e: Event) => {
      const t = e.target;
      if (t === document || (t instanceof Node && t.contains(el))) sync();
    };
    window.addEventListener("scroll", onScroll, true);
    owners += 1;
    sync();

    return () => {
      owners -= 1;
      cancelAnimationFrame(frame);
      window.clearTimeout(late);
      cancelAnimationFrame(following);
      window.clearInterval(check);
      document.removeEventListener("transitionrun", onMotion, true);
      document.removeEventListener("animationstart", onMotion, true);
      document.removeEventListener("transitionend", onMotionEnd, true);
      document.removeEventListener("animationend", onMotionEnd, true);
      observer.disconnect();
      layers.disconnect();
      window.removeEventListener("resize", sync);
      window.removeEventListener("scroll", onScroll, true);
      queueMicrotask(() => {
        if (owners === 0) void call("player_set_bounds", { rect: null, seq: boundsSeq() }).catch(() => undefined);
      });
    };
  }, [ref, enabled, layout, radius]);
}
