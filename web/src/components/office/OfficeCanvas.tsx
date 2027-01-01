import { useEffect, useRef, useState, type MouseEvent as ReactMouseEvent } from 'react';
import type { OfficeAgent, OfficeSessionView } from '@kiro-desk/shared';
import { usePreferences } from '../../state/preferences.js';
import {
  clampOfficeWidth,
  DEFAULT_OFFICE_WIDTH,
  loadOfficeWidth,
  MAX_OFFICE_WIDTH,
  MIN_OFFICE_WIDTH,
  saveOfficeWidth,
} from '../../state/panelSizes.js';
import { activityKindOf, STATIONS, type OfficeStation } from '../../util/officeActivity.js';
import { BOOKS, FURNITURE as F, ROOM, SKY_THEMES } from '../../util/officeArt.js';
import {
  activeReactionFor,
  addObjectEffect,
  createInteractionState,
  hasActiveObjectEffect,
  hitTestOfficeObject,
  nextSkyMode,
  objectEffectProgress,
  pingAgent,
  stepInteractionState,
  triggerStartleWave,
  type InteractiveObjectDef,
  type InteractiveObjectId,
  type OfficeInteractionState,
} from '../../util/officeInteractions.js';
import {
  crispCanvasMetrics,
  MAX_STEP_MS,
  OfficeScene,
  stationPoint,
  WORLD_H,
  WORLD_W,
  type CanvasMetrics,
  type OfficeSceneMode,
  type SceneCharacter,
  type SceneZone,
} from '../../util/officeScene.js';
import {
  animationFrame,
  archetypeForAgent,
  characterVisualHeight,
  drawCharacter,
  resolveThemePalette,
  type Archetype,
  type PixelContext,
  type SpritePalette,
} from '../../util/officeSprites.js';
import { agentActivityLabel } from './OfficeAgentList.js';
import { ResizeHandle } from '../common/ResizeHandle.js';

/** The canvas 2D subset the office draws with, so tests can drive it with a recorder. */
export interface OfficeDrawContext extends PixelContext {
  globalAlpha?: number;
  font?: string;
  textAlign?: CanvasTextAlign;
  textBaseline?: CanvasTextBaseline;
  fillText?(text: string, x: number, y: number): void;
  measureText?(text: string): { width: number };
  setTransform?(a: number, b: number, c: number, d: number, e: number, f: number): void;
  imageSmoothingEnabled?: boolean;
}

export interface OfficeCanvasProps {
  mode: OfficeSceneMode;
  /** Session mode: the chat's agents, main first. */
  agents?: OfficeAgent[];
  /** Shared mode: every live session. */
  sessions?: OfficeSessionView[];
  /** Shared mode: called with the session's chat id when its character or zone is clicked. */
  onOpenSession?: (chatId: string) => void;
  /** Accessible name of the canvas image; the page's text list holds the full detail. */
  label: string;
  /** Session mode seed for the session's team colour (the chat id). */
  sessionId?: string;
}

export type OfficeBubbleTone = 'neutral' | 'wait' | 'error' | 'done' | 'info';

export interface OfficeBubble {
  text: string;
  tone: OfficeBubbleTone;
}

/** How many 100ms steps a static (reduced-motion) frame settles the scene for. */
export const MAX_SETTLE_STEPS = 400;

/** While nothing walks, ambience still needs to move; 15 fps is smooth enough and cheap. */
export const AMBIENT_FRAME_MS = 66;

/**
 * The small non-verbal mark over a character's head, derived only from the agent's own
 * activity. Thinking shows an ellipsis, waiting a question mark, failure a bang, delegating
 * its purpose (or activity label), and a finished subagent a tick.
 */
export function bubbleForAgent(agent: OfficeAgent): OfficeBubble | null {
  const kind = activityKindOf(agent);
  switch (kind) {
    case 'thinking':
      return { text: '…', tone: 'neutral' };
    case 'waitingPermission':
    case 'waitingChoice':
      return { text: '?', tone: 'wait' };
    case 'failed':
      return { text: '!', tone: 'error' };
    case 'delegating': {
      const raw = (agent.purpose ?? agent.activity?.label ?? '').trim();
      const text = raw.length > 22 ? `${raw.slice(0, 21)}…` : raw;
      return { text: text || 'Delegating', tone: 'info' };
    }
    case 'done':
      return { text: '✓', tone: 'done' };
    default:
      return null;
  }
}

/* ---------- Canvas drawing primitives ---------- */

const NAMEPLATE_H = 9;
const CHAR_SCALE = 1;
/** 3/4 perspective back wall height: room for a tall door, large window, and wall boards. */
const WALL_H = 40;
const FONT = 'ui-monospace, SFMono-Regular, Menlo, monospace';
const CONFETTI_COLORS = ['#facc15', '#f472b6', '#38bdf8', '#4ade80'] as const;

/**
 * Furniture offsets relative to the character's standing point, in world pixels. Negative dy
 * lifts background props slightly behind the agent standing in front of them.
 */
const STATION_FURNITURE_OFFSET: Partial<Record<OfficeStation, { dx: number; dy: number }>> = {
  cabinet: { dx: 0, dy: -10 },
  terminal: { dx: 0, dy: -10 },
  library: { dx: 0, dy: -6 },
  lounge: { dx: 0, dy: -4 },
  archive: { dx: 4, dy: -6 },
};

function furniturePoint(zone: SceneZone, station: OfficeStation): { x: number; y: number } {
  const p = stationPoint(zone, station, 0);
  const off = STATION_FURNITURE_OFFSET[station];
  return { x: p.x + (off?.dx ?? 0), y: p.y + (off?.dy ?? 0) };
}

/** Station props drawn behind the character standing in front of them. */
const STATIONS_BEHIND_CHARACTER: ReadonlySet<OfficeStation> = new Set<OfficeStation>([
  'lounge',
  'library',
  'terminal',
  'cabinet',
  'archive',
]);

/** Desk stations that get a swivel chair behind the sitter and a 2.5D desk in front. */
const DESK_STATIONS: ReadonlySet<OfficeStation> = new Set<OfficeStation>([
  'lead',
  'desk',
  'workbench',
  'failed',
]);

interface ZoneActivity {
  live: boolean;
  waiting: boolean;
}

function zoneActivities(scene: OfficeScene): Map<number, ZoneActivity> {
  const map = new Map<number, ZoneActivity>();
  for (const ch of scene.getCharacters()) {
    if (!ch.present) continue;
    const kind = activityKindOf(ch.agent);
    const waiting = kind === 'waitingPermission' || kind === 'waitingChoice';
    const idle = kind === 'idle' || kind === 'done' || kind === 'failed' || kind === 'stopped';
    const current = map.get(ch.zoneIndex) ?? { live: false, waiting: false };
    if (waiting) current.waiting = true;
    else if (!idle) current.live = true;
    map.set(ch.zoneIndex, current);
  }
  return map;
}

function activeStationsByZone(scene: OfficeScene): Map<string, boolean> {
  const map = new Map<string, boolean>();
  for (const ch of scene.getCharacters()) {
    if (!ch.present || !ch.station) continue;
    const kind = activityKindOf(ch.agent);
    const active = kind !== 'idle' && kind !== 'done' && kind !== 'stopped';
    if (active) map.set(`${ch.zoneIndex}:${ch.station}`, true);
  }
  return map;
}

function zoneAccent(pal: SpritePalette, activity: ZoneActivity | undefined): string {
  if (!activity) return pal.line;
  return activity.live || activity.waiting ? pal.live : pal.line;
}

/** Progress through a repeating cycle, 0..1, purely from elapsedMs. */
function wave(elapsedMs: number, periodMs: number, phase = 0): number {
  if (!Number.isFinite(elapsedMs) || !Number.isFinite(periodMs) || periodMs <= 0) return 0;
  const t = elapsedMs / periodMs + phase;
  return t - Math.floor(t);
}

/** Smooth 0..1 breathing curve: 0 at the ends of the cycle, 1 in the middle. */
function pulse(elapsedMs: number, periodMs: number, phase = 0): number {
  return 0.5 - 0.5 * Math.cos(wave(elapsedMs, periodMs, phase) * Math.PI * 2);
}

function rect(
  ctx: OfficeDrawContext,
  x: number,
  y: number,
  w: number,
  h: number,
  color: string,
): void {
  ctx.fillStyle = color;
  ctx.fillRect(Math.round(x), Math.round(y), Math.max(1, Math.round(w)), Math.max(1, Math.round(h)));
}

function alphaRect(
  ctx: OfficeDrawContext,
  alpha: number,
  x: number,
  y: number,
  w: number,
  h: number,
  color: string,
): void {
  ctx.globalAlpha = alpha;
  rect(ctx, x, y, w, h, color);
  ctx.globalAlpha = 1;
}

/** Pixel-art 2.5D box with a hue-shifted outline, main fill, and 1px top rim highlight. */
function box(
  ctx: OfficeDrawContext,
  x: number,
  y: number,
  w: number,
  h: number,
  fill: string,
  edge: string = F.woodOutline,
  highlight: string = F.woodHi,
): void {
  rect(ctx, x - 1, y - 1, w + 2, h + 2, edge);
  rect(ctx, x, y, w, h, fill);
  if (w >= 4 && h >= 3) rect(ctx, x, y, w, 1, highlight);
}

/** Soft rounded ambient drop shadow grounding furniture onto the floor (~25% opacity). */
function shadow(
  ctx: OfficeDrawContext,
  cx: number,
  base: number,
  w: number,
  h = 4,
  alpha = 0.24,
): void {
  const rw = Math.max(4, Math.round(w));
  const rh = Math.max(2, Math.round(h));
  const left = Math.round(cx - rw / 2);
  const top = Math.round(base - rh / 2);
  alphaRect(ctx, alpha * 0.65, left + 1, top, rw - 2, rh, ROOM.shadow);
  alphaRect(ctx, alpha, left, top + 1, rw, Math.max(1, rh - 2), ROOM.shadow);
}

function measure(ctx: OfficeDrawContext, text: string, fontSize: number): number {
  if (typeof ctx.measureText === 'function') {
    try {
      const width = ctx.measureText(text)?.width;
      if (typeof width === 'number' && Number.isFinite(width)) return width;
    } catch {
      /* fall through to estimate */
    }
  }
  return text.length * fontSize * 0.62;
}

function fitText(ctx: OfficeDrawContext, text: string, maxWidth: number, fontSize: number): string {
  if (maxWidth <= 0) return '';
  if (measure(ctx, text, fontSize) <= maxWidth) return text;
  let out = text;
  while (out.length > 1 && measure(ctx, `${out}…`, fontSize) > maxWidth) out = out.slice(0, -1);
  return `${out}…`;
}

function drawText(
  ctx: OfficeDrawContext,
  text: string,
  x: number,
  y: number,
  color: string,
  fontSize: number,
  align: CanvasTextAlign = 'center',
): void {
  if (!text || typeof ctx.fillText !== 'function') return;
  ctx.fillStyle = color;
  ctx.font = `700 ${fontSize}px ${FONT}`;
  ctx.textAlign = align;
  ctx.textBaseline = 'middle';
  ctx.fillText(text, Math.round(x), Math.round(y));
}

function drawOutlineHighlight(
  ctx: OfficeDrawContext,
  x: number,
  y: number,
  w: number,
  h: number,
  elapsedMs: number,
): void {
  const a = 0.45 + 0.35 * pulse(elapsedMs, 1100);
  alphaRect(ctx, a, x - 1, y - 1, w + 2, 1, '#fff3c4');
  alphaRect(ctx, a, x - 1, y + h, w + 2, 1, '#fff3c4');
  alphaRect(ctx, a, x - 1, y, 1, h, '#fff3c4');
  alphaRect(ctx, a, x + w, y, 1, h, '#fff3c4');
}

function hoveredObjectId(interactions?: OfficeInteractionState): InteractiveObjectId | null {
  return interactions?.hover?.kind === 'object'
    ? (interactions.hover.id as InteractiveObjectId)
    : null;
}

/* ---------- 1. Room Architecture: Back Wall, Warm Floor & Multi-Zone Surfaces ---------- */

