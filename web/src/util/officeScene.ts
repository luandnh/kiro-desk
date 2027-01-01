// Pure, deterministic office scene model. Works in logical world pixels (16:9) for both
// the single-session office and the shared multi-session office. No DOM, no timers, no
// Math.random: callers step it with deltaMs and scale the world themselves.

import type { OfficeAgent, OfficeSessionView } from '@kiro-desk/shared';
import {
  activityKindOf,
  poseForActivity,
  stationForActivity,
  type OfficePose,
  type OfficeStation,
} from './officeActivity.js';
import { hueForSeed, personaForAgent, SPRITE_H, type Persona } from './officeSprites.js';

/** Logical world size; Task 6's canvas scales this to its 16:9 box. */
export const WORLD_W = 320;
export const WORLD_H = 180;
/** Coarse walk grid: 32 x 18 tiles of 10 logical px cover the world exactly. */
export const TILE = 10;
export const GRID_W = WORLD_W / TILE;
export const GRID_H = WORLD_H / TILE;
/** Logical px per second while walking. */
export const WALK_SPEED = 44;
/** Largest deltaMs simulated in one step call; larger inputs are clamped. */
export const MAX_STEP_MS = 100;
/** Shared office: at most 12 zones in a 4 x 3 grid. */
export const MAX_SHARED_ZONES = 12;
export const ZONE_COLS = 4;
export const ZONE_ROWS = 3;
export const ZONE_W = WORLD_W / ZONE_COLS;
export const ZONE_H = WORLD_H / ZONE_ROWS;
/** How long a subagent pauses at the lead desk to hand off its result. */
export const DELIVER_MS = 450;

/** Integer device-pixel canvas geometry for a CSS box width and devicePixelRatio. */
export interface CanvasMetrics {
  /** Integer device pixels per logical world pixel. */
  scale: number;
  /** Backing-store size in device pixels (always an exact multiple of the world size). */
  width: number;
  height: number;
  /** CSS display size that maps every backing pixel to an integer device pixel. */
  cssWidth: number;
  cssHeight: number;
}

/**
 * Crisp pixel-art canvas metrics. The backing store is always WORLD_W*scale by
 * WORLD_H*scale for an integer scale, and the CSS box is sized so backing pixels land on
 * exact device pixels (scale per world pixel is integer, never fractional).
 */
export function crispCanvasMetrics(cssWidth: number, dpr = 1): CanvasMetrics {
  const safeDpr = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  const safeCss = Number.isFinite(cssWidth) && cssWidth > 0 ? cssWidth : WORLD_W;
  const scale = Math.max(1, Math.floor((safeCss * safeDpr) / WORLD_W + 1e-9));
  const width = WORLD_W * scale;
  const height = WORLD_H * scale;
  return { scale, width, height, cssWidth: width / safeDpr, cssHeight: height / safeDpr };
}

export type OfficeSceneMode = 'session' | 'shared';

export interface Point {
  x: number;
  y: number;
}

