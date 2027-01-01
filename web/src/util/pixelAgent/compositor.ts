// Modular 12-Layer Pixel Agent Compositor (24x28 native body + 8px headgear headroom = 24x36).
// Pure, DOM-free and deterministic: outputs integer SpritePixel arrays and run-length SVG rects
// for both the Canvas 2D office floor and crisp miniature SVG avatars in the agent lists.

import {
  HAIR_SWATCHES,
  OUTFIT_SWATCHES,
  PANTS_SWATCHES,
  SHOES_SWATCHES,
  SKIN_PALETTES,
  SKIN_TONE_IDS,
  makeHueShiftedRamp,
  seededRandom,
  type SkinToneId,
} from './palette.js';
import {
  BODY_SKIN_POSES,
  EYE_STYLES,
  HAIR_LAYERS,
  HAIR_STYLES,
  HEAD_FRONT,
  HEAD_SIDE,
  LEGS_POSES,
  OUTFIT_DETAILS,
  OUTFIT_STYLES,
  emitFaceAccessory,
  emitFaceLayer,
  emitHeadgear,
  emitHeldItem,
  emitWorkingProp,
  getOutfitBaseMap,
  type BodyPoseKey,
  type EyeStyleId,
  type FaceAccessoryId,
  type HairStyleId,
  type HeadgearId,
  type HeldItemId,
  type LayerPixelSink,
  type LegsPoseKey,
  type ModularState,
  type OutfitStyleId,
  type PixelGrid,
} from './layers.js';

export const GRID_W = 24;
export const GRID_H = 28;
export const SPRITE_HEADROOM = 8;
export const COMPOSITE_W = GRID_W;
export const COMPOSITE_H = GRID_H + SPRITE_HEADROOM; // 24x36

export type CanonicalPose =
  | 'idle_0'
  | 'idle_1'
  | 'idle_blink'
  | 'walk_right_0'
  | 'walk_right_1'
  | 'walk_right_2'
  | 'walk_left_0'
  | 'walk_left_1'
  | 'walk_left_2'
  | 'work_0'
  | 'work_1'
  | 'react_0'
  | 'react_1';

export interface ModularAgentConfig {
  skin: SkinToneId;
  hair: HairStyleId;
  hairColor: string;
  eyes: EyeStyleId;
  irisColor: string;
  outfit: OutfitStyleId;
  outfitColor: string;
  pantsColor: string;
  shoesColor: string;
  faceAcc: FaceAccessoryId;
  headgear: HeadgearId;
  heldItem: HeldItemId;
}

export interface PresetCharacter {
  readonly id: string;
  readonly name: string;
  readonly role: string;
  readonly config: ModularAgentConfig;
}

export interface ModularPixel {
  x: number;
  y: number;
  color: string;
}

export interface SvgPixelRect {
  x: number;
  y: number;
  w: number;
  h: number;
  color: string;
}

export const DEFAULT_MODULAR_CONFIG: ModularAgentConfig = {
  skin: 'warm',
  hair: 'messy',
  hairColor: '#563422',
  eyes: 'classic',
  irisColor: '#4a2e23',
  outfit: 'hoodie',
  outfitColor: '#dc3f3c',
  pantsColor: '#383c48',
  shoesColor: '#7a4b2a',
  faceAcc: 'none',
  headgear: 'headphones',
  heldItem: 'none',
};