/** 3/4 Back wall: warm cream plaster upper, cedar chair rail, oak wainscoting, baseboard. */
function drawWall(ctx: OfficeDrawContext): void {
  rect(ctx, 0, 0, WORLD_W, WORLD_H, ROOM.trim);
  // Top ceiling crown molding.
  rect(ctx, 2, 1, WORLD_W - 4, 2, ROOM.trimHi);
  rect(ctx, 2, 3, WORLD_W - 4, 1, ROOM.outline);
  // Upper warm cream plaster with soft panel breaks.
  rect(ctx, 2, 4, WORLD_W - 4, 22, ROOM.wall);
  rect(ctx, 2, 4, WORLD_W - 4, 2, ROOM.wallHi);
  for (let x = 42; x < WORLD_W - 12; x += 40) {
    rect(ctx, x, 5, 1, 21, ROOM.wallShade);
  }
  // Cedar chair rail.
  rect(ctx, 2, 26, WORLD_W - 4, 1, ROOM.railHi);
  rect(ctx, 2, 27, WORLD_W - 4, 1, ROOM.rail);
  // Warm oak half-height wainscoting with vertical grooves.
  rect(ctx, 2, 28, WORLD_W - 4, 9, ROOM.wainscot);
  for (let x = 6; x < WORLD_W - 4; x += 8) {
    rect(ctx, x, 28, 1, 9, ROOM.wainscotGroove);
  }
  // Baseboard skirting.
  rect(ctx, 2, 37, WORLD_W - 4, 2, ROOM.base);
  rect(ctx, 2, 39, WORLD_W - 4, 1, ROOM.baseShade);
}

/** Low-contrast warm honey-birch plank floor (soft brown seams, no harsh black lines). */
function drawFloor(ctx: OfficeDrawContext): void {
  const inner = 2;
  rect(ctx, inner, WALL_H, WORLD_W - inner * 2, WORLD_H - WALL_H - inner, ROOM.floor);
  let row = 0;
  for (let y = WALL_H; y < WORLD_H - inner; y += 10, row++) {
    const h = Math.min(10, WORLD_H - inner - y);
    rect(ctx, inner, y, WORLD_W - inner * 2, h, row % 2 === 0 ? ROOM.floor : ROOM.floorAlt);
    rect(ctx, inner, y, WORLD_W - inner * 2, 1, ROOM.seam);
    if (h >= 3) rect(ctx, inner, y + 1, WORLD_W - inner * 2, 1, ROOM.floorHi);
    const off = row % 2 === 0 ? 20 : 44;
    for (let x = inner + off; x < WORLD_W - inner; x += 48) {
      rect(ctx, x, y + 1, 1, Math.max(1, h - 1), ROOM.seam);
    }
  }
  // Soft ambient occlusion cast by the back wall onto the floor.
  for (let i = 0; i < 5; i++) {
    alphaRect(ctx, 0.16 - i * 0.03, inner, WALL_H + i, WORLD_W - inner * 2, 1, ROOM.shadow);
  }
  // Gentle bottom edge depth vignette.
  for (let i = 0; i < 5; i++) {
    alphaRect(
      ctx,
      0.02 + i * 0.02,
      inner,
      WORLD_H - inner - 1 - i,
      WORLD_W - inner * 2,
      1,
      ROOM.shadow,
    );
  }
}

/** Distinct floor surfaces: entry tiles, bright Pantry ceramic tiles, Tech mat + cable duct, Lounge rug. */
function drawFloorZones(ctx: OfficeDrawContext): void {
  // 1. Entry threshold tiles (top-left under entrance door, leaving clean walkway to Work Zone).
  const ex = 4;
  const ey = WALL_H;
  for (let j = 0; j < 24; j += 8) {
    for (let i = 0; i < 36; i += 8) {
      const tw = Math.min(8, 36 - i);
      const light = ((i / 8 + j / 8) % 2) === 0;
      rect(ctx, ex + i, ey + j, tw, Math.min(8, 24 - j), light ? ROOM.tileLight : ROOM.tileDark);
    }
  }
  rect(ctx, ex, ey + 24, 36, 1, ROOM.seam);
  // Woven welcome mat right at the door threshold.
  box(ctx, 13, WALL_H + 2, 22, 7, ROOM.entryMat, ROOM.entryMatEdge, ROOM.entryMatHi);
  for (let i = 0; i < 16; i += 4) rect(ctx, 16 + i, WALL_H + 4, 2, 3, ROOM.entryMatEdge);

  // 2. Pantry & Coffee Bar ceramic tile zone (bottom-left; open entrance along the top).
  const px = 4;
  const py = 122;
  const pw = 122;
  const ph = 55;
  rect(ctx, px, py - 1, pw + 1, 1, F.woodShade);
  rect(ctx, px + pw, py, 1, ph, F.woodShade);
  for (let j = 0; j < ph; j += 9) {
    for (let i = 0; i < pw; i += 9) {
      const tw = Math.min(9, pw - i);
      const th = Math.min(9, ph - j);
      const light = ((Math.floor(i / 9) + Math.floor(j / 9)) % 2) === 0;
      rect(ctx, px + i, py + j, tw, th, light ? ROOM.tileLight : ROOM.tileDark);
      rect(ctx, px + i, py + j, tw, 1, ROOM.tileGrout);
      rect(ctx, px + i, py + j, 1, th, ROOM.tileGrout);
    }
  }

  // 3. Tech & Storage Corner anti-static slate mat + floor cable duct (top-right).
  const tx = 260;
  const ty = WALL_H + 2;
  const tw = 54;
  const th = 66;
  rect(ctx, tx - 1, ty - 1, tw + 2, th + 2, ROOM.techMatEdge);
  rect(ctx, tx, ty, tw, th, ROOM.techMat);
  for (let y = ty + 8; y < ty + th; y += 8) rect(ctx, tx + 1, y, tw - 2, 1, ROOM.techMatShade);
  for (let x = tx + 12; x < tx + tw; x += 14) rect(ctx, x, ty + 1, 1, th - 2, ROOM.techMatShade);
  // Floor cable trunking & conduit from server rack across tech mat.
  rect(ctx, 296, 62, 4, 20, F.cable);
  rect(ctx, 272, 78, 28, 4, F.cable);
  for (let x = 274; x < 298; x += 6) rect(ctx, x, 79, 3, 2, F.cableTrim);
  rect(ctx, 297, 65, 2, 3, F.cableTrim);
  rect(ctx, 297, 71, 2, 3, F.cableTrim);

  // 4. Chill / Lounge woven area rug (bottom-right) — sized to enclose both bookcase & sofa cleanly.
  const cx = 174;
  const cy = 118;
  const cw = 140;
  const ch = 56;
  alphaRect(ctx, 0.16, cx + 1, cy + ch + 1, cw, 2, ROOM.shadow);
  rect(ctx, cx - 1, cy - 1, cw + 2, ch + 2, ROOM.carpetShade);
  rect(ctx, cx, cy, cw, ch, ROOM.carpet);
  rect(ctx, cx + 3, cy + 3, cw - 6, ch - 6, ROOM.carpetHi);
  rect(ctx, cx + 5, cy + 5, cw - 10, ch - 10, ROOM.carpetInner);
  for (let y = cy + 8; y < cy + ch - 6; y += 4) {
    alphaRect(ctx, 0.18, cx + 6, y, cw - 12, 1, ROOM.carpetHi);
  }
  for (let y = cy + 2; y < cy + ch - 1; y += 3) {
    rect(ctx, cx - 2, y, 1, 1, F.paperShade);
    rect(ctx, cx + cw + 1, y, 1, 1, F.paperShade);
  }
}

/* ---------- Back Wall Fixtures (Door, Art, Clock, Panoramic Window, Wall Boards) ---------- */

/** Tall wooden entrance door on the back wall (34px tall > 28px character height). */
function drawWallDoor(
  ctx: OfficeDrawContext,
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  const x = 13;
  const y = 6;
  const w = 24;
  const h = 34;
  const sky = SKY_THEMES[interactions?.sky ?? 'dusk'];
  // Door casing + transom light.
  box(ctx, x - 2, y - 1, w + 4, h + 1, F.woodShade, F.woodOutline, F.woodHi);
  rect(ctx, x, y, w, h, F.door);
  rect(ctx, x, y, w, 1, F.doorHi);
  // Frosted upper window pane matching current sky lighting.
  box(ctx, x + 4, y + 4, w - 8, 12, sky.mid, F.woodOutline, F.doorHi);
  rect(ctx, x + 5, y + 5, 3, 9, ROOM.glassGlint);
  rect(ctx, x + 9, y + 5, 1, 6, ROOM.glassGlint);
  // Lower recessed wood panel + brass handle.
  rect(ctx, x + 4, y + 20, w - 8, 11, F.doorShade);
  rect(ctx, x + 5, y + 21, w - 10, 9, F.door);
  rect(ctx, x + w - 5, y + 19, 2, 3, F.gold);
  // Warm sconce lamp above the door.
  box(ctx, x + w / 2 - 4, y - 4, 8, 2, F.paper, F.woodOutline, F.white);
  alphaRect(ctx, 0.16, x + w / 2 - 6, y - 2, 12, 4, ROOM.sunShaft);
  if (hasActiveObjectEffect(interactions, 'door')) {
    const p = objectEffectProgress(interactions, 'door');
    const spread = Math.round(p * 10);
    alphaRect(ctx, 0.75 * (1 - p), x - 2 - spread, y + 14, 2, 6, '#fff3c4');
    alphaRect(ctx, 0.75 * (1 - p), x + w + spread, y + 14, 2, 6, '#fff3c4');
  }
  if (hoveredObjectId(interactions) === 'door') {
    drawOutlineHighlight(ctx, x - 2, y - 1, w + 4, h + 1, elapsedMs);
  }
}

/** Framed botanical wall print. */
function drawFramedArt(ctx: OfficeDrawContext, x: number, y: number, w: number, h: number): void {
  alphaRect(ctx, 0.14, x, y + h + 1, w + 1, 2, ROOM.shadow);
  box(ctx, x, y, w, h, F.paper, F.woodOutline, F.white);
  rect(ctx, x + 2, y + 2, w - 4, h - 4, '#d8e6dc');
  rect(ctx, x + 4, y + h - 5, 4, 3, F.pot);
  rect(ctx, x + 5, y + 4, 2, h - 9, F.plant);
  rect(ctx, x + 3, y + 5, 2, 3, F.plantHi);
  rect(ctx, x + 7, y + 6, 2, 3, F.plantShade);
}

/** Live analog wooden wall clock. */
function drawWallClock(ctx: OfficeDrawContext, x: number, y: number, size = 14): void {
  alphaRect(ctx, 0.14, x, y + size + 1, size + 1, 2, ROOM.shadow);
  box(ctx, x, y, size, size, F.paper, F.woodOutline, F.white);
  const cx = x + size / 2;
  const cy = y + size / 2;
  rect(ctx, cx - 1, y + 2, 2, 1, F.metalDk);
  rect(ctx, cx - 1, y + size - 3, 2, 1, F.metalDk);
  rect(ctx, x + 2, cy, 1, 1, F.metalDk);
  rect(ctx, x + size - 3, cy, 1, 1, F.metalDk);
  const now = new Date();
  const hand = (angle: number, length: number, color: string) => {
    for (let i = 0; i <= Math.round(length * 2); i++) {
      const px = cx + Math.sin(angle) * (i / 2);
      const py = cy - Math.cos(angle) * (i / 2);
      rect(ctx, px, py, 1, 1, color);
    }
  };
  const second = now.getSeconds();
  const minutes = now.getMinutes() + second / 60;
  const hours = (now.getHours() % 12) + minutes / 60;
  hand((hours / 12) * Math.PI * 2, 3.2, F.dark);
  hand((minutes / 60) * Math.PI * 2, 4.6, F.dark);
  hand((second / 60) * Math.PI * 2, 4.8, '#c9544d');
  rect(ctx, cx, cy, 1, 1, '#c9544d');
}

