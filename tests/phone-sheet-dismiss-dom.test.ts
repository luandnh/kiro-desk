// On a phone the sessions drawer and the workspace panel close with Escape and with
// the Back button (which used to leave the chat), and the file panel's backdrop shows.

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
let usePhoneSheetDismiss: Any;
let root: Any;
let host: HTMLElement;
let phone = true;
let setOpenOut: (v: boolean) => void = () => {};
let openNow = false;

function Sheet() {
  const [open, setOpen] = useState(false);
  setOpenOut = setOpen;
  openNow = open;
  usePhoneSheetDismiss(open, () => setOpen(false));
  return null;
}

before(async () => {
  ({ host, react: { createElement, act } } = await installDomGlobals());
  ({ createRoot } = await import('react-dom/client'));
  ({ useState } = await import('react'));
  ({ usePhoneSheetDismiss } = await import('../web/src/util/usePhoneSheetDismiss.js'));
  (globalThis as Any).matchMedia = () => ({ matches: phone, addEventListener() {}, removeEventListener() {} });
  (globalThis as Any).window.matchMedia = (globalThis as Any).matchMedia;
});

beforeEach(() => {
  phone = true;
  act(() => {
    root?.unmount();
    root = createRoot(host);
    root.render(createElement(Sheet));
  });
});

after(() => act(() => root?.unmount()));

const win = () => (globalThis as Any).window;
const press = (key: string) => act(() => {
    const W = win();
    W.dispatchEvent(new W.KeyboardEvent('keydown', { key }));
  });
const back = () => act(() => {
    const W = win();
    W.dispatchEvent(new W.PopStateEvent('popstate', { state: null }));
  });

describe('usePhoneSheetDismiss', () => {
  it('Escape closes an open sheet', () => {
    act(() => setOpenOut(true));
    press('Escape');
    assert.equal(openNow, false);
  });

  it('Back closes the sheet instead of navigating', () => {
    const before = win().history.length;
    act(() => setOpenOut(true));
    assert.equal(win().history.length, before + 1, 'the sheet owns one history entry');
    assert.equal(win().history.state?.deskSheet, true);
    back();
    assert.equal(openNow, false);
  });

  it('does nothing on a wide screen', () => {
    phone = false;
    const before = win().history.length;
    act(() => setOpenOut(true));
    assert.equal(win().history.length, before, 'no history entry');
    press('Escape');
    assert.equal(openNow, true, 'Escape is left to the desktop handlers');
  });
});

describe('the file panel on a phone (CSS)', () => {
  const APP = fs.readFileSync(path.resolve(import.meta.dirname, '../web/src/styles/app.css'), 'utf8');

  it('hides the backdrop only on wider screens, so it shows on a phone', () => {
    const plain = APP.replace(/@media[^{]*\{(?:[^{}]*\{[^{}]*\})*[^{}]*\}/g, '');
    assert.doesNotMatch(plain, /\.ftree-backdrop\s*\{\s*display:\s*none/, 'no unscoped rule hides it');
    assert.match(APP, /@media \(min-width: 769px\) \{\s*\.ftree-backdrop \{\s*display: none;/);
  });

  it('pins the close button to the tab row edge so it never scrolls off', () => {
    const rule = /\.wsp-close \{([^}]*)\}/.exec(APP)![1]!;
    assert.match(rule, /position:\s*sticky/);
    assert.match(rule, /right:/);
  });
});
