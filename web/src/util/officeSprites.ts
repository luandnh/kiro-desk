// Deterministic personas and the modular 16-bit Chibi RPG sprite model for office characters.
// Powered by the 12-layer pixel-agent modular engine (24x28 native body + 8px headgear headroom).
// No DOM, no assets, no Math.random, no hard-coded hex colours in this file: all palette tokens
// come from officeArt and pixelAgent/palette.

import type { OfficeAgent } from '@kiro-desk/shared';
import type { OfficePose } from './officeActivity.js';
import type { PersonaStyleColors } from './officeArt.js';
import {
  COMPOSITE_H,
  COMPOSITE_W,
  GRID_H,
  SPRITE_HEADROOM,
  composeModularPixels,
  generateAgentFromSeed,
  pixelsToSvgRects,
  visualHeightOf,
  type CanonicalPose,
  type ModularAgentConfig,
  type SvgPixelRect,
} from './pixelAgent/compositor.js';
import type {
  FaceAccessoryId,
  HeadgearId,
  HeldItemId,
  ModularState,
  OutfitStyleId,
} from './pixelAgent/layers.js';
import {
  HAIR_SWATCHES,
  OUTFIT_SWATCHES,
  SKIN_PALETTES,
  makeHueShiftedRamp,
} from './pixelAgent/palette.js';

export type Archetype = 'lead' | 'builder' | 'validator' | 'documenter' | 'member';
export type Accessory = 'antenna' | 'helmet' | 'glasses' | 'book' | 'tie' | 'none';

/** Theme colour roles a zone/team palette can be drawn from (resolved by resolveThemePalette). */
export type PersonaColor =
  | 'frost'
  | 'teal'
  | 'blue'
  | 'green'
  | 'yellow'
  | 'orange'
  | 'red'
  | 'purple'
  | 'n2'
  | 'n3'
  | 'n4'
  | 'n5'
  | 'n6';

export interface Persona {
  id: string;
  archetype: Archetype;
  /** 0..359 team hue; every member of a session/zone shares it, and it picks the outfit colour. */
  hue: number;
  /** True for the chat's main agent; gets the headphones and the lead desk. */
  isLead: boolean;
  accessory: Accessory;
  /** 0..7 hairstyle index from the modular hair catalog. */
  variant: number;
  seed: number;
  /** Full 12-layer modular pixel-agent configuration. */
  config: ModularAgentConfig;
}

export const SPRITE_W = COMPOSITE_W;
export const SPRITE_H = COMPOSITE_H;
export const SPRITE_BODY_H = GRID_H;
export { SPRITE_HEADROOM };
/** Frames per second for resting poses; walking swaps legs faster. */
export const CHARACTER_FPS = 2.5;
export const WALK_FPS = 8;

/** FNV-1a 32-bit hash: stable across runs and platforms. */
export function hashSeed(input: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}

/** A stable 0..359 hue for a session/zone seed (e.g. chatId). */
export function hueForSeed(seed: string): number {
  return hashSeed(seed) % 360;
}

function normalizeHue(hue: number): number {
  if (!Number.isFinite(hue)) return 0;
  const wrapped = Math.round(hue) % 360;
  return wrapped < 0 ? wrapped + 360 : wrapped;
}

const TEAM_COLORS: readonly PersonaColor[] = [
  'frost',
  'teal',
  'blue',
  'green',
  'yellow',
  'orange',
  'red',
  'purple',
];

/** The shared team colour for a session hue (0..359). Kept for zone data only. */
export function teamColorForHue(hue: number): PersonaColor {
  const h = normalizeHue(hue);
  return TEAM_COLORS[Math.floor(h / 45) % TEAM_COLORS.length]!;
}

function wordsOf(text: string): string[] {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, ' ')
    .trim()
    .split(' ')
    .filter(Boolean);
}

function hasStem(words: string[], stems: readonly string[]): boolean {
  return words.some((word) => stems.some((stem) => word.startsWith(stem)));
}

/** Archetype from role and the subagent's name/stageName, case-insensitive. */
export function archetypeForAgent(
  agent: Pick<OfficeAgent, 'role' | 'name' | 'stageName'>,
): Archetype {
  if (agent.role === 'main') return 'lead';
  const words = wordsOf(`${agent.name} ${agent.stageName ?? ''}`);
  if (hasStem(words, ['build', 'implement', 'engineer', 'coder', 'developer'])) return 'builder';
  if (hasStem(words, ['validat', 'review', 'qa', 'checker', 'check', 'verif'])) return 'validator';
  if (hasStem(words, ['document', 'docs', 'writer'])) return 'documenter';
  if (hasStem(words, ['lead', 'orchestrat', 'coordinator', 'manager'])) return 'lead';
  return 'member';
}