export interface SceneZone {
  index: number;
  sessionId: string;
  title?: string;
  hue: number;
  colorSeed: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

export type CharacterState =
  | 'toStation'
  | 'acting'
  | 'toQueue'
  | 'queued'
  | 'returning'
  | 'delivering'
  | 'leaving'
  | 'gone';

export interface SceneCharacter {
  /** Unique in the scene: agent id in session mode, `sessionId:agentId` in shared mode. */
  id: string;
  agent: OfficeAgent;
  persona: Persona;
  /** Feet-centre in logical world pixels. */
  x: number;
  y: number;
  facing: 'left' | 'right';
  pose: OfficePose;
  walking: boolean;
  zoneIndex: number;
  present: boolean;
  station: OfficeStation | null;
  state: CharacterState;
  targetX: number;
  targetY: number;
}

export interface SceneSummary {
  visibleSessions: number;
  totalSessions: number;
}

export interface SceneOptions {
  sessionId?: string;
  title?: string;
}

/**
 * Pick at most 12 sessions for the shared office: waiting first, then running, then the
 * rest; ties break by chatId. The visible list is sorted by chatId for stable placement.
 */
export function selectSharedSessions(sessions: OfficeSessionView[]): {
  visible: OfficeSessionView[];
  total: number;
} {
  const rank = (s: OfficeSessionView): number => (s.waitingFor ? 0 : s.running ? 1 : 2);
  const byChatId = (a: OfficeSessionView, b: OfficeSessionView): number =>
    a.chatId < b.chatId ? -1 : a.chatId > b.chatId ? 1 : 0;
  const ranked = [...sessions].sort((a, b) => rank(a) - rank(b) || byChatId(a, b));
  const visible = ranked.slice(0, MAX_SHARED_ZONES).sort(byChatId);
  return { visible, total: sessions.length };
}

/* ---------- Zone geometry and stations ---------- */

const STATION_SPOTS: Record<OfficeStation, { fx: number; fy: number }> = {
  // Entryway: right in front of the tall wooden office door.
  door: { fx: 0.05, fy: 0.273 },
  // Zone 1 — Work Zone (2x2 2.5D workstation cluster, shifted right clear of entry mat):
  lead: { fx: 0.233, fy: 0.364 },
  desk: { fx: 0.42, fy: 0.364 },
  workbench: { fx: 0.233, fy: 0.584 },
  failed: { fx: 0.42, fy: 0.584 },
  // Zone 2 — Brainstorm / Meeting Corner (right at wall whiteboard/Kanban + huddle table):
  whiteboard: { fx: 0.62, fy: 0.338 },
  planning: { fx: 0.727, fy: 0.338 },
  // Zone 3 — Tech & Storage Corner (top-right):
  cabinet: { fx: 0.873, fy: 0.377 },
  terminal: { fx: 0.96, fy: 0.377 },
  archive: { fx: 0.947, fy: 0.571 },
  // Zone 4 — Chill / Lounge (bottom-right: bookcase inside rug & plush sofa + coffee table):
  library: { fx: 0.613, fy: 0.883 },
  lounge: { fx: 0.827, fy: 0.922 },
};

function zoneUnit(zone: SceneZone): number {
  return Math.max(0.3, Math.min(1, zone.width / 160));
}

function interior(zone: SceneZone): { left: number; top: number; right: number; bottom: number } {
  const padX = Math.min(10, zone.width * 0.05);
  const padTop = Math.min(16, zone.height * 0.17);
  const padBottom = Math.min(10, zone.height * 0.07);
  return {
    left: zone.x + padX,
    top: zone.y + padTop,
    right: zone.x + zone.width - padX,
    bottom: zone.y + zone.height - padBottom,
  };
}

function clampPoint(zone: SceneZone, p: Point): Point {
  const minY = zone.height <= 70 ? zone.y + 24 : zone.y + 17;
  return {
    x: Math.min(zone.x + zone.width - 3, Math.max(zone.x + 3, p.x)),
    y: Math.min(zone.y + zone.height - 2, Math.max(minY, p.y)),
  };
}

/** Station position in world pixels; slot 0 is the station itself, later slots flank it. */
export function stationPoint(zone: SceneZone, station: OfficeStation, slot = 0): Point {
  const box = interior(zone);
  const spot = STATION_SPOTS[station];
  const base = {
    x: box.left + spot.fx * (box.right - box.left),
    y: box.top + spot.fy * (box.bottom - box.top),
  };
  if (slot <= 0) return clampPoint(zone, base);
  const spacing = 18 * zoneUnit(zone);
  const side = slot % 2 === 1 ? -1 : 1;
  const ring = Math.ceil(slot / 2);
  return clampPoint(zone, {
    x: base.x + side * ring * spacing,
    y: base.y + (ring % 2) * 6 * zoneUnit(zone),
  });
}

function queuePoint(zone: SceneZone, station: OfficeStation, index: number): Point {
  const base = stationPoint(zone, station, 0);
  const unit = zoneUnit(zone);
  const i = Math.max(0, Math.trunc(index));
  const side = i % 2 === 0 ? -1 : 1;
  const ring = Math.floor(i / 2);
  return clampPoint(zone, {
    x: base.x + side * (9 + ring * 8) * unit,
    y: base.y + (8 + (ring % 2) * 6) * unit,
  });
}

function leadDeliveryPoint(zone: SceneZone): Point {
  const lead = stationPoint(zone, 'lead', 0);
  const unit = zoneUnit(zone);
  return clampPoint(zone, { x: lead.x + 10 * unit, y: lead.y + 2 * unit });
}

/* ---------- Grid pathfinding ---------- */

function clampInt(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

const DIRECTIONS: readonly (readonly [number, number])[] = [
  [0, -1],
  [1, 0],
  [0, 1],
  [-1, 0],
];

function simplifyPath(from: Point, points: Point[]): Point[] {
  if (points.length <= 1) return points;
  const out: Point[] = [];
  let prev = from;
  for (let i = 0; i < points.length; i++) {
    const p = points[i]!;
    const next = points[i + 1];
    if (next) {
      const dx1 = Math.sign(Math.round((p.x - prev.x) * 100));
      const dy1 = Math.sign(Math.round((p.y - prev.y) * 100));
      const dx2 = Math.sign(Math.round((next.x - p.x) * 100));
      const dy2 = Math.sign(Math.round((next.y - p.y) * 100));
      if (dx1 === dx2 && dy1 === dy2) continue;
    }
    out.push(p);
    prev = p;
  }
  return out;
}

/** Soft step cost so session-mode agents follow open corridors around heavy furniture. */
function tileStepCost(zone: SceneZone, nx: number, ny: number): number {
  if (zone.width < WORLD_W) return 1;
  // Back wall band (y < 40)
  if (ny <= 3) return 8;
  // Pantry counter & mini-fridge footprint (bottom-left)
  if (ny >= 14 && nx <= 12) return 6;
  // Meeting corner huddle table footprint
  if (ny === 7 && nx >= 19 && nx <= 23) return 6;
  // Lounge bookcase body (neatly inside rug)
  if (ny >= 12 && ny <= 14 && nx >= 18 && nx <= 20) return 5;
  return 1;
}

/** A* over the walk grid clipped to the zone rectangle; returns waypoints ending at `to`. */
function findPath(zone: SceneZone, from: Point, to: Point): Point[] {
  const xMin = Math.max(0, Math.floor(zone.x / TILE));
  const yMin = Math.max(0, Math.floor(zone.y / TILE));
  const xMax = Math.min(GRID_W - 1, Math.floor((zone.x + zone.width - 0.001) / TILE));
  const yMax = Math.min(GRID_H - 1, Math.floor((zone.y + zone.height - 0.001) / TILE));
  const sx = clampInt(Math.floor(from.x / TILE), xMin, xMax);
  const sy = clampInt(Math.floor(from.y / TILE), yMin, yMax);
  const gx = clampInt(Math.floor(to.x / TILE), xMin, xMax);
  const gy = clampInt(Math.floor(to.y / TILE), yMin, yMax);

  if (sx === gx && sy === gy) {
    return Math.hypot(to.x - from.x, to.y - from.y) > 0.001 ? [to] : [];
  }

  const size = GRID_W * GRID_H;
  const gScore = new Float64Array(size).fill(Infinity);
  const fScore = new Float64Array(size).fill(Infinity);
  const parent = new Int32Array(size).fill(-1);
  const closed = new Uint8Array(size);
  const startIdx = sy * GRID_W + sx;
  const goalIdx = gy * GRID_W + gx;
  gScore[startIdx] = 0;
  fScore[startIdx] = Math.abs(gx - sx) + Math.abs(gy - sy);
  const open: number[] = [startIdx];

  while (open.length > 0) {
    let bestAt = 0;
    for (let i = 1; i < open.length; i++) {
      const a = open[i]!;
      const b = open[bestAt]!;
      const fa = fScore[a]!;
      const fb = fScore[b]!;
      if (fa < fb || (fa === fb && a < b)) bestAt = i;
    }
    const current = open.splice(bestAt, 1)[0]!;
    if (closed[current]) continue;
    closed[current] = 1;
    if (current === goalIdx) break;
    const cx = current % GRID_W;
    const cy = (current - cx) / GRID_W;
    for (const dir of DIRECTIONS) {
      const nx = cx + dir[0];
      const ny = cy + dir[1];
      if (nx < xMin || nx > xMax || ny < yMin || ny > yMax) continue;
      const ni = ny * GRID_W + nx;
      if (closed[ni]) continue;
      const tentative = gScore[current]! + tileStepCost(zone, nx, ny);
      if (tentative < gScore[ni]!) {
        gScore[ni] = tentative;
        fScore[ni] = tentative + Math.abs(gx - nx) + Math.abs(gy - ny);
        parent[ni] = current;
        open.push(ni);
      }
    }
  }

  const cells: number[] = [];
  let cur = goalIdx;
  while (cur !== -1 && cur !== startIdx) {
    cells.push(cur);
    cur = parent[cur]!;
  }
  cells.reverse();

  const points: Point[] = [];
  for (let i = 0; i < cells.length; i++) {
    const cell = cells[i]!;
    if (i === cells.length - 1) {
      points.push({ x: to.x, y: to.y });
    } else {
      const cx = cell % GRID_W;
      const cy = (cell - cx) / GRID_W;
      points.push({ x: cx * TILE + TILE / 2, y: cy * TILE + TILE / 2 });
    }
  }
  if (points.length === 0) {
    return Math.hypot(to.x - from.x, to.y - from.y) > 0.001 ? [to] : [];
  }
  return simplifyPath(from, points);
}

/* ---------- Characters and station bookkeeping ---------- */

interface Character extends SceneCharacter {
  activityPose: OfficePose;
  path: Point[];
  slotIndex: number;
  deliverTimer: number;
}

type WalkState = 'toStation' | 'toQueue' | 'returning' | 'leaving';

interface StationState {
  slots: (string | null)[];
  queue: string[];
}

function isTerminalStatus(status: OfficeAgent['status']): boolean {
  return status === 'completed' || status === 'failed' || status === 'stopped';
}

/**
 * The office scene. Session mode holds one full-world zone; shared mode lays out up to
 * twelve session zones in a 4 x 3 grid with stable slot assignment.
 */
export class OfficeScene {
  readonly mode: OfficeSceneMode;
  private zones: SceneZone[] = [];
  private characters: Character[] = [];
  private byId = new Map<string, Character>();
  private zoneChars = new Map<number, Set<string>>();
  private stations = new Map<number, Map<OfficeStation, StationState>>();
  private slotOfSession = new Map<string, number>();
  private visibleCount = 0;
  private totalCount = 0;

  constructor(mode: OfficeSceneMode, options: SceneOptions = {}) {
    this.mode = mode;
    const seed = options.sessionId ?? 'session';
    if (mode === 'session') {
      this.zones = [
        {
          index: 0,
          sessionId: seed,
          title: options.title,
          hue: hueForSeed(seed),
          colorSeed: seed,
          x: 0,
          y: 0,
          width: WORLD_W,
          height: WORLD_H,
        },
      ];
      this.visibleCount = 1;
      this.totalCount = 1;
    }
  }

  /** Session mode: one full-world zone holding this chat's agents. */
  setAgents(agents: OfficeAgent[], _now = 0): void {
    if (this.mode !== 'session') return;
    const zone = this.zones[0];
    if (!zone) return;
    this.syncZoneAgents(zone, agents);
  }

  /** Shared mode: apply the 12-zone cap, keep existing zones in place, sync each zone. */
  setSessions(sessions: OfficeSessionView[], _now = 0): void {
    if (this.mode !== 'shared') return;
    const { visible, total } = selectSharedSessions(sessions);
    this.visibleCount = visible.length;
    this.totalCount = total;

    const visibleIds = new Set(visible.map((s) => s.chatId));
    for (const [sessionId, slot] of [...this.slotOfSession]) {
      if (!visibleIds.has(sessionId)) {
        this.slotOfSession.delete(sessionId);
        this.removeZone(slot);
      }
    }

    const ordered = [...visible].sort((a, b) =>
      a.chatId < b.chatId ? -1 : a.chatId > b.chatId ? 1 : 0,
    );
    for (const session of ordered) {
      let slot = this.slotOfSession.get(session.chatId);
      if (slot === undefined) {
        slot = this.lowestFreeSlot();
        if (slot < 0) continue;
        this.slotOfSession.set(session.chatId, slot);
        this.zones.push(this.makeSharedZone(slot, session));
      } else {
        const zone = this.zoneByIndex(slot);
        if (zone) zone.title = session.title;
      }
    }
    this.zones.sort((a, b) => a.index - b.index);

    for (const session of ordered) {
      const slot = this.slotOfSession.get(session.chatId);
      if (slot === undefined) continue;
      const zone = this.zoneByIndex(slot);
      if (!zone) continue;
      zone.title = session.title;
      this.syncZoneAgents(zone, session.agents);
    }
  }

  /** Advance the simulation; returns true while anything moved or is animating. */
  step(deltaMs: number): boolean {
    if (!Number.isFinite(deltaMs) || deltaMs <= 0) return this.isAnimating();
    const dt = Math.min(deltaMs, MAX_STEP_MS);
    const remainingBudget = (WALK_SPEED * dt) / 1000;
    let changed = false;

    for (const ch of [...this.characters]) {
      if (ch.state === 'delivering') {
        ch.deliverTimer -= dt;
        changed = true;
        if (ch.deliverTimer <= 0) {
          ch.deliverTimer = 0;
          this.startLeaving(ch);
        }
        continue;
      }
      if (!ch.walking) continue;
      if (ch.path.length === 0) {
        ch.walking = false;
        this.onArrived(ch);
        changed = true;
        continue;
      }

      let budget = remainingBudget;
      let moved = false;
      while (budget > 1e-9 && ch.path.length > 0) {
        const next = ch.path[0]!;
        const dx = next.x - ch.x;
        const dy = next.y - ch.y;
        const dist = Math.hypot(dx, dy);
        if (dist <= budget + 1e-9) {
          ch.x = next.x;
          ch.y = next.y;
          if (Math.abs(dx) > 0.001) ch.facing = dx < 0 ? 'left' : 'right';
          budget -= dist;
          ch.path.shift();
          moved = true;
        } else {
          const k = budget / dist;
          ch.x += dx * k;
          ch.y += dy * k;
          if (Math.abs(dx) > 0.001) ch.facing = dx < 0 ? 'left' : 'right';
          budget = 0;
          moved = true;
        }
      }
      if (moved) changed = true;
      if (ch.path.length === 0 && ch.walking) {
        ch.walking = false;
        this.onArrived(ch);
        changed = true;
      }
    }

    return changed || this.isAnimating();
  }

  getCharacters(): SceneCharacter[] {
    return [...this.characters];
  }

  /** True while at least one character is on the floor. Cheap: no array copy. */
  hasPresent(): boolean {
    for (const ch of this.characters) if (ch.present) return true;
    return false;
  }

  getZones(): SceneZone[] {
    return [...this.zones];
  }

  getSummary(): SceneSummary {
    return { visibleSessions: this.visibleCount, totalSessions: this.totalCount };
  }

  /** Nearest present character whose sprite covers logical point (x, y), or null. */
  hitTestCharacter(x: number, y: number, radius = 10): SceneCharacter | null {
    let best: Character | null = null;
    let bestDist = Infinity;
    for (const ch of this.characters) {
      if (!ch.present) continue;
      if (Math.abs(x - ch.x) > radius) continue;
      if (y < ch.y - SPRITE_H || y > ch.y + 3) continue;
      const d = Math.hypot(x - ch.x, y - (ch.y - SPRITE_H / 2));
      if (d < bestDist) {
        bestDist = d;
        best = ch;
      }
    }
    return best;
  }

  /** Zone containing logical point (x, y), or null. */
  zoneAt(x: number, y: number): SceneZone | null {
    for (const zone of this.zones) {
      if (x >= zone.x && x <= zone.x + zone.width && y >= zone.y && y <= zone.y + zone.height) {
        return zone;
      }
    }
    return null;
  }

  /* ---------- Internals ---------- */

  private zoneByIndex(index: number): SceneZone | undefined {
    return this.zones.find((z) => z.index === index);
  }

  private makeSharedZone(slot: number, session: OfficeSessionView): SceneZone {
    return {
      index: slot,
      sessionId: session.chatId,
      title: session.title,
      hue: hueForSeed(session.chatId),
      colorSeed: session.chatId,
      x: (slot % ZONE_COLS) * ZONE_W,
      y: Math.floor(slot / ZONE_COLS) * ZONE_H,
      width: ZONE_W,
      height: ZONE_H,
    };
  }

  private lowestFreeSlot(): number {
    const used = new Set(this.slotOfSession.values());
    for (let i = 0; i < MAX_SHARED_ZONES; i++) {
      if (!used.has(i)) return i;
    }
    return -1;
  }

  private removeZone(slot: number): void {
    this.zones = this.zones.filter((z) => z.index !== slot);
    const ids = this.zoneChars.get(slot);
    if (ids) {
      for (const id of ids) {
        const ch = this.byId.get(id);
        if (ch) {
          const at = this.characters.indexOf(ch);
          if (at >= 0) this.characters.splice(at, 1);
        }
        this.byId.delete(id);
      }
      this.zoneChars.delete(slot);
    }
    this.stations.delete(slot);
  }

  private characterId(zone: SceneZone, agentId: string): string {
    return this.mode === 'session' ? agentId : `${zone.sessionId}:${agentId}`;
  }

  private syncZoneAgents(zone: SceneZone, agents: OfficeAgent[]): void {
    const zoneIndex = zone.index;
    const next = new Map<string, OfficeAgent>();
    for (const agent of agents) next.set(this.characterId(zone, agent.id), agent);

    const zoneIds = this.zoneChars.get(zoneIndex);
    if (zoneIds) {
      for (const id of [...zoneIds]) {
        const ch = this.byId.get(id);
        if (!ch) continue;
        const agent = next.get(id);
        if (!agent) {
          if (ch.state !== 'gone') this.startLeaving(ch);
          continue;
        }
        ch.agent = agent;
        if (
          ch.state === 'gone' ||
          ch.state === 'leaving' ||
          ch.state === 'returning' ||
          ch.state === 'delivering'
        ) {
          continue;
        }
        if (agent.role === 'subagent' && isTerminalStatus(agent.status)) {
          this.startReturning(ch);
          continue;
        }
        this.applyActivity(ch, agent);
      }
    }

    const fresh = agents.filter((a) => !this.byId.has(this.characterId(zone, a.id)));
    fresh.sort((a, b) => {
      if (a.role !== b.role) return a.role === 'main' ? -1 : 1;
      if (a.createdAt !== b.createdAt) return a.createdAt < b.createdAt ? -1 : 1;
      return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
    });
    for (const agent of fresh) this.spawnCharacter(zone, agent);
  }

  private spawnCharacter(zone: SceneZone, agent: OfficeAgent): void {
    const id = this.characterId(zone, agent.id);
    if (this.byId.has(id)) return;
    const kind = activityKindOf(agent);
    const station = stationForActivity(kind);
    const activityPose = poseForActivity(kind);
    const isMain = agent.role === 'main';
    const start = isMain
      ? stationPoint(zone, station, 0)
      : stationPoint(zone, 'door', 0);
    const midX = zone.x + zone.width / 2;
    const ch: Character = {
      id,
      agent,
      persona: personaForAgent(agent, zone.hue),
      x: start.x,
      y: start.y,
      facing: start.x <= midX ? 'right' : 'left',
      pose: activityPose,
      walking: false,
      zoneIndex: zone.index,
      present: true,
      station: null,
      state: 'acting',
      targetX: start.x,
      targetY: start.y,
      activityPose,
      path: [],
      slotIndex: -1,
      deliverTimer: 0,
    };
    this.characters.push(ch);
    this.byId.set(id, ch);
    let set = this.zoneChars.get(zone.index);
    if (!set) {
      set = new Set();
      this.zoneChars.set(zone.index, set);
    }
    set.add(id);

    if (agent.role === 'subagent' && isTerminalStatus(agent.status)) {
      this.startReturning(ch);
    } else {
      this.requestStation(ch, station);
    }
  }

  private applyActivity(ch: Character, agent: OfficeAgent): void {
    const kind = activityKindOf(agent);
    const station = stationForActivity(kind);
    const pose = poseForActivity(kind);
    ch.activityPose = pose;
    if (
      ch.station === station &&
      (ch.state === 'acting' ||
        ch.state === 'toStation' ||
        ch.state === 'queued' ||
        ch.state === 'toQueue')
    ) {
      if (ch.state === 'acting') ch.pose = pose;
      return;
    }
    if (ch.station !== null) this.releaseStation(ch);
    this.requestStation(ch, station);
  }

  private startReturning(ch: Character): void {
    if (ch.state === 'returning' || ch.state === 'delivering' || ch.state === 'leaving' || ch.state === 'gone') {
      return;
    }
    this.releaseStation(ch);
    const zone = this.zoneByIndex(ch.zoneIndex);
    if (!zone) return;
    this.routeTo(ch, 'returning', leadDeliveryPoint(zone));
  }

  private startLeaving(ch: Character): void {
    if (ch.state === 'leaving' || ch.state === 'gone') return;
    this.releaseStation(ch);
    const zone = this.zoneByIndex(ch.zoneIndex);
    if (!zone) return;
    this.routeTo(ch, 'leaving', stationPoint(zone, 'door', 0));
  }

  private routeTo(ch: Character, state: WalkState, point: Point): void {
    const zone = this.zoneByIndex(ch.zoneIndex);
    if (!zone) return;
    const target = clampPoint(zone, point);
    ch.targetX = target.x;
    ch.targetY = target.y;
    ch.state = state;
    ch.path = findPath(zone, { x: ch.x, y: ch.y }, target);
    if (ch.path.length === 0) {
      ch.walking = false;
      this.onArrived(ch);
    } else {
      ch.walking = true;
      ch.pose = 'walk';
    }
  }

  private onArrived(ch: Character): void {
    switch (ch.state) {
      case 'toStation':
        ch.state = 'acting';
        ch.walking = false;
        ch.pose = ch.activityPose;
        break;
      case 'toQueue':
        ch.state = 'queued';
        ch.walking = false;
        ch.pose = 'waiting';
        break;
      case 'returning':
        ch.state = 'delivering';
        ch.walking = false;
        ch.pose = 'delegating';
        ch.deliverTimer = DELIVER_MS;
        break;
      case 'leaving':
        ch.state = 'gone';
        ch.walking = false;
        ch.present = false;
        ch.pose = ch.activityPose;
        break;
      default:
        break;
    }
  }

  private isAnimating(): boolean {
    for (const ch of this.characters) {
      if (ch.walking) return true;
      if (ch.state === 'delivering') return true;
    }
    return false;
  }

  private activeInZone(zoneIndex: number): number {
    const ids = this.zoneChars.get(zoneIndex);
    if (!ids) return 0;
    let count = 0;
    for (const id of ids) {
      const ch = this.byId.get(id);
      if (ch && ch.present && ch.state !== 'gone' && ch.state !== 'leaving') count++;
    }
    return count;
  }

  private stationCapacity(zoneIndex: number, station: OfficeStation): number {
    if (station === 'desk' || station === 'lounge') {
      return Math.max(1, this.activeInZone(zoneIndex));
    }
    return 1;
  }

  private stationState(zoneIndex: number, station: OfficeStation): StationState {
    let byStation = this.stations.get(zoneIndex);
    if (!byStation) {
      byStation = new Map();
      this.stations.set(zoneIndex, byStation);
    }
    let st = byStation.get(station);
    if (!st) {
      st = { slots: [], queue: [] };
      byStation.set(station, st);
    }
    return st;
  }

  private findFreeSlot(st: StationState, capacity: number): number {
    while (st.slots.length < capacity) st.slots.push(null);
    for (let i = 0; i < capacity; i++) {
      if (st.slots[i] == null) return i;
    }
    return -1;
  }

  private requestStation(ch: Character, station: OfficeStation): void {
    const zone = this.zoneByIndex(ch.zoneIndex);
    if (!zone) return;
    ch.station = station;
    const st = this.stationState(ch.zoneIndex, station);
    const capacity = this.stationCapacity(ch.zoneIndex, station);
    const free = this.findFreeSlot(st, capacity);
    if (free >= 0) {
      st.slots[free] = ch.id;
      ch.slotIndex = free;
      this.routeTo(ch, 'toStation', stationPoint(zone, station, free));
      return;
    }
    ch.slotIndex = -1;
    if (!st.queue.includes(ch.id)) st.queue.push(ch.id);
    const qi = st.queue.indexOf(ch.id);
    this.routeTo(ch, 'toQueue', queuePoint(zone, station, qi));
  }

  private releaseStation(ch: Character): void {
    const station = ch.station;
    if (station === null) return;
    const zoneIndex = ch.zoneIndex;
    ch.station = null;
    const st = this.stationState(zoneIndex, station);
    if (ch.slotIndex >= 0 && st.slots[ch.slotIndex] === ch.id) {
      st.slots[ch.slotIndex] = null;
    } else {
      const qi = st.queue.indexOf(ch.id);
      if (qi >= 0) st.queue.splice(qi, 1);
    }
    ch.slotIndex = -1;
    this.promoteQueue(zoneIndex, station);
  }

  private promoteQueue(zoneIndex: number, station: OfficeStation): void {
    const zone = this.zoneByIndex(zoneIndex);
    if (!zone) return;
    const st = this.stationState(zoneIndex, station);
    const capacity = this.stationCapacity(zoneIndex, station);
    while (st.queue.length > 0) {
      const free = this.findFreeSlot(st, capacity);
      if (free < 0) break;
      const id = st.queue.shift()!;
      const ch = this.byId.get(id);
      if (!ch || ch.state === 'gone' || ch.state === 'leaving') continue;
      st.slots[free] = id;
      ch.slotIndex = free;
      ch.station = station;
      this.routeTo(ch, 'toStation', stationPoint(zone, station, free));
    }
    this.refreshQueue(zoneIndex, station);
  }

  private refreshQueue(zoneIndex: number, station: OfficeStation): void {
    const zone = this.zoneByIndex(zoneIndex);
    if (!zone) return;
    const st = this.stationState(zoneIndex, station);
    for (let i = 0; i < st.queue.length; i++) {
      const ch = this.byId.get(st.queue[i]!);
      if (!ch) continue;
      if (ch.state !== 'queued' && ch.state !== 'toQueue') continue;
      const p = queuePoint(zone, station, i);
      const same = Math.abs(ch.targetX - p.x) < 0.01 && Math.abs(ch.targetY - p.y) < 0.01;
      if (same) continue;
      this.routeTo(ch, 'toQueue', p);
    }
  }
}
