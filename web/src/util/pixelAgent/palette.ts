// 16-bit Hue-Shifted Palette & Deterministic Seed PRNG, ported from pixel-agent.
// Shadows shift cooler (toward indigo) and highlights shift warmer (toward cream/gold)
// instead of flat black/white mixing. Pure, DOM-free, no Math.random or Date.now.

export type SkinToneId = 'porcelain' | 'fair' | 'warm' | 'golden' | 'tan' | 'bronze' | 'deep';

export interface SkinPalette {
  readonly label: string;
  readonly h: string;
  readonly l: string;
  readonly m: string;
  readonly d: string;
  readonly o: string;
  readonly b: string;
}

export interface ColorRamp {
  readonly h: string;
  readonly l: string;
  readonly m: string;
  readonly d: string;
  readonly o: string;
}

export const SKIN_PALETTES: Record<SkinToneId, SkinPalette> = {
  porcelain: { label: 'Porcelain', h: '#fff0e0', l: '#ffdcc2', m: '#f4be96', d: '#d69069', o: '#522f24', b: '#f28c8c' },
  fair:      { label: 'Fair',      h: '#ffe7cc', l: '#ffd1a8', m: '#f2b586', d: '#cc8456', o: '#4e2b1f', b: '#ec8282' },
  warm:      { label: 'Warm',      h: '#ffdab0', l: '#f7bf8a', m: '#e49e67', d: '#ba7242', o: '#462519', b: '#e37777' },
  golden:    { label: 'Golden',    h: '#f5c78c', l: '#e3aa69', m: '#ca8948', d: '#9c5f2b', o: '#3e2012', b: '#d46d68' },
  tan:       { label: 'Tan',       h: '#df9f70', l: '#c88354', m: '#a8643a', d: '#7d4423', o: '#351b0f', b: '#c25d5d' },
  bronze:    { label: 'Bronze',    h: '#bd7c52', l: '#a2613b', m: '#844a2a', d: '#5e3119', o: '#2a130a', b: '#a64d4d' },
  deep:      { label: 'Deep',      h: '#945c3e', l: '#78462c', m: '#5d331f', d: '#402113', o: '#1f0e07', b: '#873e3e' },
};

export const SKIN_TONE_IDS: readonly SkinToneId[] = [
  'porcelain',
  'fair',
  'warm',
  'golden',
  'tan',
  'bronze',
  'deep',
];

export const HAIR_SWATCHES: readonly string[] = [
  '#2b2e3b', // Ink Charcoal
  '#4f2f21', // Espresso Brown
  '#7d4226', // Chestnut
  '#b55b2c', // Auburn Ginger
  '#e0b44c', // Honey Blonde
  '#dfe4ec', // Silver White
  '#3b82f6', // Cyber Cobalt
  '#ec4899', // Bubblegum Pink
  '#8b5cf6', // Mystic Violet
  '#10b981', // Emerald Mint
];

export const OUTFIT_SWATCHES: readonly string[] = [
  '#dc3f3c', // Dev Red
  '#389b58', // Ops Green
  '#7850c4', // Scholar Purple
  '#278fa3', // Explorer Teal
  '#dfa42e', // Lead Gold
  '#d4578a', // Design Rose
  '#4f63e7', // Indigo
  '#ea6c2b', // Sunset Orange
];

export const PANTS_SWATCHES: readonly string[] = [
  '#383c48', // Charcoal Jeans
  '#2b3d59', // Navy Denim
  '#4b3d35', // Espresso Chino
  '#2d4239', // Olive Cargo
  '#473654', // Plum Slate
  '#1e2430', // Obsidian
];

export const SHOES_SWATCHES: readonly string[] = [
  '#7a4b2a',
  '#4b3626',
  '#2b3040',
  '#8c3b3b',
];

function hexToRgb(hex: string): [number, number, number] {
  const clean = (hex || '#6366f1').replace('#', '').trim();
  const full =
    clean.length === 3
      ? clean
          .split('')
          .map((c) => c + c)
          .join('')
      : clean.padEnd(6, '0');
  return [
    parseInt(full.slice(0, 2), 16) || 0,
    parseInt(full.slice(2, 4), 16) || 0,
    parseInt(full.slice(4, 6), 16) || 0,
  ];
}