const MEMBER_ACCESSORIES: readonly Accessory[] = ['none', 'glasses', 'tie'];

function accessoryFor(archetype: Archetype, seed: number, isLead: boolean): Accessory {
  if (isLead) return 'antenna';
  switch (archetype) {
    case 'lead':
      return 'tie';
    case 'builder':
      return 'helmet';
    case 'validator':
      return 'glasses';
    case 'documenter':
      return 'book';
    default:
      return MEMBER_ACCESSORIES[seed % MEMBER_ACCESSORIES.length]!;
  }
}

/** Each archetype leans a step away from the team hue so a crew is not one solid colour. */
const ARCHETYPE_SHIRT_OFFSET: Record<Archetype, number> = {
  lead: 0,
  builder: 1,
  validator: 3,
  documenter: 5,
  member: 2,
};

/** Non-reserved pools for generic members so manual accessory overrides never collide. */
const MEMBER_HEADGEAR: readonly HeadgearId[] = [
  'none',
  'none',
  'straw-hat',
  'beanie',
  'cat-ears',
  'halo',
  'crown',
];
const MEMBER_FACE_ACC: readonly FaceAccessoryId[] = [
  'none',
  'none',
  'none',
  'round-glasses',
  'shades',
  'bandaid',
];
const MEMBER_HELD: readonly HeldItemId[] = ['none', 'none', 'coffee', 'wand', 'sprout'];
const MEMBER_OUTFITS: readonly OutfitStyleId[] = [
  'hoodie',
  'sweater',
  'jacket',
  'overalls',
  'labcoat',
  'robe',
];

function outfitColorFor(hue: number, archetype: Archetype): string {
  const idx =
    (Math.floor(normalizeHue(hue) / 45) + ARCHETYPE_SHIRT_OFFSET[archetype]) %
    OUTFIT_SWATCHES.length;
  return OUTFIT_SWATCHES[idx]!;
}

function buildModularConfig(
  seedInput: string,
  seed: number,
  archetype: Archetype,
  hue: number,
  isLead: boolean,
  accessory: Accessory,
): ModularAgentConfig {
  const base = generateAgentFromSeed(seedInput);
  const outfitColor = outfitColorFor(hue, archetype);

  // Ensure hair never shares the exact outfit colour.
  let hairColor = base.hairColor;
  if (hairColor.toLowerCase() === outfitColor.toLowerCase()) {
    const idx = HAIR_SWATCHES.findIndex((c) => c.toLowerCase() === hairColor.toLowerCase());
    hairColor = HAIR_SWATCHES[(Math.max(0, idx) + 1) % HAIR_SWATCHES.length]!;
  }

  let outfit: OutfitStyleId = base.outfit;
  let headgear: HeadgearId = 'none';
  let faceAcc: FaceAccessoryId = 'none';
  let heldItem: HeldItemId = 'none';

  if (isLead) {
    outfit = seed % 2 === 0 ? 'hoodie' : 'jacket';
    headgear = 'headphones';
  } else if (archetype === 'lead') {
    outfit = 'shirt';
    heldItem = 'badge';
    headgear = seed % 2 === 0 ? 'crown' : 'none';
  } else if (archetype === 'builder') {
    outfit = seed % 2 === 0 ? 'hoodie' : 'overalls';
    headgear = 'cap';
    heldItem = seed % 3 === 0 ? 'coffee' : 'none';
  } else if (archetype === 'validator') {
    outfit = seed % 2 === 0 ? 'labcoat' : 'sweater';
    faceAcc = seed % 2 === 0 ? 'glasses' : 'round-glasses';
  } else if (archetype === 'documenter') {
    outfit = 'sweater';
    heldItem = 'book';
    faceAcc = seed % 2 === 0 ? 'round-glasses' : 'none';
  } else {
    outfit = MEMBER_OUTFITS[(seed >>> 3) % MEMBER_OUTFITS.length]!;
    headgear = MEMBER_HEADGEAR[(seed >>> 6) % MEMBER_HEADGEAR.length]!;
    faceAcc = MEMBER_FACE_ACC[(seed >>> 9) % MEMBER_FACE_ACC.length]!;
    heldItem = MEMBER_HELD[(seed >>> 12) % MEMBER_HELD.length]!;
    if (accessory === 'glasses') faceAcc = 'glasses';
    if (accessory === 'tie') {
      outfit = 'shirt';
      heldItem = 'badge';
    }
  }

  return {
    ...base,
    hairColor,
    outfit,
    outfitColor,
    faceAcc,
    headgear,
    heldItem,
  };
}