/** Panoramic 3-pane window supporting interactive Day / Dusk / Night sky lighting. */
function drawPanoramicWindow(
  ctx: OfficeDrawContext,
  x: number,
  y: number,
  w: number,
  h: number,
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  const sky = SKY_THEMES[interactions?.sky ?? 'dusk'];
  // Deep window sill + shadow under sill.
  alphaRect(ctx, 0.16, x - 2, y + h + 3, w + 4, 2, ROOM.shadow);
  box(ctx, x, y, w, h, sky.top, F.woodOutline, F.woodHi);
  rect(ctx, x + 1, y + 1, w - 2, Math.floor(h * 0.45), sky.top);
  rect(ctx, x + 1, y + 1 + Math.floor(h * 0.45), w - 2, Math.floor(h * 0.32), sky.mid);
  rect(ctx, x + 1, y + 1 + Math.floor(h * 0.77), w - 2, h - 2 - Math.floor(h * 0.77), sky.bot);
  if (sky.stars) {
    for (let i = 0; i < 12; i++) {
      const seed = ((i + 3) * 2246822519) % 1000003;
      const sx = x + 4 + (seed % (w - 8));
      const sy = y + 2 + ((seed >>> 6) % Math.max(4, Math.floor(h * 0.6)));
      const twinkle = 0.3 + 0.6 * pulse(elapsedMs, 2400 + (i % 5) * 600, (seed % 97) / 97);
      alphaRect(ctx, twinkle, sx, sy, 1, 1, ROOM.star);
    }
  }
  if (sky.moon) {
    const mx = x + w - 14;
    const my = y + 7;
    rect(ctx, mx - 2, my - 2, 5, 5, ROOM.moon);
    rect(ctx, mx, my - 2, 4, 5, sky.top);
  }
  if (sky.sun) {
    const mx = x + w - 15;
    const my = y + 7;
    rect(ctx, mx - 2, my - 2, 5, 5, ROOM.sun);
    alphaRect(ctx, 0.3, mx - 4, my - 4, 9, 9, ROOM.sun);
  }
  if (sky.clouds) {
    const drift = elapsedMs > 0 ? Math.round(wave(elapsedMs, 18000) * 16) : 0;
    rect(ctx, x + 8 + (drift % 14), y + 8, 12, 3, ROOM.cloud);
    rect(ctx, x + 10 + (drift % 14), y + 7, 7, 2, ROOM.cloud);
    rect(ctx, x + 38 - (drift % 10), y + 11, 10, 3, ROOM.cloud);
  }
  alphaRect(ctx, 0.14, x + 6, y + 2, 4, h - 4, ROOM.glassGlint);
  alphaRect(ctx, 0.1, x + 36, y + 2, 5, h - 4, ROOM.glassGlint);
  const pane = Math.floor(w / 3);
  rect(ctx, x + pane, y, 2, h, F.wood);
  rect(ctx, x + pane * 2, y, 2, h, F.wood);
  rect(ctx, x, y + Math.floor(h * 0.65), w, 1, F.woodShade);
  box(ctx, x - 2, y + h, w + 4, 2, F.woodHi, F.woodOutline, F.white);
  if (hoveredObjectId(interactions) === 'window') {
    drawOutlineHighlight(ctx, x - 2, y - 1, w + 4, h + 4, elapsedMs);
  }
}

/** Soft sky-matched light shafts cast from the panoramic window onto the warm wood floor. */
function drawWindowLightShafts(
  ctx: OfficeDrawContext,
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  const mode = interactions?.sky ?? 'dusk';
  const sky = SKY_THEMES[mode];
  const baseAlpha = mode === 'day' ? 0.16 : mode === 'night' ? 0.1 : 0.115;
  const breathe = elapsedMs > 0 ? baseAlpha + 0.03 * pulse(elapsedMs, 7200) : baseAlpha;
  for (let i = 0; i < 44; i += 2) {
    const t = i / 44;
    const alpha = breathe * (1 - t * 0.88);
    const shift = Math.round(i * 0.3);
    alphaRect(ctx, alpha, 84 + shift, WALL_H + i, 21, 2, sky.shaft);
    alphaRect(ctx, alpha, 110 + shift, WALL_H + i, 21, 2, sky.shaft);
    alphaRect(ctx, alpha, 136 + shift, WALL_H + i, 19, 2, sky.shaft);
    if (i < 16) {
      alphaRect(ctx, alpha * 0.45, 86 + shift, WALL_H + i, 17, 2, sky.shaftCore);
      alphaRect(ctx, alpha * 0.45, 112 + shift, WALL_H + i, 17, 2, sky.shaftCore);
      alphaRect(ctx, alpha * 0.45, 138 + shift, WALL_H + i, 15, 2, sky.shaftCore);
    }
  }
  if (elapsedMs <= 0) return;
  const sec = elapsedMs / 1000;
  for (let i = 0; i < 6; i++) {
    const seed = ((i + 1) * 2654435761) % 1000003;
    const bx = 88 + (seed % 64);
    const by = WALL_H + 6 + ((seed >>> 7) % 30);
    const x = bx + Math.sin(sec * 0.32 + i * 1.7) * 3;
    const y = by + Math.cos(sec * 0.24 + i * 0.9) * 2;
    alphaRect(ctx, 0.16 + 0.18 * pulse(elapsedMs, 5600 + i * 450, i * 0.19), x, y, 1, 1, sky.shaftCore);
  }
}

/** Wall-mounted Brainstorm Whiteboard & Kanban Sticky-Notes Board (zero floor obstruction!). */
function drawWallMeetingBoards(
  ctx: OfficeDrawContext,
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  // Wall Whiteboard (left of Meeting Corner).
  const wx = 170;
  const wy = 7;
  const ww = 42;
  const wh = 20;
  alphaRect(ctx, 0.14, wx, wy + wh + 2, ww + 1, 2, ROOM.shadow);
  box(ctx, wx, wy, ww, wh, F.white, F.metalDk, F.white);
  // Architecture flowchart sketch on whiteboard.
  rect(ctx, wx + 4, wy + 4, 8, 5, '#cfe7fa');
  rect(ctx, wx + 4, wy + 4, 8, 1, '#4b8ec8');
  rect(ctx, wx + 12, wy + 6, 4, 1, F.metalDk);
  rect(ctx, wx + 16, wy + 4, 9, 5, '#d1f0e1');
  rect(ctx, wx + 16, wy + 4, 9, 1, '#3fa371');
  rect(ctx, wx + 25, wy + 6, 3, 1, F.metalDk);
  rect(ctx, wx + 28, wy + 4, 9, 5, '#fbe0d6');
  rect(ctx, wx + 28, wy + 4, 9, 1, '#d66b56');
  // Text lines below flowchart.
  rect(ctx, wx + 4, wy + 12, 16, 1, F.metalMid);
  rect(ctx, wx + 4, wy + 15, 11, 1, '#4b8ec8');
  rect(ctx, wx + 20, wy + 12, 14, 1, F.metalMid);
  rect(ctx, wx + 20, wy + 15, 10, 1, '#d66b56');
  // Aluminum marker tray + colored markers.
  rect(ctx, wx + 2, wy + wh, ww - 4, 2, F.metal);
  rect(ctx, wx + 7, wy + wh - 1, 4, 1, '#3f8fc9');
  rect(ctx, wx + 13, wy + wh - 1, 4, 1, '#d65d52');
  rect(ctx, wx + 19, wy + wh - 1, 4, 1, '#3fa371');

  // Wall Kanban / Sticky Notes Board (right of Meeting Corner).
  const kx = 218;
  const ky = 8;
  const kw = 36;
  const kh = 19;
  alphaRect(ctx, 0.14, kx, ky + kh + 2, kw + 1, 2, ROOM.shadow);
  box(ctx, kx, ky, kw, kh, '#b98d5f', F.woodOutline, '#cfa678');
  // 3 Kanban column headers.
  rect(ctx, kx + 12, ky + 2, 1, kh - 4, '#9a7048');
  rect(ctx, kx + 24, ky + 2, 1, kh - 4, '#9a7048');
  const notes = [
    [kx + 3, ky + 3, '#f6db74'],
    [kx + 3, ky + 9, '#f6b2a6'],
    [kx + 15, ky + 3, '#a4d9f5'],
    [kx + 15, ky + 9, '#f6db74'],
    [kx + 15, ky + 14, '#c7b8f5'],
    [kx + 27, ky + 3, '#a8e3b0'],
    [kx + 27, ky + 9, '#a8e3b0'],
  ] as const;
  for (const [nx, ny, col] of notes) {
    rect(ctx, nx, ny, 7, 4, col);
    rect(ctx, nx + 1, ny + 1, 4, 1, F.metalMid);
  }
  if (hoveredObjectId(interactions) === 'whiteboard' || hasActiveObjectEffect(interactions, 'whiteboard')) {
    drawOutlineHighlight(ctx, wx - 1, wy - 1, 86, 23, elapsedMs);
  }
}

/* ---------- 2. Zone Furniture (2.5D Top + Front Depth, Hue-Shifted Outlines, Drop Shadows) ---------- */

/** Rounded ergonomic deep-navy swivel office chair (distinct from light-slate monitor backs). */
function drawSwivelChair(ctx: OfficeDrawContext, cx: number, y: number, s: number): void {
  const bw = Math.round(14 * s);
  const bh = Math.round(10 * s);
  const bx = Math.round(cx - bw / 2);
  const top = Math.round(y - 20 * s);
  // Ambient drop shadow + 5-star caster base.
  shadow(ctx, cx, y + 1, 14 * s, 4 * s, 0.24);
  rect(ctx, cx - 5 * s, y - 1 * s, 10 * s, 2 * s, F.metalDk);
  rect(ctx, cx - 6 * s, y, 2 * s, 1 * s, F.dark);
  rect(ctx, cx + 4 * s, y, 2 * s, 1 * s, F.dark);
  rect(ctx, cx - 1 * s, y - 6 * s, 2 * s, 5 * s, F.metalMid);
  // Rounded seat cushion.
  box(ctx, cx - 6 * s, y - 9 * s, 12 * s, 4 * s, F.chairShade, F.chairEdge, F.chair);
  // Rounded ergonomic backrest (inset top edge for soft rounded silhouette).
  rect(ctx, bx + 1, top - 1, bw - 2, 1, F.chairEdge);
  rect(ctx, bx, top, bw, bh, F.chairEdge);
  rect(ctx, bx + 2, top, bw - 4, 1, F.chairHi);
  rect(ctx, bx + 1, top + 1, bw - 2, Math.max(1, bh - 2), F.chair);
  if (bh >= 6) {
    rect(ctx, bx + 2, top + 2, bw - 4, 1, F.chairHi);
    rect(ctx, bx + 2, top + 5, bw - 4, 2, F.chairShade);
  }
  // Curved armrests flanking the cushion.
  rect(ctx, bx - 1, y - 12 * s, 2 * s, 4 * s, F.chairEdge);
  rect(ctx, bx + bw - 1, y - 12 * s, 2 * s, 4 * s, F.chairEdge);
}