export const PRESET_CHARACTERS: Record<string, PresetCharacter> = {
  'dev-headphones': {
    id: 'dev-headphones',
    name: 'Alex (Dev)',
    role: 'Full-Stack Engineer',
    config: {
      skin: 'warm',
      hair: 'messy',
      hairColor: '#563422',
      eyes: 'classic',
      irisColor: '#4a2e23',
      outfit: 'hoodie',
      outfitColor: '#dc3f3c',
      pantsColor: '#383c48',
      shoesColor: '#7a4b2a',
      faceAcc: 'none',
      headgear: 'headphones',
      heldItem: 'none',
    },
  },
  'coder-green': {
    id: 'coder-green',
    name: 'Minh (Ops)',
    role: 'Systems Architect',
    config: {
      skin: 'fair',
      hair: 'neat',
      hairColor: '#2d313d',
      eyes: 'classic',
      irisColor: '#2b3347',
      outfit: 'sweater',
      outfitColor: '#389b58',
      pantsColor: '#383c48',
      shoesColor: '#7a4b2a',
      faceAcc: 'none',
      headgear: 'none',
      heldItem: 'none',
    },
  },
  'scholar-glasses': {
    id: 'scholar-glasses',
    name: 'Linh (Research)',
    role: 'Knowledge Analyst',
    config: {
      skin: 'fair',
      hair: 'messy',
      hairColor: '#723e24',
      eyes: 'classic',
      irisColor: '#4a2e23',
      outfit: 'sweater',
      outfitColor: '#7850c4',
      pantsColor: '#383c48',
      shoesColor: '#7a4b2a',
      faceAcc: 'glasses',
      headgear: 'none',
      heldItem: 'book',
    },
  },
  'explorer-hat': {
    id: 'explorer-hat',
    name: 'Kai (Scout)',
    role: 'Web Explorer',
    config: {
      skin: 'warm',
      hair: 'neat',
      hairColor: '#262b36',
      eyes: 'classic',
      irisColor: '#262b36',
      outfit: 'sweater',
      outfitColor: '#278fa3',
      pantsColor: '#383c48',
      shoesColor: '#7a4b2a',
      faceAcc: 'none',
      headgear: 'straw-hat',
      heldItem: 'none',
    },
  },
  'lead-silver': {
    id: 'lead-silver',
    name: 'Nova (Lead)',
    role: 'Orchestrator',
    config: {
      skin: 'tan',
      hair: 'long',
      hairColor: '#e2e6ee',
      eyes: 'sparkle',
      irisColor: '#5c3724',
      outfit: 'sweater',
      outfitColor: '#dfa42e',
      pantsColor: '#383c48',
      shoesColor: '#7a4b2a',
      faceAcc: 'none',
      headgear: 'none',
      heldItem: 'badge',
    },
  },
  'chill-pink': {
    id: 'chill-pink',
    name: 'Mika (Design)',
    role: 'UI / UX Designer',
    config: {
      skin: 'fair',
      hair: 'parted',
      hairColor: '#593626',
      eyes: 'calm',
      irisColor: '#4a2e23',
      outfit: 'jacket',
      outfitColor: '#d4578a',
      pantsColor: '#383c48',
      shoesColor: '#7a4b2a',
      faceAcc: 'none',
      headgear: 'none',
      heldItem: 'none',
    },
  },
  'cyber-mage': {
    id: 'cyber-mage',
    name: 'Rune (AI)',
    role: 'Prompt Wizard',
    config: {
      skin: 'porcelain',
      hair: 'spiky',
      hairColor: '#8b5cf6',
      eyes: 'sparkle',
      irisColor: '#6d28d9',
      outfit: 'robe',
      outfitColor: '#4f63e7',
      pantsColor: '#1e2430',
      shoesColor: '#4b3d35',
      faceAcc: 'round-glasses',
      headgear: 'halo',
      heldItem: 'wand',
    },
  },
  'lab-scientist': {
    id: 'lab-scientist',
    name: 'Dr. Ada',
    role: 'Eval Scientist',
    config: {
      skin: 'bronze',
      hair: 'curly',
      hairColor: '#2b2e3b',
      eyes: 'focused',
      irisColor: '#3b251c',
      outfit: 'labcoat',
      outfitColor: '#278fa3',
      pantsColor: '#2b3d59',
      shoesColor: '#4b3d35',
      faceAcc: 'glasses',
      headgear: 'none',
      heldItem: 'coffee',
    },
  },
};