/** Deterministic persona for an agent. Pass the zone hue so a session's team shares a colour. */
export function personaForAgent(
  agent: Pick<OfficeAgent, 'id' | 'role' | 'name' | 'stageName'>,
  zoneHue?: number,
): Persona {
  const seedInput = `${agent.id}|${agent.stageName ?? ''}|${agent.name}`;
  const seed = hashSeed(seedInput);
  const archetype = archetypeForAgent(agent);
  const isLead = agent.role === 'main';
  const hue = normalizeHue(zoneHue ?? hueForSeed(agent.id));
  const accessory = accessoryFor(archetype, seed, isLead);
  const config = buildModularConfig(seedInput, seed, archetype, hue, isLead, accessory);
  return {
    id: agent.id,
    archetype,
    hue,
    isLead,
    accessory,
    variant: seed % 8,
    seed,
    config,
  };
}

/** Resolve the effective modular config, honoring any explicit accessory overrides on Persona. */
export function resolvePersonaConfig(persona: Persona): ModularAgentConfig {
  const cfg = persona.config;
  switch (persona.accessory) {
    case 'antenna':
      return cfg.headgear === 'headphones' ? cfg : { ...cfg, headgear: 'headphones' };
    case 'helmet':
      return cfg.headgear === 'cap' ? cfg : { ...cfg, headgear: 'cap' };
    case 'glasses':
      return cfg.faceAcc === 'glasses' || cfg.faceAcc === 'round-glasses'
        ? cfg
        : { ...cfg, faceAcc: 'glasses' };
    case 'book':
      return cfg.heldItem === 'book' ? cfg : { ...cfg, heldItem: 'book' };
    case 'tie':
      return cfg.outfit === 'shirt' && cfg.heldItem === 'badge'
        ? cfg
        : { ...cfg, outfit: 'shirt', heldItem: 'badge' };
    case 'none':
    default: {
      const stripHeadgear = cfg.headgear === 'headphones' || cfg.headgear === 'cap';
      const stripFaceAcc = cfg.faceAcc === 'glasses';
      const stripHeld = cfg.heldItem === 'book' || cfg.heldItem === 'badge';
      const stripOutfit = cfg.outfit === 'shirt';
      if (!stripHeadgear && !stripFaceAcc && !stripHeld && !stripOutfit) return cfg;
      return {
        ...cfg,
        headgear: stripHeadgear ? 'none' : cfg.headgear,
        faceAcc: stripFaceAcc ? 'none' : cfg.faceAcc,
        heldItem: stripHeld ? 'none' : cfg.heldItem,
        outfit: stripOutfit ? 'sweater' : cfg.outfit,
      };
    }
  }
}

/** Visual height above feet in native pixels (for snug speech bubble & Zzz placement). */
export function characterVisualHeight(persona: Persona): number {
  return visualHeightOf(resolvePersonaConfig(persona));
}

/** The concrete colours a persona wears, derived from its 16-bit hue-shifted ramps. */
export function characterColors(persona: Persona): PersonaStyleColors {
  const cfg = resolvePersonaConfig(persona);
  const skin = SKIN_PALETTES[cfg.skin] ?? SKIN_PALETTES.warm;
  const hair = makeHueShiftedRamp(cfg.hairColor);
  const shirt = makeHueShiftedRamp(cfg.outfitColor);
  const pants = makeHueShiftedRamp(cfg.pantsColor);
  return {
    skin: skin.m,
    skinShade: skin.d,
    neck: skin.d,
    hair: hair.m,
    hairShade: hair.d,
    hairHi: hair.h,
    shirt: shirt.m,
    shirtShade: shirt.d,
    hem: shirt.o,
    pants: pants.m,
    pantsShade: pants.d,
  };
}

/* ---------- Theme palette (bubbles, nameplates, live accents) ---------- */

export interface SpritePalette {
  body: string;
  head: string;
  shade: string;
  ink: string;
  cut: string;
  live: string;
  liveDeep: string;
  error: string;
  warn: string;
  ok: string;
  colors: Record<PersonaColor, string>;
  backdrop: string;
  surface: string;
  raised: string;
  line: string;
  faint: string;
  text: string;
  muted: string;
}

