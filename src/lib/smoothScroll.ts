// Animated scrolling for wheel, buttons and keyboard-driven scrolls.
//
// Each scroll container gets one animator that moves toward a target with a
// critically damped spring: every scroll accelerates gently from rest, glides
// and settles without overshoot, like native toolkits. Wheel notches move the
// target, and the spring keeps its velocity when retargeted, so a burst of
// notches flows into one continuous motion instead of restarting. Dragging
// the scrollbar (or any other outside scroll) cancels the animation and is
// adopted as the new position.
//
// WebView2 can't animate wheel scrolling natively when Windows "Animation
// effects" are off, so this runs in JS; it is driven by requestAnimationFrame
// at the display's refresh rate and integrates in small fixed sub-steps, so
// the motion is identical at 60, 120 or 144 Hz.
import { useEffect, type RefObject } from "react";

import { prefersReducedMotion } from "./motion";

/**
 * Spring stiffness (natural frequency, rad/s). Critically damped, so a scroll
 * peaks in speed after 1/ω ≈ 60 ms and is visually settled in about 0.3 s:
 * clearly animated, without a long floaty tail.
 */
const OMEGA = 16;
/** Integration sub-step, s. */
const STEP = 1 / 240;
/** Longest frame we simulate in one go; stalls beyond this slow down instead of jumping. */
const MAX_FRAME = 1 / 30;
/** Below this speed (px per frame) the sub-pixel remainder is drawn. */
const SUBPIXEL_SPEED = 3;

const reducedMotion = prefersReducedMotion;

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

export class ScrollAnimator {
  private x: number;
  private y: number;
  private tx: number;
  private ty: number;
  /** Velocities, px/s. */
  private vx = 0;
  private vy = 0;
  private raf = 0;
  private last = 0;

  constructor(private readonly el: HTMLElement) {
    this.x = this.tx = el.scrollLeft;
    this.y = this.ty = el.scrollTop;
  }

  get targetX(): number {
    return this.raf ? this.tx : this.el.scrollLeft;
  }

  get targetY(): number {
    return this.raf ? this.ty : this.el.scrollTop;
  }

  /** True while a scroll animation is running. */
  get moving(): boolean {
    return this.raf !== 0;
  }

  /** Whether a scroll of `delta` along `axis` would move at all. */
  canScroll(axis: "x" | "y", delta: number): boolean {
    const el = this.el;
    const pos = axis === "x" ? this.targetX : this.targetY;
    const max = axis === "x" ? el.scrollWidth - el.clientWidth : el.scrollHeight - el.clientHeight;
    return delta < 0 ? pos > 0.5 : pos < max - 0.5;
  }

  by(dx: number, dy: number): void {
    this.to(this.targetX + dx, this.targetY + dy);
  }

  to(x: number, y: number): void {
    const el = this.el;
    if (!this.raf) {
      this.x = el.scrollLeft;
      this.y = el.scrollTop;
      this.vx = 0;
      this.vy = 0;
    }
    this.tx = clamp(x, 0, Math.max(0, el.scrollWidth - el.clientWidth));
    this.ty = clamp(y, 0, Math.max(0, el.scrollHeight - el.clientHeight));
    if (reducedMotion()) {
      this.jump(this.tx, this.ty);
      return;
    }
    if (!this.raf) {
      this.beginRemainder();
      this.last = performance.now();
      this.raf = requestAnimationFrame(this.tick);
    }
  }

  /** Instant scroll, cancelling any animation. */
  jump(x: number, y: number): void {
    this.stop();
    this.el.scrollLeft = x;
    this.el.scrollTop = y;
    this.x = this.tx = this.el.scrollLeft;
    this.y = this.ty = this.el.scrollTop;
  }

  stop(): void {
    cancelAnimationFrame(this.raf);
    this.raf = 0;
    this.vx = 0;
    this.vy = 0;
    this.clearRemainder();
  }

  private tick = (now: number) => {
    const el = this.el;
    // Someone else moved the scroller (scrollbar drag, content resize): yield.
    if (Math.abs(el.scrollLeft - this.x) > 2 || Math.abs(el.scrollTop - this.y) > 2) {
      this.stop();
      return;
    }
    const frame = Math.min(MAX_FRAME, Math.max(0, (now - this.last) / 1000));
    this.last = now;
    // Critically damped spring: a = ω²(target − x) − 2ω·v, semi-implicit Euler in sub-steps.
    const steps = Math.max(1, Math.round(frame / STEP));
    const h = frame / steps;
    const w2 = OMEGA * OMEGA;
    const d = 2 * OMEGA;
    for (let i = 0; i < steps; i++) {
      this.vx += (w2 * (this.tx - this.x) - d * this.vx) * h;
      this.vy += (w2 * (this.ty - this.y) - d * this.vy) * h;
      this.x += this.vx * h;
      this.y += this.vy * h;
    }
    const done =
      Math.abs(this.tx - this.x) < 0.4 &&
      Math.abs(this.ty - this.y) < 0.4 &&
      Math.abs(this.vx) < 6 &&
      Math.abs(this.vy) < 6;
    if (done) {
      this.x = this.tx;
      this.y = this.ty;
      this.vx = 0;
      this.vy = 0;
    }
    el.scrollLeft = Math.round(this.x);
    el.scrollTop = Math.round(this.y);
    // Track what the browser actually applied (clamping, content changes).
    this.x = Math.abs(el.scrollLeft - this.x) <= 1 ? this.x : el.scrollLeft;
    this.y = Math.abs(el.scrollTop - this.y) <= 1 ? this.y : el.scrollTop;
    // The WebView scrolls in whole pixels, so at high refresh rates a 1.5 px/frame
    // glide would render as 1, 2, 1, 2… Draw the sub-pixel remainder with a GPU
    // transform on the content so every frame lands exactly on the curve.
    // Only on the slow tail: each new offset repaints the page (measured: 1.7 s → 0.4 s
    // of paint per 5 s of fast scrolling without it), and above a few px per frame
    // the whole-pixel steps are invisible anyway.
    const slow = Math.abs(this.vy) * frame < SUBPIXEL_SPEED;
    this.applyRemainder(done || !slow ? 0 : this.y - el.scrollTop);
    this.raf = done ? 0 : requestAnimationFrame(this.tick);
  };

