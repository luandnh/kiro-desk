// On a phone the sessions drawer follows the finger: swipe right to open, left to close,
// settling on release by distance or flick. Edge touches, code, and vertical scrolls are left alone.

import { describe, it, before, beforeEach, after } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { installDomGlobals } from './helpers.js';

type Any = any;

let createElement: Any;
let act: Any;
let createRoot: Any;
let useState: Any;
let useRef: Any;
let mod: Any;
let root: Any;
let host: HTMLElement;
let phone = true;
let openNow = false;
let swipeNow: Any = null;
let setOpenOut: (v: boolean) => void = () => {};

function Harness() {
  const [open, setOpen] = useState(false);
  openNow = open;
  setOpenOut = setOpen;
  const ref = useRef(null);
  swipeNow = mod.useDrawerSwipe({ open, enabled: true, setOpen, layoutRef: ref, drawerSelector: '.sidebar' });
  return createElement(
    'div',
    { ref, className: `layout ${swipeNow.dragging ? 'drawer-dragging' : ''}` },
    createElement('aside', { className: 'sidebar' }),
    createElement('main', { className: 'main' }, createElement('pre', { className: 'code' }, 'let x = 1;')),
  );
}

before(async () => {
  ({ host, react: { createElement, act } } = await installDomGlobals());
  ({ createRoot } = await import('react-dom/client'));
  ({ useState, useRef } = await import('react'));
  mod = await import('../web/src/util/useDrawerSwipe.js');
  const mm = () => ({ matches: phone, addEventListener() {}, removeEventListener() {} });
  (globalThis as Any).matchMedia = mm;
  (globalThis as Any).window.matchMedia = mm;
});

beforeEach(() => {
  phone = true;
  act(() => {
    root?.unmount();
    root = createRoot(host);
    root.render(createElement(Harness));
  });
});

after(() => act(() => root?.unmount()));

const W = () => (globalThis as Any).window;
const layout = () => host.querySelector('.layout') as HTMLElement;
const main = () => host.querySelector('.main') as HTMLElement;

let clock = 1000;
function touch(type: string, target: Element, x: number, y: number, dtMs = 16): Any {
  clock += dtMs;
  const ev = new (W().Event)(type, { bubbles: true, cancelable: true });
  const list = type === 'touchend' || type === 'touchcancel' ? [] : [{ clientX: x, clientY: y }];
  Object.defineProperty(ev, 'touches', { value: list });
  Object.defineProperty(ev, 'timeStamp', { value: clock });
  act(() => {
    target.dispatchEvent(ev);
  });
  return ev;
}

/** Drags from (x0, y) to x1 in `steps` moves of `stepMs` each, then lifts after `restMs`. */
function swipe(target: Element, x0: number, x1: number, opts: { y?: number; steps?: number; stepMs?: number; restMs?: number; lift?: boolean } = {}) {
  const { y = 300, steps = 8, stepMs = 40, restMs = 16, lift = true } = opts;
  touch('touchstart', target, x0, y, 0);
  const moves: Any[] = [];
  for (let i = 1; i <= steps; i++) moves.push(touch('touchmove', target, x0 + ((x1 - x0) * i) / steps, y, stepMs));
  if (lift) touch('touchend', target, x1, y, restMs);
  return moves;
}

describe('drawer swipe decisions', () => {
  it('waits for movement, then takes only the sideways direction that moves the drawer', () => {
    assert.equal(mod.lockGesture(false, 4, 3), 'pending');
    assert.equal(mod.lockGesture(false, 20, 2), 'drag');
    assert.equal(mod.lockGesture(false, -20, 2), 'ignore', 'left does not open a closed drawer');
    assert.equal(mod.lockGesture(true, -20, 2), 'drag');
    assert.equal(mod.lockGesture(false, 12, 30), 'ignore', 'a mostly vertical move is a scroll');
  });

  it('turns finger travel into drawer progress, clamped to the drawer', () => {
    assert.equal(mod.dragProgress(false, 160, 320), 0.5);
    assert.equal(mod.dragProgress(false, 900, 320), 1);
    assert.equal(mod.dragProgress(true, -80, 320), 0.75);
    assert.equal(mod.dragProgress(true, 50, 320), 1);
  });

  it('settles by flick first, else by the nearer side', () => {
    assert.equal(mod.settleOpen(0.2, 0.8), true);
    assert.equal(mod.settleOpen(0.9, -0.8), false);
    assert.equal(mod.settleOpen(0.6, 0), true);
    assert.equal(mod.settleOpen(0.4, 0.1), false);
  });
});