const TOKEN_CHAINS: Record<PersonaColor, readonly string[]> = {
  frost: ['--frost', '--frost-deep', '--frost-blue'],
  teal: ['--frost-teal', '--frost'],
  blue: ['--frost-blue', '--frost'],
  green: ['--aurora-green', '--frost-teal'],
  yellow: ['--aurora-yellow', '--aurora-orange'],
  orange: ['--aurora-orange', '--aurora-yellow'],
  red: ['--aurora-red', '--aurora-orange'],
  purple: ['--aurora-purple', '--frost'],
  n2: ['--n2', '--n3', '--n1'],
  n3: ['--n3', '--n4', '--n2'],
  n4: ['--n4', '--n5', '--n3'],
  n5: ['--n5', '--n6', '--n4'],
  n6: ['--n6', '--n5'],
};

/**
 * Read theme.css custom properties through `getVar` (e.g. getComputedStyle) into the
 * accent/UI palette. Missing or empty tokens fall through to the next token in the chain,
 * then to a CSS system colour, so a half-loaded theme never throws or paints nothing.
 */
export function resolveThemePalette(getVar: (name: string) => string): SpritePalette {
  const read = (name: string): string => {
    try {
      const value = getVar(name);
      return typeof value === 'string' ? value.trim() : '';
    } catch {
      return '';
    }
  };
  const pick = (names: readonly string[], fallback: string): string => {
    for (const name of names) {
      const value = read(name);
      if (value) return value;
    }
    return fallback;
  };

  const colors = {} as Record<PersonaColor, string>;
  for (const key of Object.keys(TOKEN_CHAINS) as PersonaColor[]) {
    colors[key] = pick(TOKEN_CHAINS[key], 'CanvasText');
  }
  return {
    body: pick(['--n4'], 'CanvasText'),
    head: pick(['--n5', '--n6'], 'CanvasText'),
    shade: pick(['--n2', '--n3'], 'CanvasText'),
    ink: pick(['--n6', '--n5'], 'CanvasText'),
    cut: pick(['--n0', '--n-abyss'], 'Canvas'),
    live: pick(['--frost', '--frost-deep'], 'CanvasText'),
    liveDeep: pick(['--frost-deep', '--frost'], 'CanvasText'),
    error: pick(['--aurora-red', '--aurora-orange'], 'CanvasText'),
    warn: pick(['--aurora-orange', '--aurora-yellow'], 'CanvasText'),
    ok: pick(['--aurora-green', '--frost-teal'], 'CanvasText'),
    colors,
    backdrop: pick(['--n-abyss', '--n0'], 'Canvas'),
    surface: pick(['--n0', '--n1'], 'Canvas'),
    raised: pick(['--n1', '--n2'], 'Canvas'),
    line: pick(['--n2', '--n3'], 'Canvas'),
    faint: pick(['--n3', '--n2'], 'Canvas'),
    text: pick(['--n5', '--n6'], 'CanvasText'),
    muted: pick(['--n4', '--n3'], 'CanvasText'),
  };
}

/* ---------- Pose -> Modular Animation mapping ---------- */

interface PoseSpec {
  fps: number;
  state: ModularState;
  frames: readonly CanonicalPose[];
  heldOverride?: HeldItemId;
}

const IDLE_SPEC: PoseSpec = {
  fps: CHARACTER_FPS,
  state: 'idle',
  frames: ['idle_0', 'idle_1', 'idle_0', 'idle_blink'],
};

const WORK_SPEC: PoseSpec = {
  fps: 6,
  state: 'working',
  frames: ['work_0', 'work_1'],
};

const THINK_SPEC: PoseSpec = {
  fps: 2.5,
  state: 'thinking',
  frames: ['idle_0', 'idle_1', 'idle_0', 'idle_blink'],
};

const READ_SPEC: PoseSpec = {
  fps: 2.5,
  state: 'thinking',
  frames: ['idle_0', 'idle_1', 'idle_0', 'idle_blink'],
  heldOverride: 'book',
};