/** 2.5D Workstation Desk with BACK-FACING monitors (since seated agents face south!). */
function drawWorkstationDesk(
  ctx: OfficeDrawContext,
  cx: number,
  y: number,
  s: number,
  opts: {
    width: number;
    walnut?: boolean;
    dual?: boolean;
    lamp?: boolean;
    alert?: boolean;
    active?: boolean;
    withMonitors?: boolean;
  },
  elapsedMs: number,
): void {
  const w = Math.round(opts.width * s);
  const x = Math.round(cx - w / 2);
  const topH = Math.max(3, Math.round(6 * s));
  const frontH = Math.max(2, Math.round(4 * s));
  const top = Math.round(y - topH - frontH - 1 * s);

  const woodTop = opts.walnut ? F.walnut : F.wood;
  const woodHi = opts.walnut ? F.walnutHi : F.woodHi;
  const woodFront = opts.walnut ? F.walnutFront : F.woodFront;
  const woodShade = opts.walnut ? F.walnutShade : F.woodShade;

  // Ambient drop shadow under entire desk footprint.
  shadow(ctx, cx, y + 1, w + 4, 5 * s, 0.26);

  // Metal desk legs & recessed under-desk shadow.
  rect(ctx, x + 2 * s, top + topH + frontH, 2 * s, 3 * s, F.metalDk);
  rect(ctx, x + w - 4 * s, top + topH + frontH, 2 * s, 3 * s, F.metalDk);
  alphaRect(ctx, 0.18, x + 4 * s, top + topH + frontH, w - 8 * s, 2 * s, ROOM.shadow);

  // 2.5D Desk front apron panel (gives true RPG thickness).
  box(ctx, x, top + topH, w, frontH, woodFront, F.woodOutline, woodShade);
  // 2.5D Desk tabletop surface.
  box(ctx, x, top, w, topH, woodTop, F.woodOutline, woodHi);

  if (!opts.withMonitors) return;

  /**
   * Back-facing monitor (viewed from behind): sleek brushed-aluminum rear casing, VESA neck
   * and base, with screen glow radiating UPWARD/NORTH onto the tabletop toward the sitter!
   */
  const drawBackMonitor = (mx: number, isAlert: boolean, phaseOffset: number) => {
    const mw = Math.round(13 * s);
    const mh = Math.round(8 * s);
    const my = top - mh + 3;
    const glowColor = isAlert ? F.screenErr : opts.active ? F.screenOn : F.screenBlue;

    // Screen light spilling backward onto the desk top & keyboard facing the working agent!
    if (opts.active || isAlert) {
      const glow = 0.2 + 0.1 * pulse(elapsedMs, isAlert ? 800 : 2000, phaseOffset * 0.01);
      alphaRect(ctx, glow, mx - 2, top - 2, mw + 4, 5, glowColor);
      alphaRect(ctx, glow * 0.55, mx - 4, top, mw + 8, 4, glowColor);
    }

    // Monitor base foot resting on the desk + angled rear neck.
    rect(ctx, mx + mw / 2 - 3 * s, top + 3, 6 * s, 2, F.metalDk);
    rect(ctx, mx + mw / 2 - 1, top, 2 * s, 3, F.metalMid);

    // Rounded back shell of the display (matte silver-slate rear housing).
    rect(ctx, mx, my - 1, mw, 1, F.metalOutline);
    rect(ctx, mx - 1, my, mw + 2, mh, F.metalOutline);
    rect(ctx, mx, my + mh, mw, 1, F.metalOutline);
    rect(ctx, mx, my, mw, mh, F.crt);
    rect(ctx, mx + 1, my, mw - 2, 1, F.crtBackHi);
    rect(ctx, mx, my + mh - 2, mw, 2, F.crtShade);
    // Centered VESA mount & subtle rear emblem.
    rect(ctx, mx + mw / 2 - 2, my + 2, 4, 3, F.crtShade);
    rect(ctx, mx + mw / 2 - 1, my + 3, 2, 1, F.metalDk);
    // Tiny power/activity LED on bottom-right edge of rear bezel.
    const ledLit = elapsedMs <= 0 || wave(elapsedMs + phaseOffset, isAlert ? 550 : 1200) < 0.7;
    if (ledLit) rect(ctx, mx + mw - 2, my + mh - 1, 1, 1, glowColor);
  };

  if (opts.dual) {
    // Dual-seat team desk: two keyboards on the upper edge facing the sitters + back-facing monitors.
    rect(ctx, x + 5 * s, top + 1 * s, 9 * s, 2 * s, F.keyboard);
    rect(ctx, x + w - 14 * s, top + 1 * s, 9 * s, 2 * s, F.keyboard);
    rect(ctx, cx - 2 * s, top + 1 * s, 3 * s, 3 * s, F.white);
    drawBackMonitor(x + 3 * s, false, 11);
    drawBackMonitor(x + w - 16 * s, false, 73);
  } else {
    // Single workstation: keyboard & mouse on upper tabletop, mug/lamp on left, back monitor right.
    rect(ctx, x + 11 * s, top + 1 * s, 10 * s, 2 * s, F.keyboard);
    rect(ctx, x + 23 * s, top + 1 * s, 2 * s, 2 * s, F.metalHi);
    rect(ctx, x + 5 * s, top + 1 * s, 3 * s, 3 * s, F.white);
    rect(ctx, x + 8 * s, top + 2 * s, 1 * s, 1 * s, F.white);
    if (elapsedMs > 0) {
      const ph = wave(elapsedMs, 2600, x * 0.02);
      alphaRect(ctx, 0.28 * (1 - ph), x + 6 * s, top - 1 - ph * 4, 1, 1, F.white);
    }
    if (opts.lamp) {
      rect(ctx, x + 2 * s, top - 4 * s, 2 * s, 5 * s, F.gold);
      box(ctx, x + 1 * s, top - 6 * s, 5 * s, 3 * s, F.gold, F.woodOutline, F.white);
      alphaRect(ctx, 0.16, x + 1 * s, top - 1 * s, 10 * s, 5 * s, ROOM.sunShaft);
    }
    drawBackMonitor(x + w - 15 * s, Boolean(opts.alert), Math.round(x * 7));
  }
}

/** Zone 2: Rounded meeting stool around the Brainstorm huddle table. */
function drawMeetingStool(ctx: OfficeDrawContext, cx: number, y: number): void {
  shadow(ctx, cx, y + 1, 10, 3, 0.22);
  rect(ctx, cx - 3, y - 3, 1, 4, F.metalDk);
  rect(ctx, cx + 2, y - 3, 1, 4, F.metalDk);
  rect(ctx, cx - 4, y - 7, 8, 4, F.stoolEdge);
  rect(ctx, cx - 3, y - 8, 6, 1, F.stoolEdge);
  rect(ctx, cx - 3, y - 7, 6, 3, F.stool);
  rect(ctx, cx - 2, y - 7, 4, 1, F.stoolHi);
}

/** Zone 2: Compact 2.5D oak huddle / brainstorm table right next to the wall whiteboard & Kanban. */
function drawHuddleTable(ctx: OfficeDrawContext, cx: number, y: number): void {
  const w = 44;
  const topH = 8;
  const frontH = 4;
  const x = Math.round(cx - w / 2);
  const top = Math.round(y - topH - frontH);
  shadow(ctx, cx, y + 1, w + 4, 5, 0.25);
  rect(ctx, x + 4, top + topH + frontH, 2, 3, F.metalDk);
  rect(ctx, x + w - 6, top + topH + frontH, 2, 3, F.metalDk);
  box(ctx, x, top + topH, w, frontH, F.woodFront, F.woodOutline, F.woodShade);
  box(ctx, x, top, w, topH, F.wood, F.woodOutline, F.woodHi);
  // Open blueprint sheet, sticky notes & coffee cup on the meeting table.
  rect(ctx, x + 6, top + 2, 12, 5, F.paper);
  rect(ctx, x + 8, top + 3, 7, 1, '#4b8ec8');
  rect(ctx, x + 8, top + 5, 5, 1, F.metalMid);
  rect(ctx, x + 23, top + 2, 5, 4, '#f6db74');
  rect(ctx, x + 31, top + 3, 4, 3, '#a4d9f5');
  rect(ctx, x + 38, top + 2, 3, 3, F.white);
}

/** Zone 3 (Pantry): Hot/Cold Water Cooler tucked against left wall (separate Y-sort item). */
function drawPantryCooler(
  ctx: OfficeDrawContext,
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  const wx = 10;
  const wy = 128;
  shadow(ctx, wx + 6, wy + 22, 14, 4, 0.25);
  box(ctx, wx, wy + 8, 12, 13, F.fridge, F.metalOutline, F.fridgeHi);
  rect(ctx, wx + 2, wy + 13, 8, 5, F.fridgeShade);
  rect(ctx, wx + 3, wy + 14, 2, 2, '#d65d52');
  rect(ctx, wx + 7, wy + 14, 2, 2, '#4b8ec8');
  box(ctx, wx + 1, wy - 1, 10, 9, F.water, F.metalOutline, F.waterHi);
  rect(ctx, wx + 2, wy + 1, 2, 5, F.waterHi);
  rect(ctx, wx + 3, wy - 3, 6, 2, F.waterShade);
  if (hasActiveObjectEffect(interactions, 'cooler')) {
    const p = objectEffectProgress(interactions, 'cooler');
    alphaRect(ctx, 0.85 * (1 - p), wx + 5, wy + 5 - Math.round(p * 6), 2, 2, F.white);
  }
  if (hoveredObjectId(interactions) === 'cooler') {
    drawOutlineHighlight(ctx, wx - 1, wy - 3, 14, 25, elapsedMs);
  }
}

/** Zone 3 (Pantry): 2.5D Coffee Bar Counter, Espresso Machine, Mini Fridge & Recycling Bin. */
function drawPantryCounter(
  ctx: OfficeDrawContext,
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  const cx = 14;
  const cy = 155;
  const cw = 76;
  const hoverObj = hoveredObjectId(interactions);
  shadow(ctx, cx + cw / 2, cy + 17, cw + 4, 5, 0.26);
  box(ctx, cx, cy + 5, cw, 11, F.woodFront, F.woodOutline, F.woodShade);
  for (let i = cx + 4; i < cx + cw - 12; i += 18) {
    rect(ctx, i, cy + 7, 14, 7, F.woodShade);
    rect(ctx, i + 1, cy + 8, 12, 5, F.woodFront);
    rect(ctx, i + 6, cy + 10, 2, 1, F.gold);
  }
  box(ctx, cx - 1, cy, cw + 2, 5, F.woodHi, F.woodOutline, F.paper);
  rect(ctx, cx, cy + 4, cw, 1, F.wood);

  // Espresso / Coffee Machine on counter with live ready LED & brew burst on click!
  box(ctx, cx + 6, cy - 10, 12, 10, F.espresso, F.outline, F.espressoHi);
  rect(ctx, cx + 8, cy - 5, 8, 4, F.dark);
  rect(ctx, cx + 10, cy - 3, 3, 2, F.white);
  const brewing = hasActiveObjectEffect(interactions, 'espresso');
  const ledOn = brewing || elapsedMs <= 0 || wave(elapsedMs, 2200) < 0.7;
  rect(ctx, cx + 15, cy - 8, 2, 1, brewing ? F.screenWarn : ledOn ? F.screenOn : F.espressoAccent);
  if (elapsedMs > 0) {
    const steamCount = brewing ? 4 : 1;
    for (let i = 0; i < steamCount; i++) {
      const ph = wave(elapsedMs, brewing ? 900 : 2400, i * 0.25);
      alphaRect(ctx, (brewing ? 0.65 : 0.32) * (1 - ph), cx + 9 + i * 2, cy - 12 - ph * 7, 1, 1, F.white);
    }
  }
  if (hoverObj === 'espresso') {
    drawOutlineHighlight(ctx, cx + 5, cy - 11, 14, 12, elapsedMs);
  }

  // Neatly arranged ceramic mugs & biscuit jar.
  for (let i = 0; i < 3; i++) {
    const mx = cx + 24 + i * 8;
    box(ctx, mx, cy - 4, 4, 4, i === 1 ? F.pillowTeal : F.white, F.metalOutline, F.white);
    rect(ctx, mx + 4, cy - 3, 1, 2, F.metalMid);
  }
  box(ctx, cx + 52, cy - 6, 7, 6, F.paper, F.woodOutline, F.white);
  rect(ctx, cx + 53, cy - 8, 5, 2, F.wood);

  // Retro Enamel Mini Fridge beside counter.
  const fx = 94;
  const fy = 149;
  shadow(ctx, fx + 9, fy + 23, 20, 5, 0.26);
  box(ctx, fx, fy, 17, 22, F.fridge, F.metalOutline, F.fridgeHi);
  rect(ctx, fx + 1, fy + 7, 15, 1, F.fridgeShade);
  rect(ctx, fx + 13, fy + 3, 1, 3, F.metalDk);
  rect(ctx, fx + 13, fy + 10, 1, 5, F.metalDk);
  if (hoverObj === 'fridge' || hasActiveObjectEffect(interactions, 'fridge')) {
    drawOutlineHighlight(ctx, fx - 1, fy - 1, 19, 24, elapsedMs);
  }

  // Office Trash / Recycling Bin neatly beside the fridge.
  const bx = 114;
  const by = 161;
  shadow(ctx, bx + 4, by + 11, 10, 3, 0.24);
  box(ctx, bx, by, 8, 10, F.metalMid, F.metalOutline, F.metalHi);
  rect(ctx, bx + 1, by + 1, 6, 2, F.dark);
  rect(ctx, bx + 3, by + 5, 2, 2, F.screenOn);
}