export const CANONICAL_POSES: readonly CanonicalPose[] = [
  'idle_0',
  'idle_1',
  'idle_blink',
  'walk_right_0',
  'walk_right_1',
  'walk_right_2',
  'walk_left_0',
  'walk_left_1',
  'walk_left_2',
  'work_0',
  'work_1',
  'react_0',
  'react_1',
];

export const STATE_ANIMATIONS: Record<
  ModularState,
  { readonly frames: readonly CanonicalPose[]; readonly fps: number }
> = {
  idle:         { frames: ['idle_0', 'idle_0', 'idle_0', 'idle_1', 'idle_1', 'idle_0', 'idle_blink', 'idle_0'], fps: 5 },
  'walk-right': { frames: ['walk_right_0', 'walk_right_1', 'walk_right_2', 'walk_right_1'], fps: 8 },
  'walk-left':  { frames: ['walk_left_0', 'walk_left_1', 'walk_left_2', 'walk_left_1'], fps: 8 },
  working:      { frames: ['work_0', 'work_1'], fps: 7 },
  thinking:     { frames: ['idle_0', 'idle_1', 'idle_0', 'idle_1'], fps: 3 },
  celebrate:    { frames: ['react_0', 'react_1', 'react_0', 'idle_0'], fps: 7 },
  alert:        { frames: ['react_0', 'react_1'], fps: 8 },
  error:        { frames: ['react_0', 'react_0', 'idle_0'], fps: 8 },
  sleeping:     { frames: ['idle_blink', 'idle_blink', 'idle_1'], fps: 2 },
};

const HEADGEAR_POOL: readonly HeadgearId[] = [
  'none',
  'none',
  'headphones',
  'straw-hat',
  'cap',
  'beanie',
  'crown',
  'halo',
  'cat-ears',
];

const FACE_ACC_POOL: readonly FaceAccessoryId[] = [
  'none',
  'none',
  'none',
  'glasses',
  'round-glasses',
  'shades',
  'bandaid',
];

const HELD_POOL: readonly HeldItemId[] = [
  'none',
  'none',
  'book',
  'badge',
  'coffee',
  'wand',
  'sprout',
];

/** Deterministically generate a harmonized modular agent config from any seed string. */
export function generateAgentFromSeed(seedStr: string): ModularAgentConfig {
  const rand = seededRandom(seedStr);
  const pick = <T,>(arr: readonly T[]): T => arr[Math.floor(rand() * arr.length)]!;
  return {
    skin: pick(SKIN_TONE_IDS),
    hair: pick(HAIR_STYLES).id,
    hairColor: pick(HAIR_SWATCHES),
    eyes: pick(EYE_STYLES).id,
    irisColor: '#3b251c',
    outfit: pick(OUTFIT_STYLES).id,
    outfitColor: pick(OUTFIT_SWATCHES),
    pantsColor: pick(PANTS_SWATCHES),
    shoesColor: pick(SHOES_SWATCHES),
    faceAcc: pick(FACE_ACC_POOL),
    headgear: pick(HEADGEAR_POOL),
    heldItem: pick(HELD_POOL),
  };
}

/** Visual crown height in native pixels above feet, so speech bubbles sit snugly above hats/halos. */
export function visualHeightOf(config: ModularAgentConfig): number {
  if (config.headgear === 'halo') return GRID_H + 6;
  if (config.headgear === 'crown' || config.heldItem === 'sprout') return GRID_H + 4;
  if (
    config.headgear === 'straw-hat' ||
    config.headgear === 'beanie' ||
    config.headgear === 'cat-ears'
  ) {
    return GRID_H + 2;
  }
  if (
    config.headgear === 'headphones' ||
    config.headgear === 'cap' ||
    config.hair === 'spiky' ||
    config.hair === 'curly'
  ) {
    return GRID_H + 1;
  }
  return GRID_H;
}