function rgbToHsl(r: number, g: number, b: number): [number, number, number] {
  r /= 255;
  g /= 255;
  b /= 255;
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  let h = 0;
  let s = 0;
  const l = (max + min) / 2;
  if (max !== min) {
    const d = max - min;
    s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
    switch (max) {
      case r:
        h = ((g - b) / d + (g < b ? 6 : 0)) / 6;
        break;
      case g:
        h = ((b - r) / d + 2) / 6;
        break;
      case b:
        h = ((r - g) / d + 4) / 6;
        break;
    }
  }
  return [h * 360, s, l];
}

function hslToHex(h: number, s: number, l: number): string {
  h = ((h % 360) + 360) % 360;
  s = Math.max(0, Math.min(1, s));
  l = Math.max(0, Math.min(1, l));
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = l - c / 2;
  let r = 0;
  let g = 0;
  let b = 0;
  if (h < 60) [r, g, b] = [c, x, 0];
  else if (h < 120) [r, g, b] = [x, c, 0];
  else if (h < 180) [r, g, b] = [0, c, x];
  else if (h < 240) [r, g, b] = [0, x, c];
  else if (h < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];
  const toHex = (v: number) =>
    Math.max(0, Math.min(255, Math.round((v + m) * 255)))
      .toString(16)
      .padStart(2, '0');
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

const rampCache = new Map<string, ColorRamp>();

/**
 * Generate a 5-tone hue-shifted 16-bit pixel-art ramp from any base hex colour:
 *  - h: specular highlight (warmer, brighter)
 *  - l: light fill
 *  - m: base midtone
 *  - d: deep shadow (slightly cooler, richer)
 *  - o: dark tinted outline (soft silver-slate for light neutral hair)
 */
export function makeHueShiftedRamp(
  hex: string,
  options: { outlineDarkness?: number } = {},
): ColorRamp {
  const outlineDarkness = options.outlineDarkness ?? 0.2;
  const cacheKey = `${hex.toLowerCase()}|${outlineDarkness}`;
  const cached = rampCache.get(cacheKey);
  if (cached) return cached;

  const [r, g, b] = hexToRgb(hex);
  const [h, s, l] = rgbToHsl(r, g, b);
  const isNeutral = s < 0.12;
  const isLight = l > 0.78;

  const shiftToward = (srcH: number, targetH: number, amt: number) => {
    const diff = ((targetH - srcH + 540) % 360) - 180;
    return srcH + diff * amt;
  };

  const hiH = isNeutral ? h : shiftToward(h, 52, 0.14);
  const shH = isNeutral ? h : shiftToward(h, 255, 0.16);
  const outH = isNeutral ? 230 : shiftToward(h, 265, 0.22);

  const ramp: ColorRamp = {
    h: hslToHex(hiH, Math.min(1, s * (isLight ? 0.65 : 0.92)), Math.min(0.97, l + (isLight ? 0.12 : 0.22))),
    l: hslToHex(hiH, Math.min(1, s * 0.96), Math.min(0.92, l + (isLight ? 0.06 : 0.11))),
    m: hslToHex(h, s, l),
    d: hslToHex(shH, Math.min(1, s * (isNeutral ? 1.0 : 1.08)), Math.max(0.14, l - (isLight ? 0.16 : 0.15))),
    o:
      isLight && isNeutral
        ? hslToHex(225, 0.14, 0.44)
        : hslToHex(outH, Math.min(0.55, s * 0.75 + 0.12), Math.max(0.1, Math.min(outlineDarkness, l * 0.4))),
  };
  rampCache.set(cacheKey, ramp);
  return ramp;
}

/** FNV-1a 32-bit string hash for deterministic agent generation. */
export function hashString(str: string): number {
  let h = 2166136261 >>> 0;
  const s = String(str || 'pixel-agent');
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

/** Deterministic Mulberry32 PRNG seeded from a string. */
export function seededRandom(seedStr: string): () => number {
  let a = hashString(seedStr);
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