/** Zone 4 (Tech): 3-drawer metal filing cabinet. */
function drawCabinet(ctx: OfficeDrawContext, x: number, y: number, s: number): void {
  const w = Math.round(18 * s);
  const h = Math.round(20 * s);
  shadow(ctx, x + w / 2, y + h + 1, w + 3, 4 * s, 0.24);
  box(ctx, x, y, w, h, F.metal, F.metalOutline, F.metalHi);
  const rowH = h / 3;
  for (let r = 0; r < 3; r++) {
    const ry = y + Math.round(r * rowH);
    if (r > 0) rect(ctx, x + 1, ry, w - 2, 1, F.metalDk);
    rect(ctx, x + Math.round(w / 2 - 2 * s), ry + Math.round(rowH / 2), Math.max(2, 4 * s), 1, F.metalDk);
  }
}

/** Zone 4 (Tech): Server rack with animated blinking LEDs & click diagnostics chase! */
function drawRack(
  ctx: OfficeDrawContext,
  x: number,
  y: number,
  s: number,
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  const w = Math.round(18 * s);
  const h = Math.round(28 * s);
  const diag = s >= 0.8 && hasActiveObjectEffect(interactions, 'server');
  shadow(ctx, x + w / 2, y + h + 1, w + 3, 5 * s, 0.28);
  box(ctx, x, y, w, h, F.metalDk, F.metalOutline, F.metal);
  const rowH = (h - 4 * s) / 5;
  for (let r = 0; r < 5; r++) {
    const sy = y + 2 * s + r * rowH;
    rect(ctx, x + 2 * s, sy, w - 7 * s, Math.max(1, rowH - 2 * s), F.screen);
    rect(ctx, x + 3 * s, sy + 1, w - 9 * s, 1, F.metalMid);
    const lit = diag || wave(elapsedMs + x * 11, diag ? 350 : 1100 + r * 140, r * 0.27) < 0.55;
    const led = !lit
      ? F.metalDk
      : diag
        ? r % 2 === 0
          ? F.screenOn
          : F.screenBlue
        : r % 3 === 0
          ? F.screenOn
          : r % 3 === 1
            ? F.screenWarn
            : F.screenBlue;
    rect(ctx, x + w - 4 * s, sy + 1, Math.max(1, 2 * s), Math.max(1, 2 * s), led);
    if (lit && elapsedMs > 0) {
      alphaRect(ctx, diag ? 0.35 : 0.18, x + w - 5 * s, sy, 4 * s, 4 * s, led);
    }
  }
  if (elapsedMs > 0) {
    const scan = wave(elapsedMs + x * 17, diag ? 900 : 3000);
    alphaRect(ctx, diag ? 0.35 : 0.18, x + 2 * s, y + 2 * s + scan * (h - 5 * s), w - 4 * s, 1, F.screenBlue);
  }
  if (s >= 0.8 && hoveredObjectId(interactions) === 'server') {
    drawOutlineHighlight(ctx, x - 1, y - 1, w + 2, h + 2, elapsedMs);
  }
}

/** Zone 4 (Tech): 2 neatly stacked taped storage boxes tucked against the right wall. */
function drawStorageBoxes(ctx: OfficeDrawContext, cx: number, y: number, s: number): void {
  const base = y;
  shadow(ctx, cx, base + 1, 22 * s, 4 * s, 0.24);
  box(ctx, cx - 10 * s, base - 9 * s, 11 * s, 9 * s, F.crate, F.woodOutline, F.crateHi);
  rect(ctx, cx - 6 * s, base - 9 * s, 3 * s, 3 * s, F.paperShade);
  box(ctx, cx + 1 * s, base - 10 * s, 10 * s, 10 * s, F.crateShade, F.woodOutline, F.crate);
  rect(ctx, cx + 4 * s, base - 10 * s, 3 * s, 3 * s, F.paperShade);
  box(ctx, cx - 5 * s, base - 16 * s, 10 * s, 7 * s, F.crate, F.woodOutline, F.crateHi);
  rect(ctx, cx - 2 * s, base - 16 * s, 4 * s, 2 * s, F.paper);
}

/** Zone 4 (Lounge): Compact oak bookcase positioned 100% inside the lounge woven rug. */
function drawBookcase(
  ctx: OfficeDrawContext,
  x: number,
  y: number,
  s: number,
  elapsedMs = 0,
  interactions?: OfficeInteractionState,
): void {
  const w = Math.round(24 * s);
  const h = Math.round(24 * s);
  shadow(ctx, x + w / 2, y + h + 1, w + 3, 4 * s, 0.25);
  box(ctx, x, y, w, h, F.wood, F.woodOutline, F.woodHi);
  const rowH = (h - 4 * s) / 3;
  let k = 0;
  for (let row = 0; row < 3; row++) {
    const sy = y + 2 * s + row * rowH;
    rect(ctx, x + 1, sy, w - 2, Math.max(1, rowH - 1), F.woodShade);
    rect(ctx, x + 1, sy + rowH - 1, w - 2, Math.max(1, s), F.woodOutline);
    const bw = Math.max(2, Math.floor((w - 4) / 9));
    for (let b = 0; b < 8; b++) {
      const bh = Math.max(2, rowH - 2 - ((row + b) % 3) * s);
      rect(
        ctx,
        x + 2 + b * (bw + 1),
        sy + (rowH - 1 - bh),
        bw,
        bh,
        BOOKS[k % BOOKS.length]!,
      );
      k++;
    }
  }
  if (s >= 0.8) {
    box(ctx, x + 2, y - 3, 5, 3, F.pot, F.woodOutline, F.potHi);
    rect(ctx, x + 1, y - 4, 7, 2, F.plant);
    rect(ctx, x + 3, y - 5, 3, 1, F.plantHi);
    rect(ctx, x + 1, y - 2, 1, 4, F.plantShade);
    if (hoveredObjectId(interactions) === 'bookcase' || hasActiveObjectEffect(interactions, 'bookcase')) {
      drawOutlineHighlight(ctx, x - 1, y - 1, w + 2, h + 2, elapsedMs);
    }
  }
}

/** Zone 4 (Lounge): Plush 2.5D terracotta-coral sofa with armrests & throw pillows. */
function drawSofa(ctx: OfficeDrawContext, cx: number, y: number, s: number): void {
  const w = Math.round(78 * s);
  const x = Math.round(cx - w / 2);
  const top = Math.round(y - 10 * s);
  const h = Math.round(17 * s);
  shadow(ctx, cx, y + 8 * s, w + 4, 6 * s, 0.25);
  // Wooden sofa legs.
  rect(ctx, x + 3 * s, top + h, 2 * s, 2 * s, F.woodShade);
  rect(ctx, x + w - 5 * s, top + h, 2 * s, 2 * s, F.woodShade);
  // Sofa body & plump cushioned back.
  box(ctx, x, top, w, h, F.sofa, F.fabricOutline, F.sofaHi);
  // Rolled armrests on left & right.
  box(ctx, x - 2 * s, top + 3 * s, 5 * s, h - 4 * s, F.sofaHi, F.fabricOutline, F.sofaHi);
  box(ctx, x + w - 3 * s, top + 3 * s, 5 * s, h - 4 * s, F.sofaHi, F.fabricOutline, F.sofaHi);
  // 3 seat cushions with seam shading.
  const seats = 3;
  const innerW = w - 6 * s;
  const sw = innerW / seats;
  for (let i = 0; i < seats; i++) {
    const sx = x + 3 * s + i * sw;
    rect(ctx, sx, top + 2 * s, sw - 1, 7 * s, F.sofaShade);
    rect(ctx, sx, top + 2 * s, sw - 1, 1, F.sofaHi);
  }
  rect(ctx, x + 2, top + h - 4 * s, w - 4, 2 * s, F.sofaShade);
  // Cozy accent throw pillows.
  if (s >= 0.8) {
    box(ctx, x + 5, top + 3, 7, 5, F.pillowCream, F.fabricOutline, F.white);
    box(ctx, x + w - 12, top + 3, 7, 5, F.pillowTeal, F.fabricOutline, F.waterHi);
  }
}

/** Foreground oak coffee table in front of the lounge sofa (hides sitter's feet cleanly). */
function drawCoffeeTable(ctx: OfficeDrawContext, cx: number, feetY: number, s: number): void {
  const tw = Math.round(34 * s);
  const tx = Math.round(cx - tw / 2);
  const ty = Math.round(feetY - 5 * s);
  shadow(ctx, cx, ty + 11 * s, tw + 2, 4 * s, 0.24);
  rect(ctx, tx + 2 * s, ty + 7 * s, 2 * s, 4 * s, F.woodShade);
  rect(ctx, tx + tw - 4 * s, ty + 7 * s, 2 * s, 4 * s, F.woodShade);
  box(ctx, tx, ty + 5 * s, tw, 3 * s, F.woodFront, F.woodOutline, F.woodShade);
  box(ctx, tx, ty, tw, 6 * s, F.wood, F.woodOutline, F.woodHi);
  // Coffee mug + open magazine on the table.
  rect(ctx, tx + tw - 9 * s, ty - 2 * s, 4 * s, 4 * s, F.white);
  rect(ctx, tx + tw - 5 * s, ty - 1 * s, 1 * s, 2 * s, F.metalMid);
  rect(ctx, tx + 4 * s, ty + 1 * s, 8 * s, 3 * s, F.paper);
  rect(ctx, tx + 5 * s, ty + 2 * s, 5 * s, 1, '#4b8ec8');
}

/** Lush large corner Monstera / indoor plant in a ceramic terracotta pot (NEVER in walkways). */
function drawMonsteraPlant(
  ctx: OfficeDrawContext,
  cx: number,
  base: number,
  elapsedMs = 0,
): void {
  shadow(ctx, cx, base + 1, 14, 4, 0.24);
  // Terracotta ceramic pot with rim highlight.
  box(ctx, cx - 5, base - 8, 10, 8, F.pot, F.woodOutline, F.potHi);
  rect(ctx, cx - 6, base - 9, 12, 2, F.potHi);
  rect(ctx, cx - 5, base - 3, 10, 2, F.potShade);
  // Wide lush Monstera canopy with gentle breeze sway.
  const sway = elapsedMs > 0 ? Math.round(Math.sin((elapsedMs / 3000 + cx * 0.04) * Math.PI * 2)) : 0;
  // Back foliage cluster.
  rect(ctx, cx - 7 + sway, base - 16, 14, 7, F.plantOutline);
  rect(ctx, cx - 6 + sway, base - 15, 12, 5, F.plantShade);
  // Left & right broad leaves.
  box(ctx, cx - 9 + sway, base - 18, 6, 5, F.plant, F.plantOutline, F.plantHi);
  box(ctx, cx + 3 + sway, base - 19, 6, 5, F.plant, F.plantOutline, F.plantHi);
  // Tall center leaf frond.
  box(ctx, cx - 3 + sway, base - 23, 7, 7, F.plant, F.plantOutline, F.plantHi);
  rect(ctx, cx + sway, base - 22, 1, 5, F.plantHi);
  // Front overhanging leaf.
  box(ctx, cx - 4, base - 13, 8, 4, F.plantHi, F.plantOutline, F.plantHi);
}

/** Station furniture renderer (shared between Session and Shared modes). */
function drawStation(
  ctx: OfficeDrawContext,
  zone: SceneZone,
  station: OfficeStation,
  mode: OfficeSceneMode,
  active: boolean,
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  const s = mode === 'shared' ? 0.55 : 1;
  const point = furniturePoint(zone, station);
  const x = point.x;
  const y = point.y;

  // Wall-mounted Meeting boards & Door live on the Back Wall in session mode, not on the floor.
  if (station === 'whiteboard' || station === 'planning' || station === 'door') {
    return;
  }

  switch (station) {
    case 'lead':
      drawWorkstationDesk(
        ctx,
        x,
        y,
        s,
        { width: 44, walnut: true, lamp: mode === 'session', active, withMonitors: mode === 'session' },
        elapsedMs,
      );
      break;
    case 'desk':
      drawWorkstationDesk(
        ctx,
        x,
        y,
        s,
        { width: 50, dual: mode === 'session', active, withMonitors: mode === 'session' },
        elapsedMs,
      );
      break;
    case 'workbench':
      drawWorkstationDesk(
        ctx,
        x,
        y,
        s,
        { width: 44, active, withMonitors: mode === 'session' },
        elapsedMs,
      );
      break;
    case 'failed':
      drawWorkstationDesk(
        ctx,
        x,
        y,
        s,
        { width: 44, alert: active, active, withMonitors: mode === 'session' },
        elapsedMs,
      );
      break;
    case 'library':
      drawBookcase(ctx, x - 12 * s, y - 24 * s, s, elapsedMs, interactions);
      break;
    case 'cabinet':
      drawCabinet(ctx, x - 9 * s, y - 20 * s, s);
      break;
    case 'terminal':
      drawRack(ctx, x - 9 * s, y - 28 * s, s, elapsedMs, interactions);
      break;
    case 'lounge':
      drawSofa(ctx, x, y, s);
      break;
    case 'archive':
      drawStorageBoxes(ctx, x, y, s);
      break;
  }
}