export interface ComposeOptions {
  facing?: 'left' | 'right';
  showWorkingProp?: boolean;
}

/**
 * Assemble the 12-layer chibi sprite onto a crisp integer pixel list inside [0, 24) x [0, 36).
 * Feet bottom row sits at y = COMPOSITE_H - 1 (35).
 */
export function composeModularPixels(
  rawConfig: Partial<ModularAgentConfig>,
  poseName: CanonicalPose = 'idle_0',
  state: ModularState = 'idle',
  tick = 0,
  options: ComposeOptions = {},
): ModularPixel[] {
  const cfg: ModularAgentConfig = { ...DEFAULT_MODULAR_CONFIG, ...rawConfig };
  const skin = SKIN_PALETTES[cfg.skin] ?? SKIN_PALETTES.warm;
  const hairRamp = makeHueShiftedRamp(cfg.hairColor);
  const outfitRamp = makeHueShiftedRamp(cfg.outfitColor);
  const pantsRamp = makeHueShiftedRamp(cfg.pantsColor);
  const shoesRamp = makeHueShiftedRamp(cfg.shoesColor);

  const isLeftPose = poseName.startsWith('walk_left');
  const isRightPose = poseName.startsWith('walk_right');
  const isSide = isLeftPose || isRightPose;
  const isReact = poseName.startsWith('react');
  const isBlink = poseName === 'idle_blink';
  const mirrorX = isLeftPose || (!isRightPose && options.facing === 'left');

  let poseKey: BodyPoseKey = 'front';
  let legsKey: LegsPoseKey = 'front';
  if (isSide) {
    if (poseName.endsWith('_0')) {
      poseKey = 'walk-a';
      legsKey = 'walk-a';
    } else if (poseName.endsWith('_1')) {
      poseKey = 'walk-pass';
      legsKey = 'walk-pass';
    } else {
      poseKey = 'walk-b';
      legsKey = 'walk-b';
    }
  } else if (poseName === 'work_0') {
    poseKey = 'work-a';
  } else if (poseName === 'work_1') {
    poseKey = 'work-b';
  } else if (isReact) {
    poseKey = 'react';
    legsKey = 'react';
  }

  let wholeDy = 0;
  let headDy = 0;
  let torsoDy = 0;
  if (poseName === 'idle_1' || poseName === 'work_1') {
    headDy = 1;
    torsoDy = 1;
  } else if (poseKey === 'walk-pass') {
    wholeDy = -1;
  } else if (poseName === 'react_1') {
    wholeDy = -2;
  }

  const shakeX = state === 'error' ? (tick % 2 === 0 ? -1 : 1) : 0;
  const oy = SPRITE_HEADROOM + wholeDy;

  const pixels = new Map<number, ModularPixel>();

  const put = (lx: number, ly: number, color: string) => {
    const x = (mirrorX ? GRID_W - 1 - lx : lx) + shakeX;
    const y = ly + oy;
    if (x < 0 || x >= COMPOSITE_W || y < 0 || y >= COMPOSITE_H) return;
    pixels.set(y * COMPOSITE_W + x, { x, y, color });
  };

  const sink: LayerPixelSink = {
    put,
    rect(x, y, w, h, color) {
      for (let dy = 0; dy < h; dy++) {
        for (let dx = 0; dx < w; dx++) {
          put(x + dx, y + dy, color);
        }
      }
    },
    grid(map: PixelGrid, pal: Record<string, string>, gx: number, gy: number) {
      for (let r = 0; r < map.length; r++) {
        const row = map[r]!;
        for (let c = 0; c < row.length; c++) {
          const ch = row[c]!;
          if (ch === '.' || ch === ' ') continue;
          const col = pal[ch];
          if (col) put(gx + c, gy + r, col);
        }
      }
    },
  };

  const hairDef = HAIR_LAYERS[cfg.hair] ?? HAIR_LAYERS.messy;
  const hairPal = { O: hairRamp.o, D: hairRamp.d, M: hairRamp.m, L: hairRamp.l, H: hairRamp.h };
  const skinPal = { O: skin.o, D: skin.d, M: skin.m, L: skin.l, H: skin.h, B: skin.b };
  const legsPal = {
    p: pantsRamp.o,
    q: pantsRamp.d,
    r: pantsRamp.m,
    s: pantsRamp.l,
    k: shoesRamp.o,
    u: shoesRamp.d,
    v: shoesRamp.m,
    w: shoesRamp.l,
  };
  const outfitPal = {
    O: outfitRamp.o,
    D: outfitRamp.d,
    M: outfitRamp.m,
    L: outfitRamp.l,
    H: outfitRamp.h,
    W: '#f8fafc',
    G: '#cbd5e1',
    P: pantsRamp.m,
    Y: '#facc15',
  };

  // Strict 12-layer Z-order:
  // 02. backHair
  if (hairDef.back) {
    sink.grid(hairDef.back.map, hairPal, 0, hairDef.back.oy + headDy);
  }
  // 03. legs & shoes
  sink.grid(LEGS_POSES[legsKey], legsPal, 0, 20);
  // 04. body & hands
  sink.grid(BODY_SKIN_POSES[poseKey], skinPal, 0, 13 + torsoDy);
  // 05. outfit base + details
  sink.grid(getOutfitBaseMap(poseKey), outfitPal, 0, 13 + torsoDy);
  const detail = OUTFIT_DETAILS[cfg.outfit];
  if (detail) {
    sink.grid(isSide ? detail.side : detail.front, outfitPal, 0, 13 + torsoDy);
  }
  // 06. chibi head
  sink.grid(isSide ? HEAD_SIDE : HEAD_FRONT, skinPal, 0, 1 + headDy);
  // 07. face (eyes & mouth)
  emitFaceLayer(sink, {
    eyeStyle: cfg.eyes,
    irisColor: cfg.irisColor || '#4a2e23',
    skinOutline: skin.o,
    skinShadow: skin.d,
    isSide,
    isBlink,
    state,
    headDy,
  });
  // 08. frontHair
  const frontHair = isSide ? hairDef.side : hairDef.front;
  sink.grid(frontHair.map, hairPal, 0, frontHair.oy + headDy);
  // 09. faceAcc
  emitFaceAccessory(sink, cfg.faceAcc, { isSide, headDy });
  // 10. headgear
  emitHeadgear(sink, cfg.headgear, { isSide, isReact, headDy, tick, outfitRamp });
  // 11. heldItem
  emitHeldItem(sink, cfg.heldItem, { isSide, isReact, headDy, torsoDy, tick });
  // 12. optional inline mini laptop prop (when working without a desk prop)
  if (options.showWorkingProp) {
    emitWorkingProp(sink, tick);
  }

  return [...pixels.values()];
}

/** Merge contiguous horizontal pixels of the same colour into crisp SVG rects (from pixel-agent exporter). */
export function pixelsToSvgRects(pixels: readonly ModularPixel[]): SvgPixelRect[] {
  const byRow = new Map<number, Map<number, string>>();
  for (const p of pixels) {
    let row = byRow.get(p.y);
    if (!row) {
      row = new Map();
      byRow.set(p.y, row);
    }
    row.set(p.x, p.color);
  }
  const rects: SvgPixelRect[] = [];
  const ys = [...byRow.keys()].sort((a, b) => a - b);
  for (const y of ys) {
    const row = byRow.get(y)!;
    let x = 0;
    while (x < COMPOSITE_W) {
      const color = row.get(x);
      if (!color) {
        x++;
        continue;
      }
      let w = 1;
      while (x + w < COMPOSITE_W && row.get(x + w) === color) w++;
      rects.push({ x, y, w, h: 1, color });
      x += w;
    }
  }
  return rects;
}