  private content: HTMLElement | null = null;

  /** Single content child of a vertical scroller, which receives the sub-pixel offset. */
  private pickContent(): HTMLElement | null {
    const el = this.el;
    const only = el.children.length === 1 ? el.firstElementChild : null;
    return only instanceof HTMLElement && el.scrollHeight > el.clientHeight ? only : null;
  }

  private applyRemainder(r: number): void {
    if (Math.abs(r) < 0.01 || !this.content?.isConnected) {
      this.clearRemainder();
      return;
    }
    this.content.style.transform = `translate3d(0, ${(-r).toFixed(3)}px, 0)`;
  }

  private clearRemainder(): void {
    if (this.content) {
      this.content.style.transform = "";
      this.content.style.willChange = "";
    }
  }

  private beginRemainder(): void {
    this.clearRemainder();
    this.content = this.pickContent();
    // Composite the content as its own layer while moving, so the sub-pixel shift is
    // a GPU translate rather than a repaint.
    if (this.content) this.content.style.willChange = "transform";
  }
}

const animators = new WeakMap<HTMLElement, ScrollAnimator>();

export function smoothScroller(el: HTMLElement): ScrollAnimator {
  let a = animators.get(el);
  if (!a) {
    a = new ScrollAnimator(el);
    animators.set(el, a);
  }
  return a;
}

// Whether an element's overflow lets it scroll, per axis. Overflow classes do
// not change while an element lives, and reading computed style on every wheel
// notch (up the whole tree under the pointer) forces style work mid-glide.
const overflowCache = new WeakMap<Element, { x: boolean; y: boolean }>();

function overflowScrolls(n: HTMLElement, axis: "x" | "y"): boolean {
  let o = overflowCache.get(n);
  if (!o) {
    const style = getComputedStyle(n);
    const scrolls = (v: string) => v === "auto" || v === "scroll";
    o = { x: scrolls(style.overflowX), y: scrolls(style.overflowY) };
    overflowCache.set(n, o);
  }
  return o[axis];
}

/** True when the wheel event started inside a nested scroller that can still move in that direction. */
function nestedScrollerTakes(target: EventTarget | null, host: HTMLElement, axis: "x" | "y", delta: number): boolean {
  let n = target instanceof Element ? target : null;
  while (n && n !== host) {
    if (n instanceof HTMLElement) {
      const scrollable =
        overflowScrolls(n, axis) &&
        (axis === "x" ? n.scrollWidth > n.clientWidth : n.scrollHeight > n.clientHeight);
      if (scrollable && smoothScroller(n).canScroll(axis, delta)) return true;
    }
    n = n.parentElement;
  }
  return false;
}

/**
 * - `y`: vertical scroller; vertical wheel is eased.
 * - `x`: horizontal rail inside a vertical page; only horizontal input
 *   (trackpad swipe, Shift + wheel) scrolls it, so the page still scrolls.
 * - `x-from-y`: thin horizontal bar (filter chips); the vertical wheel scrolls
 *   it sideways until it reaches an end, then the page takes over.
 */
export type WheelMode = "y" | "x" | "x-from-y";

export function useSmoothWheel(target: RefObject<HTMLElement | null> | HTMLElement | null, mode: WheelMode): void {
  useEffect(() => {
    const el = target instanceof HTMLElement ? target : target?.current;
    if (!el) return;
    const animator = smoothScroller(el);

    const onWheel = (e: WheelEvent) => {
      if (e.defaultPrevented || e.ctrlKey) return; // handled deeper, or pinch-zoom
      const unit = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? (mode === "y" ? el.clientHeight : el.clientWidth) : 1;
      const horizontalIntent = e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY);
      let axis: "x" | "y";
      let delta: number;
      if (mode === "y") {
        if (horizontalIntent) return;
        axis = "y";
        delta = e.deltaY * unit;
      } else if (mode === "x") {
        if (!horizontalIntent) return;
        axis = "x";
        delta = (e.deltaX || e.deltaY) * unit;
      } else {
        axis = "x";
        delta = (Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY) * unit;
      }
      if (delta === 0) return;
      if (nestedScrollerTakes(e.target, el, axis, delta)) return;
      if (!animator.canScroll(axis, delta)) {
        // Target already at the edge. While still gliding there, swallow the wheel:
        // letting it through would add the browser's own instant scroll on top of
        // the glide (a visible jump) and cancel the animation. Only hand the wheel
        // to the parent once this scroller is resting at its edge.
        if (animator.moving) e.preventDefault();
        return;
      }
      e.preventDefault();
      if (axis === "x") animator.by(delta, 0);
      else animator.by(0, delta);
    };

    el.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      el.removeEventListener("wheel", onWheel);
      animator.stop();
    };
  }, [target, mode]);
}