/* ---------- Shared-mode zone rooms ---------- */

function drawZones(
  ctx: OfficeDrawContext,
  pal: SpritePalette,
  zones: SceneZone[],
  mode: OfficeSceneMode,
  activities: Map<number, ZoneActivity>,
  elapsedMs: number,
): void {
  if (mode !== 'shared') return;
  for (const zone of zones) {
    const activity = activities.get(zone.index);
    const accent = zoneAccent(pal, activity);
    const w = zone.width - 1;
    const h = zone.height - 1;
    const lit = activity?.live || activity?.waiting;
    const p = lit ? pulse(elapsedMs, activity?.waiting ? 1500 : 3400, zone.index * 0.21) : 0;
    rect(ctx, zone.x, zone.y, w, h, ROOM.trim);
    rect(ctx, zone.x + 1, zone.y + 1, w - 2, 9, ROOM.wall);
    rect(ctx, zone.x + 1, zone.y + 10, w - 2, 3, ROOM.wainscot);
    rect(ctx, zone.x + 1, zone.y + 13, w - 2, h - 14, ROOM.floor);
    for (let ty = zone.y + 13; ty < zone.y + h - 1; ty += 9) {
      rect(ctx, zone.x + 1, ty, w - 2, 1, ROOM.seam);
    }
    // Mini dusk window + session status bar.
    rect(ctx, zone.x + 4, zone.y + 2, 12, 6, ROOM.glassTop);
    rect(ctx, zone.x + 5, zone.y + 3, 2, 2, ROOM.star);
    rect(ctx, zone.x + 11, zone.y + 5, 2, 1, ROOM.star);
    rect(ctx, zone.x + 4, zone.y + 2, 12, 1, F.wood);
    rect(ctx, zone.x + 4, zone.y + 7, 12, 1, F.wood);
    rect(ctx, zone.x + 21, zone.y + 3, w - 26, 2, accent);
    if (p > 0) alphaRect(ctx, 0.25 + 0.55 * p, zone.x + 21, zone.y + 3, w - 26, 2, accent);
    rect(ctx, zone.x + 21, zone.y + 6, Math.max(6, Math.floor((w - 26) / 2)), 1, ROOM.wallShade);
  }
}

/* ---------- Characters and marks ---------- */

