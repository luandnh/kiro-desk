// 16-bit Top-Down 2.5D RPG office palette: warm, cozy, low-contrast architecture with
// hue-shifted dark outlines (never flat #000000) so the 24x28 chibi agents pop crisply.

export type SkyMode = 'dusk' | 'night' | 'day';

export const SKY_THEMES: Record<
  SkyMode,
  {
    readonly label: string;
    readonly top: string;
    readonly mid: string;
    readonly bot: string;
    readonly shaft: string;
    readonly shaftCore: string;
    readonly stars: boolean;
    readonly moon: boolean;
    readonly sun: boolean;
    readonly clouds: boolean;
  }
> = {
  dusk: {
    label: 'Cozy dusk',
    top: '#243554',
    mid: '#375078',
    bot: '#6b7fa3',
    shaft: '#cce0ff',
    shaftCore: '#fff4d6',
    stars: true,
    moon: true,
    sun: false,
    clouds: false,
  },
  night: {
    label: 'Starry moonlight',
    top: '#141e33',
    mid: '#1f2e4d',
    bot: '#2e4166',
    shaft: '#a6c8ff',
    shaftCore: '#d9e8ff',
    stars: true,
    moon: true,
    sun: false,
    clouds: false,
  },
  day: {
    label: 'Sunny daytime',
    top: '#5ca3e6',
    mid: '#87c2f5',
    bot: '#c8e4fb',
    shaft: '#fff5d1',
    shaftCore: '#fffbeb',
    stars: false,
    moon: false,
    sun: true,
    clouds: true,
  },
};

/** Room shell: warm cream plaster, cedar wainscoting, low-contrast honey-birch planks,
 *  light pantry tiles, soft sage lounge rug, and twilight-to-dusk window sky. */
export const ROOM = {
  // Soft warm-espresso & slate hue-shifted outlines (no harsh black).
  outline: '#3e332e',
  shadow: '#141828',

  // Back wall: cozy cream plaster + honey oak wainscoting + baseboard.
  trim: '#5b4b41',
  trimHi: '#786559',
  wall: '#e6dccb',
  wallHi: '#efe7d9',
  wallShade: '#d5c7b2',
  rail: '#b3885c',
  railHi: '#cca478',
  wainscot: '#a87d52',
  wainscotGroove: '#936a43',
  base: '#7a5738',
  baseShade: '#5d4029',

  // Main work floor: low-contrast warm birch planks (gentle seams, never black lines).
  floor: '#caa57c',
  floorAlt: '#c39d74',
  floorHi: '#d3b088',
  seam: '#b48d65',

  // Entry & Pantry ceramic tiles: bright soft cream-sandstone.
  tileLight: '#e3dcd0',
  tileDark: '#d6cebf',
  tileGrout: '#c5bca9',
  entryMat: '#5e7e78',
  entryMatHi: '#74968f',
  entryMatEdge: '#415954',

  // Chill / Lounge woven rug: soft muted sage-teal with woven trim.
  carpet: '#62807a',
  carpetShade: '#4a645f',
  carpetHi: '#779790',
  carpetInner: '#6b8a84',

  // Tech corner anti-static floor mat.
  techMat: '#9aa4b0',
  techMatShade: '#86909e',
  techMatEdge: '#66707d',

  // Panoramic office window: cozy dusk-indigo sky with warm horizon & soft light shaft.
  glassTop: '#243554',
  glassMid: '#375078',
  glassBot: '#5b769e',
  glassGlint: '#a5c2e2',
  star: '#f8f2dc',
  moon: '#f7e7b8',
  sun: '#ffe07a',
  cloud: '#f4f8fc',
  sunShaft: '#fff4d6',
  moonShaft: '#cce0ff',
} as const;

