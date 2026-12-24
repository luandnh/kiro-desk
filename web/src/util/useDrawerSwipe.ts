import { useEffect, useRef, useState, type RefObject } from 'react';
import { flushSync } from 'react-dom';

/** The width at and below which the sessions list is a drawer over the page. */
const PHONE_QUERY = '(max-width: 768px)';
/** A touch this close to the left edge belongs to the system Back gesture, not to us. */
export const EDGE_GUARD_PX = 20;
/** How far a finger moves before the gesture commits to a direction. */
const LOCK_PX = 10;
/** A release faster than this (px/ms) settles the way the finger was going. */
const FLICK_SPEED = 0.4;
/** A finger that rested this long before lifting carries no flick. */
const FLICK_WINDOW_MS = 100;

export type SwipeLock = 'pending' | 'drag' | 'ignore';

/** Decides what a touch is once it has moved: a drawer drag, or something else (a scroll). */
export function lockGesture(open: boolean, dx: number, dy: number): SwipeLock {
  if (Math.hypot(dx, dy) < LOCK_PX) return 'pending';
  if (Math.abs(dx) < Math.abs(dy) * 1.2) return 'ignore';
  return (open ? dx < 0 : dx > 0) ? 'drag' : 'ignore';
}

/** How far out the drawer is, 0 closed to 1 open, after the finger moved `dx`. */
export function dragProgress(open: boolean, dx: number, width: number): number {
  const p = (open ? 1 : 0) + dx / Math.max(width, 1);
  return Math.min(1, Math.max(0, p));
}

/** Where the drawer ends up when the finger lifts: a flick wins, else the nearer side. */
export function settleOpen(progress: number, velocity: number): boolean {
  if (velocity > FLICK_SPEED) return true;
  if (velocity < -FLICK_SPEED) return false;
  return progress >= 0.5;
}

const OWN_TOUCH =
  'input, textarea, select, [contenteditable=""], [contenteditable="true"], pre, table, [role="dialog"], [data-no-drawer-swipe]';

/** True when the touched element keeps sideways swipes: text fields, code, tables,
 *  dialogs, and anything that scrolls horizontally. Walks up to `stop`. */
export function ownsHorizontalTouch(el: Element | null, stop: Element | null): boolean {
  for (let n = el; n && n !== stop; n = n.parentElement) {
    if (n.matches(OWN_TOUCH)) return true;
    if (n.scrollWidth > n.clientWidth + 1) {
      const ox = getComputedStyle(n).overflowX;
      if (ox === 'auto' || ox === 'scroll') return true;
    }
  }
  return false;
}

interface Gesture {
  x0: number;
  y0: number;
  lock: SwipeLock;
  width: number;
  progress: number;
  lastX: number;
  lastT: number;
  velocity: number;
}

export interface DrawerSwipe {
  /** A finger is moving the drawer right now. */
  dragging: boolean;
  /** The drawer was moved by a finger since it last closed. Its scrim then follows the
   *  finger instead of replaying the fade-in. */
  swiped: boolean;
}

/**
 * On a phone, the sessions drawer follows the finger: a swipe right opens it, a swipe
 * left closes it, and on release it settles open or closed. While dragging, the layout
 * gets `drawer-dragging` and the `--drawer-p` custom property (0 closed, 1 open), which
 * the CSS turns into the drawer's offset and the scrim's opacity.
 */
export function useDrawerSwipe(opts: {
  open: boolean;
  enabled: boolean;
  setOpen: (open: boolean) => void;
  layoutRef: RefObject<HTMLElement | null>;
  drawerSelector: string;
}): DrawerSwipe {
  const [dragging, setDragging] = useState(false);
  const [swiped, setSwiped] = useState(false);
  const live = useRef(opts);
  live.current = opts;

  useEffect(() => {
    if (!opts.open && !dragging) setSwiped(false);
  }, [opts.open, dragging]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    let g: Gesture | null = null;

    const finish = (open: boolean | null) => {
      const was = g;
      g = null;
      if (was?.lock !== 'drag') return;
      const { setOpen, open: current, layoutRef } = live.current;
      // One commit swaps `drawer-dragging` for the final state, so the drawer's
      // transition runs from where the finger left it.
      flushSync(() => {
        setDragging(false);
        if (open !== null && open !== current) setOpen(open);
      });
      layoutRef.current?.style.removeProperty('--drawer-p');
    };

    const onStart = (e: TouchEvent) => {
      g = null;
      const { open, enabled, layoutRef, drawerSelector } = live.current;
      const layout = layoutRef.current;
      if (!enabled || !layout || e.touches.length !== 1) return;
      if (!window.matchMedia?.(PHONE_QUERY).matches) return;
      const t = e.touches[0];
      if (!t || (!open && t.clientX < EDGE_GUARD_PX)) return;
      if (ownsHorizontalTouch(e.target as Element | null, layout)) return;
      const drawer = layout.querySelector<HTMLElement>(drawerSelector);
      g = {
        x0: t.clientX,
        y0: t.clientY,
        lock: 'pending',
        width: drawer?.offsetWidth || Math.min(window.innerWidth * 0.86, 320),
        progress: open ? 1 : 0,
        lastX: t.clientX,
        lastT: e.timeStamp,
        velocity: 0,
      };
    };

    const onMove = (e: TouchEvent) => {
      if (!g) return;
      const t = e.touches[0];
      if (!t) return;
      const { open, layoutRef } = live.current;
      const dx = t.clientX - g.x0;
      const dy = t.clientY - g.y0;
      if (g.lock === 'pending') {
        g.lock = lockGesture(open, dx, dy);
        if (g.lock === 'ignore') {
          g = null;
          return;
        }
        if (g.lock === 'pending') return;
        layoutRef.current?.style.setProperty('--drawer-p', String(open ? 1 : 0));
        flushSync(() => {
          setDragging(true);
          setSwiped(true);
        });
      }
      // The drag owns this touch now: the page must not scroll under it.
      if (e.cancelable) e.preventDefault();
      const dt = e.timeStamp - g.lastT;
      if (dt > 0) g.velocity = 0.8 * ((t.clientX - g.lastX) / dt) + 0.2 * g.velocity;
      g.lastX = t.clientX;
      g.lastT = e.timeStamp;
      g.progress = dragProgress(open, dx, g.width);
      layoutRef.current?.style.setProperty('--drawer-p', g.progress.toFixed(4));
    };

    const onEnd = (e: TouchEvent) => {
      if (!g || g.lock !== 'drag') {
        g = null;
        return;
      }
      const velocity = e.timeStamp - g.lastT > FLICK_WINDOW_MS ? 0 : g.velocity;
      finish(settleOpen(g.progress, velocity));
    };
    const onCancel = () => finish(null);

    window.addEventListener('touchstart', onStart, { passive: true });
    window.addEventListener('touchmove', onMove, { passive: false });
    window.addEventListener('touchend', onEnd, { passive: true });
    window.addEventListener('touchcancel', onCancel, { passive: true });
    return () => {
      window.removeEventListener('touchstart', onStart);
      window.removeEventListener('touchmove', onMove);
      window.removeEventListener('touchend', onEnd);
      window.removeEventListener('touchcancel', onCancel);
      g = null;
      live.current.layoutRef.current?.style.removeProperty('--drawer-p');
    };
  }, []);

  return { dragging, swiped };
}