function presentCharacters(scene: OfficeScene): SceneCharacter[] {
  return scene
    .getCharacters()
    .filter((c) => c.present)
    .sort((a, b) => a.y - b.y || a.x - b.x || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

/** The little drifting z above a sleeping character (3x3 pixel glyph). */
function drawZ(ctx: OfficeDrawContext, x: number, y: number, alpha: number, color: string): void {
  alphaRect(ctx, alpha, x, y, 3, 1, color);
  alphaRect(ctx, alpha, x + 1, y + 1, 1, 1, color);
  alphaRect(ctx, alpha, x, y + 2, 3, 1, color);
}

function drawSceneCharacters(
  ctx: OfficeDrawContext,
  pal: SpritePalette,
  chars: SceneCharacter[],
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  const hoveredAgentId = interactions?.hover?.kind === 'agent' ? interactions.hover.id : null;
  for (const ch of chars) {
    const reaction = elapsedMs > 0 ? activeReactionFor(interactions, ch.id) : null;
    const effectivePose =
      reaction?.kind === 'startle'
        ? 'waiting'
        : reaction?.kind === 'ping'
          ? 'delegating'
          : ch.pose;
    const frame = animationFrame(effectivePose, elapsedMs + (ch.persona.seed % 900));
    const airborne = (effectivePose === 'delegating' || effectivePose === 'waiting') && frame % 2 === 1;
    const shadowW = airborne ? 10 : 14;
    alphaRect(ctx, 0.26, ch.x - shadowW / 2 + 1, ch.y - 2, shadowW - 2, 2, ROOM.shadow);
    alphaRect(ctx, 0.26, ch.x - shadowW / 2, ch.y - 1, shadowW, 1, ROOM.shadow);

    if (hoveredAgentId === ch.id) {
      const a = 0.55 + 0.35 * pulse(elapsedMs, 900);
      alphaRect(ctx, a, ch.x - 9, ch.y - 2, 18, 3, '#fff3c4');
    }

    const visualH = characterVisualHeight(ch.persona);
    if (effectivePose === 'waiting') {
      const p = pulse(elapsedMs + ch.persona.seed * 31, 1300);
      const spread = 9 + Math.round(p * 4);
      alphaRect(ctx, 0.5 * (1 - p), ch.x - spread - 2, ch.y - 1, 2, 1, pal.live);
      alphaRect(ctx, 0.5 * (1 - p), ch.x + spread, ch.y - 1, 2, 1, pal.live);
    }
    // Avoid duplicate overhead FX: when a speech/status bubble (like ✓ for done) or reaction
    // is active, skip floating Zzz so the two never overlap.
    if (
      effectivePose === 'sleeping' &&
      elapsedMs > 0 &&
      !reaction &&
      bubbleForAgent(ch.agent) === null
    ) {
      const p = wave(elapsedMs + ch.persona.seed * 53, 2800);
      drawZ(
        ctx,
        ch.x + 7 + Math.round(p * 3),
        ch.y - visualH - 1 - Math.round(p * 7),
        0.9 * (1 - p),
        '#93c5fd',
      );
      if (p > 0.3) {
        const p2 = (p - 0.3) / 0.7;
        drawZ(
          ctx,
          ch.x + 10 + Math.round(p2 * 2),
          ch.y - visualH - 5 - Math.round(p2 * 5),
          0.75 * (1 - p2),
          '#60a5fa',
        );
      }
    }
    if (
      (effectivePose === 'typing' ||
        effectivePose === 'running' ||
        effectivePose === 'editing' ||
        effectivePose === 'searching') &&
      elapsedMs > 0
    ) {
      const ph = wave(elapsedMs + (ch.persona.seed % 700), 1100);
      if (ph < 0.45) {
        const side = ch.facing === 'left' ? -1 : 1;
        const lift = Math.round((ph / 0.45) * 9);
        alphaRect(ctx, 0.85 * (1 - ph / 0.45), ch.x + side * 6, ch.y - 13 - lift, 1, 1, '#38bdf8');
        alphaRect(ctx, 0.85 * (1 - ph / 0.45), ch.x - side * 5, ch.y - 15 - Math.round(lift * 0.7), 1, 1, '#34d399');
      }
    }
    if (effectivePose === 'delegating' && elapsedMs > 0) {
      const ph = wave(elapsedMs + ch.persona.seed * 29, 1400);
      const pts = [
        [-9, -visualH + 1],
        [9, -visualH],
        [-8, -visualH + 7],
        [8, -visualH + 6],
      ] as const;
      for (let i = 0; i < pts.length; i++) {
        const [dx, dy] = pts[i]!;
        const rise = Math.round(((ph + i * 0.25) % 1) * 5);
        alphaRect(ctx, 0.85 * (1 - ((ph + i * 0.25) % 1)), ch.x + dx, ch.y + dy - rise, 1, 1, CONFETTI_COLORS[i]!);
      }
    }
    drawCharacter(
      ctx,
      {
        x: ch.x,
        y: ch.y,
        scale: CHAR_SCALE,
        persona: ch.persona,
        pose: effectivePose,
        frame,
        facing: ch.facing,
      },
      pal,
    );
  }
}

/** Speech bubble: crisp parchment-white, soft hue-shifted outline, small tail, one motion per tone. */
function drawBubble(
  ctx: OfficeDrawContext,
  bubble: OfficeBubble,
  ch: SceneCharacter,
  zone: SceneZone | null,
  elapsedMs: number,
): void {
  const fontSize = 6;
  const glyph = bubble.text.length <= 1;
  const maxTextW = bubble.tone === 'info' ? 92 : 50;
  const text = glyph ? bubble.text : fitText(ctx, bubble.text, maxTextW, fontSize);
  const textWidth = glyph ? 4 : measure(ctx, text, fontSize);
  const w = Math.max(10, Math.min(maxTextW + 10, Math.round(textWidth + 8)));
  const h = 11;
  const tone =
    bubble.tone === 'wait'
      ? '#b07f22'
      : bubble.tone === 'error'
        ? '#b83c32'
        : bubble.tone === 'done'
          ? '#287a45'
          : F.dark;
  let dy = 0;
  let dx = 0;
  if (elapsedMs > 0) {
    if (bubble.tone === 'wait') dy = -Math.round(pulse(elapsedMs, 1100) * 2);
    else if (bubble.tone === 'error') {
      const step = Math.floor(elapsedMs / 140) % 6;
      dx = step === 1 ? -1 : step === 3 ? 1 : 0;
    } else if (bubble.tone === 'done') dy = -Math.round(wave(elapsedMs, 1800) * 2);
    else dy = -Math.round(pulse(elapsedMs, 1700));
  }
  const visualH = characterVisualHeight(ch.persona);
  let bx = Math.round(ch.x - w / 2) + dx;
  let by = Math.round(ch.y - visualH * CHAR_SCALE - h - 3) + dy;
  if (zone) {
    bx = Math.min(zone.x + zone.width - w - 2, Math.max(zone.x + 2, bx));
    by = Math.min(zone.y + zone.height - h - 4, Math.max(zone.y + 12, by));
  } else {
    bx = Math.min(WORLD_W - w - 2, Math.max(2, bx));
    by = Math.min(WORLD_H - h - 4, Math.max(6, by));
  }
  alphaRect(ctx, 0.16, bx, by + h + 1, w, 1, ROOM.shadow);
  rect(ctx, bx - 1, by - 1, w + 2, h + 2, F.outline);
  rect(ctx, bx, by, w, h, F.paper);
  rect(ctx, bx, by, w, 1, F.white);
  rect(ctx, bx, by + h - 1, w, 1, tone);
  const tailX = Math.max(bx + 2, Math.min(bx + w - 3, Math.round(ch.x)));
  rect(ctx, tailX - 1, by + h, 3, 2, F.outline);
  rect(ctx, tailX, by + h, 1, 1, F.paper);
  drawText(ctx, text, bx + w / 2, by + h / 2 - 0.5, bubble.tone === 'neutral' ? F.dark : tone, fontSize);
}

function drawSceneBubbles(
  ctx: OfficeDrawContext,
  zones: SceneZone[],
  chars: SceneCharacter[],
  elapsedMs: number,
  interactions?: OfficeInteractionState,
): void {
  const byZone = new Map(zones.map((z) => [z.index, z]));
  for (const ch of chars) {
    const reaction = elapsedMs > 0 ? activeReactionFor(interactions, ch.id) : null;
    const bubble: OfficeBubble | null = reaction
      ? { text: reaction.text, tone: reaction.kind === 'startle' ? 'wait' : 'info' }
      : bubbleForAgent(ch.agent);
    if (!bubble) continue;
    drawBubble(ctx, bubble, ch, byZone.get(ch.zoneIndex) ?? null, elapsedMs);
  }
}

/** Shared mode: a nameplate per room with the session title and its status lamp. */
function drawNameplates(
  ctx: OfficeDrawContext,
  pal: SpritePalette,
  zones: SceneZone[],
  activities: Map<number, ZoneActivity>,
  elapsedMs: number,
): void {
  for (const zone of zones) {
    const activity = activities.get(zone.index);
    const accent = zoneAccent(pal, activity);
    const lit = Boolean(activity?.live || activity?.waiting);
    const w = zone.width - 8;
    const x = zone.x + 4;
    const y = zone.y + 14;
    rect(ctx, x - 1, y - 1, w + 2, NAMEPLATE_H + 2, F.outline);
    rect(ctx, x, y, w, NAMEPLATE_H, F.dark);
    rect(ctx, x, y, w, 1, F.metalDk);
    const lamp = lit ? accent : F.metalDk;
    rect(ctx, x + 2, y + 2, 4, 5, lamp);
    if (lit) {
      alphaRect(
        ctx,
        0.3 + 0.5 * pulse(elapsedMs, activity?.waiting ? 1500 : 3400, zone.index * 0.21),
        x + 2,
        y + 2,
        4,
        5,
        accent,
      );
    }
    const title = (zone.title ?? '').trim() || 'Untitled session';
    const text = fitText(ctx, title, w - 12, 6);
    drawText(ctx, text, x + 8, y + NAMEPLATE_H / 2, F.white, 6, 'left');
  }
}

/** Draw one complete office frame in logical world coordinates (320 x 180). */
export function drawOfficeFrame(
  ctx: OfficeDrawContext,
  scene: OfficeScene,
  palette: SpritePalette,
  mode: OfficeSceneMode,
  elapsedMs = 0,
  interactions?: OfficeInteractionState,
): void {
  const zones = scene.getZones();
  const activities = zoneActivities(scene);
  const activeStations = activeStationsByZone(scene);
  const chars = presentCharacters(scene);
  ctx.imageSmoothingEnabled = false;
  ctx.globalAlpha = 1;

  rect(ctx, 0, 0, WORLD_W, WORLD_H, ROOM.trim);
  if (mode === 'session') {
    // 1. Architecture shell: 3/4 wall, door, art, live clock, panoramic window, wall boards.
    drawWall(ctx);
    drawWallDoor(ctx, elapsedMs, interactions);
    drawFramedArt(ctx, 45, 9, 12, 13);
    drawWallClock(ctx, 61, 8, 14);
    drawPanoramicWindow(ctx, 81, 6, 76, 22, elapsedMs, interactions);
    drawWallMeetingBoards(ctx, elapsedMs, interactions);
    // 2. Low-contrast warm wood floor + Pantry tiles + Tech mat + Lounge woven rug + light shafts.
    drawFloor(ctx);
    drawFloorZones(ctx);
    drawWindowLightShafts(ctx, elapsedMs, interactions);
  }
  drawZones(ctx, palette, zones, mode, activities, elapsedMs);
  if (mode === 'shared') drawNameplates(ctx, palette, zones, activities, elapsedMs);

  // 3. Y-sorted 2.5D furniture, swivel chairs, corner Monstera plants, and characters.
  type Drawable = { y: number; order: number; draw: () => void };
  const drawables: Drawable[] = [];

  if (mode === 'session') {
    // Zone 2 Meeting Corner: Huddle Table right near Whiteboard/Kanban + 3 meeting stools.
    drawables.push({
      y: 63,
      order: 0,
      draw: () => {
        drawMeetingStool(ctx, 196, 68);
        drawMeetingStool(ctx, 228, 68);
      },
    });
    drawables.push({
      y: 80,
      order: 0,
      draw: () => drawHuddleTable(ctx, 212, 80),
    });
    drawables.push({
      y: 87,
      order: 0,
      draw: () => drawMeetingStool(ctx, 212, 87),
    });
    // Zone 3 Pantry & Coffee Bar (split by Y for accurate dynamic Z-order).
    drawables.push({
      y: 149,
      order: 0,
      draw: () => drawPantryCooler(ctx, elapsedMs, interactions),
    });
    drawables.push({
      y: 171,
      order: 0,
      draw: () => drawPantryCounter(ctx, elapsedMs, interactions),
    });
    // 4 Corner Monstera indoor plants (strictly at corners & zone edges, never in walkways).
    for (const [px, py] of [
      [44, 47],
      [165, 47],
      [142, 171],
      [307, 169],
    ] as const) {
      drawables.push({
        y: py,
        order: 0,
        draw: () => drawMonsteraPlant(ctx, px, py, elapsedMs),
      });
    }
  }

  for (const zone of zones) {
    const s = mode === 'shared' ? 0.55 : 1;
    for (const station of STATIONS) {
      const p = furniturePoint(zone, station);
      const isStationActive = Boolean(activeStations.get(`${zone.index}:${station}`));

      if (mode === 'session' && DESK_STATIONS.has(station)) {
        if (station === 'desk') {
          drawables.push({
            y: p.y - 6,
            order: 0,
            draw: () => {
              drawSwivelChair(ctx, p.x - 11, p.y, s);
              drawSwivelChair(ctx, p.x + 11, p.y, s);
            },
          });
        } else {
          drawables.push({
            y: p.y - 6,
            order: 0,
            draw: () => drawSwivelChair(ctx, p.x, p.y, s),
          });
        }
      }

      const sortY = STATIONS_BEHIND_CHARACTER.has(station)
        ? p.y - 2
        : DESK_STATIONS.has(station)
          ? p.y + 1
          : p.y;
      drawables.push({
        y: sortY,
        order: 0,
        draw: () =>
          drawStation(ctx, zone, station, mode, isStationActive, elapsedMs, interactions),
      });
    }

    const loungeFeet = stationPoint(zone, 'lounge', 0);
    drawables.push({
      y: loungeFeet.y + 4,
      order: 0,
      draw: () => drawCoffeeTable(ctx, loungeFeet.x, loungeFeet.y, s),
    });
  }

  for (const ch of chars) {
    drawables.push({
      y: ch.y - 1,
      order: 1,
      draw: () => drawSceneCharacters(ctx, palette, [ch], elapsedMs, interactions),
    });
  }
  drawables.sort((a, b) => a.y - b.y || a.order - b.order);
  for (const d of drawables) d.draw();

  drawSceneBubbles(ctx, zones, chars, elapsedMs, interactions);
  ctx.globalAlpha = 1;
}

/* ---------- Component ---------- */

function resolvePalette(): SpritePalette {
  let style: CSSStyleDeclaration | null = null;
  if (typeof document !== 'undefined' && typeof getComputedStyle === 'function') {
    try {
      style = getComputedStyle(document.documentElement);
    } catch {
      style = null;
    }
  }
  return resolveThemePalette((name) => (style ? style.getPropertyValue(name) : ''));
}

/** Run the scene forward synchronously so a reduced-motion frame is not left at the door. */
function settleScene(scene: OfficeScene): void {
  for (let i = 0; i < MAX_SETTLE_STEPS; i++) {
    if (!scene.step(MAX_STEP_MS)) break;
  }
}

function worldWidth(canvas: HTMLCanvasElement): number {
  return canvas.width > 0 ? canvas.width : WORLD_W;
}

function worldHeight(canvas: HTMLCanvasElement): number {
  return canvas.height > 0 ? canvas.height : WORLD_H;
}

function sameMetrics(a: CanvasMetrics, b: CanvasMetrics): boolean {
  return (
    a.scale === b.scale &&
    a.width === b.width &&
    a.height === b.height &&
    a.cssWidth === b.cssWidth &&
    a.cssHeight === b.cssHeight
  );
}

/**
 * Canvas 2D office floor for both office pages. It keeps one OfficeScene for its lifetime,
 * animates with one requestAnimationFrame loop only while visible and allowed motion, and
 * draws a settled static frame when the user prefers reduced motion or jsdom has no 2D
 * context. The stage width is remembered per browser and snaps to integer world-pixel scale
 * so the canvas stays crisp at any devicePixelRatio. The page's text list is the accessible
 * alternative; the canvas carries a label.
 */
const TOOLTIP_ROLE_LABEL: Record<Archetype, string> = {
  lead: 'Lead',
  builder: 'Builder',
  validator: 'Validator',
  documenter: 'Documenter',
  member: 'Agent',
};

type CanvasTooltipState =
  | { kind: 'agent'; x: number; y: number; agent: OfficeAgent }
  | { kind: 'object'; x: number; y: number; object: InteractiveObjectDef };

export function OfficeCanvas({
  mode,
  agents,
  sessions,
  onOpenSession,
  label,
  sessionId,
}: OfficeCanvasProps) {
  const themeVersion = usePreferences((s) => s.themeVersion);
  const sceneKey = `${mode}:${sessionId ?? ''}`;
  const sceneRef = useRef<{ key: string; scene: OfficeScene } | null>(null);
  if (!sceneRef.current || sceneRef.current.key !== sceneKey) {
    sceneRef.current = {
      key: sceneKey,
      scene: new OfficeScene(mode, sessionId ? { sessionId } : {}),
    };
  }
  const scene = sceneRef.current.scene;

  const [stageWidth, setStageWidth] = useState<number>(() => loadOfficeWidth());
  const [metrics, setMetrics] = useState<CanvasMetrics>(() =>
    crispCanvasMetrics(
      stageWidth,
      typeof window !== 'undefined' && window.devicePixelRatio > 0 ? window.devicePixelRatio : 1,
    ),
  );
  const [tooltip, setTooltip] = useState<CanvasTooltipState | null>(null);
  const [toast, setToast] = useState<{ speaker: string; text: string } | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const interactionRef = useRef<OfficeInteractionState>(createInteractionState());
  const startledKeyRef = useRef<string>('');
  const widthRef = useRef(stageWidth);
  widthRef.current = stageWidth;

  const shellRef = useRef<HTMLDivElement>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const ctxRef = useRef<CanvasRenderingContext2D | null>(null);
  const paletteRef = useRef<SpritePalette | null>(null);
  const rafRef = useRef<number | null>(null);
  const lastRef = useRef<number | null>(null);
  const elapsedRef = useRef(0);
  const bucketRef = useRef(-1);
  const dirtyRef = useRef(true);
  const reducedRef = useRef(false);
  const disposedRef = useRef(false);
  const resizeRef = useRef<() => void>(() => {});
  const startLoopRef = useRef<() => void>(() => {});

  const showToast = (speaker: string, text: string) => {
    setToast({ speaker, text });
    if (toastTimerRef.current !== null && typeof window !== 'undefined') {
      window.clearTimeout(toastTimerRef.current);
    }
    if (typeof window !== 'undefined') {
      toastTimerRef.current = window.setTimeout(() => {
        toastTimerRef.current = null;
        setToast(null);
      }, 3600);
    }
  };

  const drawRef = useRef<() => void>(() => {});
  drawRef.current = () => {
    const ctx = ctxRef.current;
    if (!ctx) return;
    const palette = paletteRef.current ?? resolvePalette();
    paletteRef.current = palette;
    drawOfficeFrame(
      ctx,
      scene,
      palette,
      mode,
      elapsedRef.current,
      mode === 'session' ? interactionRef.current : undefined,
    );
  };

  useEffect(() => {
    const canvas = canvasRef.current;
    let ctx: CanvasRenderingContext2D | null = null;
    if (canvas && typeof canvas.getContext === 'function') {
      try {
        ctx = canvas.getContext('2d');
      } catch {
        ctx = null;
      }
    }
    ctxRef.current = ctx;
    paletteRef.current = resolvePalette();
    disposedRef.current = false;
    bucketRef.current = -1;
    dirtyRef.current = true;

    const media =
      typeof window !== 'undefined' && typeof window.matchMedia === 'function'
        ? window.matchMedia('(prefers-reduced-motion: reduce)')
        : null;
    let prefersReduced = Boolean(media?.matches);
    reducedRef.current = prefersReduced;

    const stopLoop = () => {
      if (rafRef.current !== null) {
        if (typeof window !== 'undefined' && typeof window.cancelAnimationFrame === 'function') {
          window.cancelAnimationFrame(rafRef.current);
        }
        rafRef.current = null;
      }
    };

    const resize = () => {
      const el = canvasRef.current;
      const shell = shellRef.current;
      const host = shell?.parentElement ?? null;
      const available = host && host.clientWidth > 0 ? host.clientWidth : 0;
      const dpr =
        typeof window !== 'undefined' && window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
      const wanted = available > 0 ? Math.min(widthRef.current, available) : widthRef.current;
      const next = crispCanvasMetrics(wanted, dpr);
      setMetrics((prev) => (sameMetrics(prev, next) ? prev : next));
      if (el && (el.width !== next.width || el.height !== next.height)) {
        el.width = next.width;
        el.height = next.height;
      }
      const context = ctxRef.current;
      if (context) {
        if (typeof context.setTransform === 'function') {
          context.setTransform(next.scale, 0, 0, next.scale, 0, 0);
        }
        context.imageSmoothingEnabled = false;
      }
      dirtyRef.current = true;
    };
    resizeRef.current = resize;

    const tick = (now: number) => {
      rafRef.current = null;
      if (disposedRef.current || reducedRef.current || !ctxRef.current) return;
      if (typeof document !== 'undefined' && document.visibilityState !== 'visible') return;
      const last = lastRef.current ?? now;
      lastRef.current = now;
      const delta = Math.max(0, now - last);
      elapsedRef.current += delta;
      const changed = scene.step(delta);
      const interacting =
        mode === 'session' ? stepInteractionState(interactionRef.current, delta) : false;
      const present = scene.hasPresent();
      const bucket = Math.floor(elapsedRef.current / AMBIENT_FRAME_MS);
      if (changed || interacting || dirtyRef.current || (present && bucket !== bucketRef.current)) {
        dirtyRef.current = false;
        bucketRef.current = bucket;
        drawRef.current();
      }
      if (changed || interacting || present || dirtyRef.current) {
        rafRef.current = window.requestAnimationFrame(tick);
      }
    };

    const startLoop = () => {
      if (disposedRef.current || reducedRef.current || !ctxRef.current) return;
      if (rafRef.current !== null) return;
      if (typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') return;
      if (typeof document !== 'undefined' && document.visibilityState !== 'visible') return;
      lastRef.current = null;
      rafRef.current = window.requestAnimationFrame(tick);
    };
    startLoopRef.current = startLoop;

    const applyMotion = () => {
      reducedRef.current = prefersReduced;
      if (prefersReduced) {
        stopLoop();
        settleScene(scene);
        drawRef.current();
      } else {
        startLoop();
      }
    };

    const onMotionChange = (event?: { matches?: boolean }) => {
      prefersReduced =
        event && typeof event.matches === 'boolean' ? event.matches : Boolean(media?.matches);
      applyMotion();
    };

    const onVisibility = () => {
      if (typeof document !== 'undefined' && document.visibilityState !== 'visible') {
        stopLoop();
        return;
      }
      lastRef.current = null;
      if (!prefersReduced) startLoop();
    };

    const onResize = () => {
      resize();
      drawRef.current();
    };

    resize();
    window.addEventListener('resize', onResize);
    document.addEventListener('visibilitychange', onVisibility);
    if (media) {
      if (typeof media.addEventListener === 'function') {
        media.addEventListener('change', onMotionChange);
      } else if (typeof media.addListener === 'function') {
        media.addListener(onMotionChange);
      }
    }
    let dprQuery: MediaQueryList | null = null;
    const onDprChange = () => {
      onResize();
      watchDpr();
    };
    const unwatchDpr = () => {
      if (!dprQuery) return;
      if (typeof dprQuery.removeEventListener === 'function') {
        dprQuery.removeEventListener('change', onDprChange);
      } else if (typeof dprQuery.removeListener === 'function') {
        dprQuery.removeListener(onDprChange);
      }
      dprQuery = null;
    };
    const watchDpr = () => {
      unwatchDpr();
      if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
      const dpr = window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
      try {
        dprQuery = window.matchMedia(`(resolution: ${dpr}dppx)`);
      } catch {
        dprQuery = null;
        return;
      }
      if (typeof dprQuery.addEventListener === 'function') {
        dprQuery.addEventListener('change', onDprChange);
      } else if (typeof dprQuery.removeListener === 'function') {
        dprQuery.addListener(onDprChange);
      }
    };
    watchDpr();

    let observer: ResizeObserver | null = null;
    const observed = shellRef.current?.parentElement ?? wrapRef.current;
    if (typeof ResizeObserver === 'function' && observed) {
      observer = new ResizeObserver(onResize);
      observer.observe(observed);
    }

    if (prefersReduced || !ctxRef.current) {
      settleScene(scene);
      drawRef.current();
    } else {
      startLoop();
    }

    return () => {
      disposedRef.current = true;
      stopLoop();
      if (toastTimerRef.current !== null && typeof window !== 'undefined') {
        window.clearTimeout(toastTimerRef.current);
        toastTimerRef.current = null;
      }
      unwatchDpr();
      window.removeEventListener('resize', onResize);
      document.removeEventListener('visibilitychange', onVisibility);
      if (media) {
        if (typeof media.removeEventListener === 'function') {
          media.removeEventListener('change', onMotionChange);
        } else if (typeof media.removeListener === 'function') {
          media.removeListener(onMotionChange);
        }
      }
      observer?.disconnect();
    };
  }, [scene, themeVersion]);

  useEffect(() => {
    resizeRef.current();
    drawRef.current();
  }, [stageWidth, themeVersion]);

  useEffect(() => {
    if (mode === 'session') scene.setAgents(agents ?? []);
    else scene.setSessions(sessions ?? []);
    // Brief visitor entrance startle (!) once per session visit when live motion is active.
    if (
      mode === 'session' &&
      !reducedRef.current &&
      ctxRef.current &&
      startledKeyRef.current !== sceneKey
    ) {
      const ids = scene
        .getCharacters()
        .filter((c) => c.present)
        .map((c) => c.id);
      if (ids.length > 0) {
        startledKeyRef.current = sceneKey;
        triggerStartleWave(interactionRef.current, ids, false);
      }
    }
    dirtyRef.current = true;
    if (reducedRef.current || !ctxRef.current) settleScene(scene);
    drawRef.current();
    startLoopRef.current();
  }, [scene, sceneKey, mode, agents, sessions]);

  const toWorld = (e: { clientX: number; clientY: number }): { x: number; y: number } | null => {
    const canvas = canvasRef.current;
    if (!canvas) return null;
    const rect =
      typeof canvas.getBoundingClientRect === 'function' ? canvas.getBoundingClientRect() : null;
    const laidOut = Boolean(rect && rect.width > 0 && rect.height > 0);
    const width = laidOut ? rect!.width : worldWidth(canvas);
    const height = laidOut ? rect!.height : worldHeight(canvas);
    if (width <= 0 || height <= 0) return null;
    const left = laidOut ? rect!.left : 0;
    const top = laidOut ? rect!.top : 0;
    return {
      x: ((e.clientX - left) / width) * WORLD_W,
      y: ((e.clientY - top) / height) * WORLD_H,
    };
  };

  const sessionAt = (x: number, y: number): string | null => {
    if (mode !== 'shared') return null;
    const hit = scene.hitTestCharacter(x, y);
    const zones = scene.getZones();
    if (hit) {
      const zone = zones.find((z) => z.index === hit.zoneIndex);
      if (zone) return zone.sessionId;
    }
    const zone = scene.zoneAt(x, y);
    return zone ? zone.sessionId : null;
  };

  const onClick = (e: ReactMouseEvent<HTMLCanvasElement>) => {
    const point = toWorld(e);
    if (!point) return;

    if (mode === 'shared') {
      if (!onOpenSession) return;
      const session = sessionAt(point.x, point.y);
      if (session) onOpenSession(session);
      return;
    }

    // Session mode: click any agent to ping them, or click any office object to interact!
    const state = interactionRef.current;
    const hitChar = scene.hitTestCharacter(point.x, point.y, 11);
    if (hitChar) {
      const line = pingAgent(state, hitChar.agent);
      showToast(hitChar.agent.name, line);
      dirtyRef.current = true;
      drawRef.current();
      startLoopRef.current();
      return;
    }

    const obj = hitTestOfficeObject(point.x, point.y);
    if (!obj) return;
    if (obj.id === 'door') {
      const ids = scene
        .getCharacters()
        .filter((c) => c.present)
        .map((c) => c.id);
      triggerStartleWave(state, ids, true);
      showToast(obj.name, obj.toast);
    } else if (obj.id === 'window') {
      state.sky = nextSkyMode(state.sky);
      addObjectEffect(state, 'window', 800);
      showToast(obj.name, `Sky lighting: ${SKY_THEMES[state.sky].label}`);
    } else {
      addObjectEffect(state, obj.id, obj.id === 'server' ? 2800 : 2200);
      showToast(obj.name, obj.toast);
    }
    dirtyRef.current = true;
    drawRef.current();
    startLoopRef.current();
  };

  const onMouseMove = (e: ReactMouseEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const point = toWorld(e);
    if (!point) {
      canvas.style.cursor = '';
      return;
    }
    if (mode === 'shared') {
      canvas.style.cursor = onOpenSession && sessionAt(point.x, point.y) ? 'pointer' : '';
      return;
    }

    const stage = wrapRef.current;
    const stageRect =
      stage && typeof stage.getBoundingClientRect === 'function'
        ? stage.getBoundingClientRect()
        : null;
    const relX =
      stageRect && stageRect.width > 0
        ? Math.max(14, Math.min(86, ((e.clientX - stageRect.left) / stageRect.width) * 100))
        : 50;
    const relY =
      stageRect && stageRect.height > 0
        ? Math.max(18, Math.min(84, ((e.clientY - stageRect.top) / stageRect.height) * 100))
        : 30;

    const hitChar = scene.hitTestCharacter(point.x, point.y, 11);
    if (hitChar) {
      canvas.style.cursor = 'pointer';
      interactionRef.current.hover = { kind: 'agent', id: hitChar.id };
      setTooltip({ kind: 'agent', x: relX, y: relY, agent: hitChar.agent });
      dirtyRef.current = true;
      return;
    }

    const obj = hitTestOfficeObject(point.x, point.y);
    if (obj) {
      canvas.style.cursor = 'pointer';
      interactionRef.current.hover = { kind: 'object', id: obj.id };
      setTooltip({ kind: 'object', x: relX, y: relY, object: obj });
      dirtyRef.current = true;
      return;
    }

    canvas.style.cursor = '';
    if (interactionRef.current.hover !== null) {
      interactionRef.current.hover = null;
      setTooltip(null);
      dirtyRef.current = true;
    }
  };

  const onMouseLeave = () => {
    const canvas = canvasRef.current;
    if (canvas) canvas.style.cursor = '';
    if (interactionRef.current.hover !== null) {
      interactionRef.current.hover = null;
      setTooltip(null);
      dirtyRef.current = true;
    }
  };

  return (
    <div className="office-stage-shell" ref={shellRef}>
      <div
        className="office-stage"
        ref={wrapRef}
        style={{ width: `${metrics.cssWidth}px`, height: `${metrics.cssHeight}px` }}
      >
        <canvas
          ref={canvasRef}
          className="office-canvas"
          role="img"
          aria-label={label}
          data-office-mode={mode}
          onClick={onClick}
          onMouseMove={onMouseMove}
          onMouseLeave={onMouseLeave}
        />
        {mode === 'session' && tooltip && (
          <div
            className={`office-tooltip${tooltip.kind === 'object' ? ' is-compact' : ''}`}
            style={{ left: `${tooltip.x}%`, top: `${tooltip.y}%` }}
            role="status"
          >
            {tooltip.kind === 'agent' ? (
              <>
                <div className="office-tooltip-head">
                  <span className="office-tooltip-name">{tooltip.agent.name}</span>
                  <span className="office-tooltip-role">
                    {TOOLTIP_ROLE_LABEL[archetypeForAgent(tooltip.agent)]}
                  </span>
                </div>
                {tooltip.agent.purpose && (
                  <p className="office-tooltip-purpose">{tooltip.agent.purpose}</p>
                )}
                <div className="office-tooltip-meta">
                  <span>{agentActivityLabel(tooltip.agent)}</span>
                  <span className="office-tooltip-hint">Click to ping</span>
                </div>
              </>
            ) : (
              <>
                <div className="office-tooltip-head">
                  <span className="office-tooltip-name">{tooltip.object.name}</span>
                </div>
                <p className="office-tooltip-purpose">{tooltip.object.hint}</p>
              </>
            )}
          </div>
        )}
        {mode === 'session' && toast && (
          <div className="office-toast" role="status" aria-live="polite">
            <span className="office-toast-who">{toast.speaker}</span>
            <span className="office-toast-text">{toast.text}</span>
          </div>
        )}
      </div>
      <ResizeHandle
        side="left"
        label="Resize office"
        value={stageWidth}
        min={MIN_OFFICE_WIDTH}
        max={MAX_OFFICE_WIDTH}
        defaultValue={DEFAULT_OFFICE_WIDTH}
        onChange={(next) => setStageWidth(clampOfficeWidth(next))}
        onCommit={(final) => saveOfficeWidth(clampOfficeWidth(final))}
        onReset={() => {
          setStageWidth(DEFAULT_OFFICE_WIDTH);
          saveOfficeWidth(DEFAULT_OFFICE_WIDTH);
        }}
      />
    </div>
  );
}