describe('useDrawerSwipe', () => {
  it('follows the finger while dragging and opens past halfway', () => {
    const moves = swipe(main(), 60, 260, { lift: false });
    assert.equal(swipeNow.dragging, true);
    assert.match(layout().className, /drawer-dragging/);
    assert.equal(layout().style.getPropertyValue('--drawer-p'), '0.6250', '200px of a 320px drawer');
    assert.ok(moves.slice(1).every((e) => e.defaultPrevented), 'the page does not scroll under a drag');
    touch('touchend', main(), 260, 300, 200);
    assert.equal(openNow, true);
    assert.equal(swipeNow.dragging, false);
    assert.equal(layout().style.getPropertyValue('--drawer-p'), '', 'the drag offset is cleared on release');
    assert.equal(swipeNow.swiped, true, 'the scrim keeps the swiped style while open');
  });

  it('snaps back when released short of halfway without a flick', () => {
    swipe(main(), 60, 140, { restMs: 200 });
    assert.equal(openNow, false);
    assert.equal(swipeNow.dragging, false);
  });

  it('opens on a short quick flick', () => {
    swipe(main(), 60, 140, { steps: 4, stepMs: 10, restMs: 10 });
    assert.equal(openNow, true);
  });

  it('closes an open drawer with a swipe left', () => {
    act(() => setOpenOut(true));
    swipe(main(), 300, 80, { restMs: 200 });
    assert.equal(openNow, false);
    assert.equal(swipeNow.swiped, false, 'the swiped style ends once the drawer is closed');
  });

  it('leaves the screen edge to the system Back gesture', () => {
    swipe(main(), 10, 260);
    assert.equal(openNow, false);
    assert.equal(swipeNow.swiped, false);
  });

  it('leaves code blocks and vertical scrolls alone', () => {
    const moves = swipe(host.querySelector('.code') as Element, 60, 260);
    assert.equal(openNow, false);
    assert.ok(moves.every((e) => !e.defaultPrevented));

    touch('touchstart', main(), 60, 100, 0);
    const v = touch('touchmove', main(), 66, 160);
    touch('touchmove', main(), 200, 200);
    touch('touchend', main(), 200, 200);
    assert.equal(openNow, false, 'a scroll that drifts sideways later stays a scroll');
    assert.equal(v.defaultPrevented, false);
  });

  it('does nothing on a wide screen', () => {
    phone = false;
    swipe(main(), 60, 260);
    assert.equal(openNow, false);
  });
});

describe('drawer swipe CSS', () => {
  const css = fs.readFileSync(path.join(process.cwd(), 'web/src/styles/app.css'), 'utf8');
  it('moves the drawer and fades the scrim with --drawer-p while dragging, without transitions', () => {
    const drawer = css.match(/\.layout\.drawer-dragging \.sidebar \{([^}]*)\}/)?.[1] ?? '';
    assert.match(drawer, /transform: translateX\(calc\(\(var\(--drawer-p, 0\) - 1\) \* 100%\)\)/);
    assert.match(drawer, /transition: none/);
    assert.match(drawer, /visibility: visible/);
    const scrim = css.match(/\.layout\.drawer-dragging \.nav-scrim \{([^}]*)\}/)?.[1] ?? '';
    assert.match(scrim, /opacity: var\(--drawer-p, 0\)/);
    const swiped = css.match(/\.nav-scrim\.nav-scrim-swiped \{([^}]*)\}/)?.[1] ?? '';
    assert.match(swiped, /animation: none/, 'a swiped scrim does not replay its fade-in');
  });
});