const POSE_SPEC: Record<OfficePose, PoseSpec> = {
  idle: IDLE_SPEC,
  walk: {
    fps: WALK_FPS,
    state: 'walk-right',
    frames: ['walk_right_0', 'walk_right_1', 'walk_right_2', 'walk_right_1'],
  },
  typing: WORK_SPEC,
  editing: { ...WORK_SPEC, fps: 7 },
  running: { ...WORK_SPEC, fps: 8 },
  compacting: { ...WORK_SPEC, fps: 4 },
  reading: READ_SPEC,
  browsing: THINK_SPEC,
  searching: { fps: 5, state: 'working', frames: ['work_0', 'work_1', 'idle_0', 'idle_1'] },
  fetching: { ...WORK_SPEC, fps: 5 },
  thinking: THINK_SPEC,
  planning: THINK_SPEC,
  delegating: {
    fps: 6,
    state: 'celebrate',
    frames: ['react_0', 'react_1', 'react_0', 'idle_0'],
  },
  waiting: {
    fps: 3,
    state: 'alert',
    frames: ['react_0', 'react_1'],
  },
  sleeping: {
    fps: 2,
    state: 'sleeping',
    frames: ['idle_blink', 'idle_1', 'idle_blink'],
  },
  error: {
    fps: 8,
    state: 'error',
    frames: ['react_0', 'react_0', 'idle_0'],
  },
};

function poseSpecFor(pose: OfficePose): PoseSpec {
  return POSE_SPEC[pose] ?? IDLE_SPEC;
}

export interface SpritePixel {
  x: number;
  y: number;
  color: string;
}

/** The composed pixel list for a persona in a pose, frame and facing, in draw order. */
export function characterPixels(
  persona: Persona,
  pose: OfficePose,
  frame = 0,
  facing: 'left' | 'right' = 'right',
): SpritePixel[] {
  const spec = poseSpecFor(pose);
  const count = spec.frames.length;
  const rawFrame = Number.isFinite(frame) ? Math.abs(Math.trunc(frame)) : 0;
  const idx = rawFrame % count;
  let poseName = spec.frames[idx] ?? 'idle_0';
  let state = spec.state;

  if (pose === 'walk' && facing === 'left') {
    poseName = poseName.replace('walk_right_', 'walk_left_') as CanonicalPose;
    state = 'walk-left';
  }

  let cfg = resolvePersonaConfig(persona);
  if (spec.heldOverride && cfg.heldItem === 'none') {
    cfg = { ...cfg, heldItem: spec.heldOverride };
  }

  return composeModularPixels(cfg, poseName, state, rawFrame, { facing });
}

/** Merged horizontal SVG rects for rendering a crisp miniature pixel avatar in lists/cards. */
export function characterSvgRects(
  persona: Persona,
  pose: OfficePose = 'idle',
  frame = 0,
  facing: 'left' | 'right' = 'right',
): SvgPixelRect[] {
  return pixelsToSvgRects(characterPixels(persona, pose, frame, facing));
}

/** A CanvasRenderingContext2D-like sink: fillRect plus a writable fillStyle. */
export interface PixelContext {
  fillStyle: unknown;
  fillRect(x: number, y: number, w: number, h: number): void;
}

export interface DrawCharacterOptions {
  /** Feet-centre position in logical world pixels. */
  x: number;
  y: number;
  scale: number;
  persona: Persona;
  pose: OfficePose;
  frame?: number;
  facing?: 'left' | 'right';
}

/** Draw a character with integer pixels, anchored at its feet centre (x, y). */
export function drawCharacter(
  ctx: PixelContext,
  opts: DrawCharacterOptions,
  _palette?: SpritePalette,
): void {
  const rawScale = Number.isFinite(opts.scale) && opts.scale > 0 ? opts.scale : 1;
  const scale = Math.max(1, Math.round(rawScale));
  const originX = Math.round(opts.x - (SPRITE_W / 2) * scale);
  const originY = Math.round(opts.y - SPRITE_H * scale);
  const pixels = characterPixels(opts.persona, opts.pose, opts.frame ?? 0, opts.facing ?? 'right');
  for (const p of pixels) {
    ctx.fillStyle = p.color;
    ctx.fillRect(originX + p.x * scale, originY + p.y * scale, scale, scale);
  }
}

/** Deterministic animation frame index for a pose at an elapsed time in milliseconds. */
export function animationFrame(pose: OfficePose, elapsedMs: number): number {
  if (!Number.isFinite(elapsedMs) || elapsedMs <= 0) return 0;
  const spec = poseSpecFor(pose);
  const count = spec.frames.length;
  const frame = Math.floor((elapsedMs / 1000) * spec.fps);
  return ((frame % count) + count) % count;
}