/** Furniture & props with hue-shifted outlines and 2.5D top/front shading ramps. */
export const FURNITURE = {
  // Hue-shifted outlines per material family.
  outline: '#3e332e',
  woodOutline: '#563822',
  metalOutline: '#384152',
  fabricOutline: '#4b2d34',
  plantOutline: '#22452b',

  // Warm oak / walnut wood (desks, huddle table, shelves, counter).
  wood: '#bc8854',
  woodHi: '#d8a874',
  woodFront: '#996a3e',
  woodShade: '#7d5430',
  woodEdge: '#563822',

  // Rich walnut (lead executive desk & trim).
  walnut: '#9a6840',
  walnutHi: '#b98558',
  walnutFront: '#7d5130',
  walnutShade: '#623d23',

  // Brushed aluminum & cool office metal (desk legs, whiteboard frame, server rack, fridge).
  metal: '#a2adb9',
  metalHi: '#c8d1db',
  metalMid: '#7d8896',
  metalDk: '#525c6b',

  // Monitors (seen from behind: light brushed-slate casing, dark stand & front-facing glow).
  crt: '#c6ced8',
  crtBackHi: '#dfe5ec',
  crtShade: '#9aa4b2',
  crtBezel: '#4b5566',
  keyboard: '#d6dce3',
  screen: '#1f283d',
  screenOn: '#3cd08a',
  screenBlue: '#56b4f5',
  screenDim: '#247f64',
  screenWarn: '#f08b49',
  screenErr: '#e35d5b',
  screenText: '#d4fff0',

  // Ergonomic swivel chairs (distinct deep navy upholstery — clearly separate from monitors).
  chair: '#2f4568',
  chairHi: '#4a6691',
  chairShade: '#21324d',
  chairEdge: '#162236',

  // Meeting stools (warm muted teal fabric).
  stool: '#4d7c7a',
  stoolHi: '#6b9e9b',
  stoolEdge: '#2e4f4e',

  // Server corner cable duct & floor conduit.
  cable: '#3b4252',
  cableTrim: '#d9a441',

  // Indoor Monstera / Fiddle-leaf plants & terracotta ceramic pots.
  plant: '#489d56',
  plantShade: '#317540',
  plantHi: '#76c473',
  pot: '#c47551',
  potHi: '#dc906b',
  potShade: '#965235',

  // Plush lounge sofa (warm muted terracotta-coral).
  sofa: '#c6665b',
  sofaHi: '#de8478',
  sofaShade: '#9e4a42',
  pillowCream: '#f2e8d4',
  pillowTeal: '#5ea59c',

  // Pantry & kitchen props.
  fridge: '#dce5df',
  fridgeHi: '#eff5f0',
  fridgeShade: '#b7c7bd',
  espresso: '#5b4e4c',
  espressoHi: '#857774',
  espressoAccent: '#d49a4a',
  water: '#7ad4ea',
  waterHi: '#bceef9',
  waterShade: '#4ba7c2',

  // Paper, whiteboard, notes, brass, crates, door.
  paper: '#f5f0e4',
  paperShade: '#d8d0be',
  white: '#fbf8f0',
  dark: '#2c2f3b',
  gold: '#dca948',
  crate: '#cfa879',
  crateHi: '#e2c197',
  crateShade: '#a67f52',
  door: '#ab7646',
  doorHi: '#c4905c',
  doorShade: '#845730',
} as const;

/** Book spines on the lounge bookcase. */
export const BOOKS: readonly string[] = [
  '#cc5a56',
  '#dfa742',
  '#4e8bc4',
  '#8b6bbf',
  '#e7dec8',
  '#4fa65a',
  '#c85e8c',
  '#43949c',
  '#c96f46',
  '#647da8',
];

/** The colours one persona wears, resolved from its 16-bit hue-shifted ramps. */
export interface PersonaStyleColors {
  skin: string;
  skinShade: string;
  neck: string;
  hair: string;
  hairShade: string;
  hairHi: string;
  shirt: string;
  shirtShade: string;
  hem: string;
  pants: string;
  pantsShade: string;
}
