// Modular 16-bit Chibi RPG Pixel Layers (24x28 native grid), ported from pixel-agent.
// Pure pixel grids and pixel emitters — no DOM, no Canvas dependency, all colours are
// 6-digit hex strings so output renders identically on Canvas 2D and crisp pixel SVG.

import type { ColorRamp } from './palette.js';

export type PixelGrid = readonly string[];

export type BodyPoseKey =
  | 'front'
  | 'work-a'
  | 'work-b'
  | 'walk-a'
  | 'walk-pass'
  | 'walk-b'
  | 'react';

export type LegsPoseKey = 'front' | 'walk-a' | 'walk-pass' | 'walk-b' | 'react';

export type HairStyleId =
  | 'messy'
  | 'neat'
  | 'spiky'
  | 'bob'
  | 'long'
  | 'parted'
  | 'ponytail'
  | 'curly';

export type OutfitStyleId =
  | 'hoodie'
  | 'sweater'
  | 'jacket'
  | 'shirt'
  | 'overalls'
  | 'labcoat'
  | 'robe';

export type EyeStyleId = 'classic' | 'sparkle' | 'calm' | 'focused' | 'cheerful';

export type FaceAccessoryId = 'none' | 'glasses' | 'round-glasses' | 'shades' | 'bandaid';

export type HeadgearId =
  | 'none'
  | 'headphones'
  | 'straw-hat'
  | 'cap'
  | 'beanie'
  | 'crown'
  | 'halo'
  | 'cat-ears';

export type HeldItemId = 'none' | 'book' | 'badge' | 'coffee' | 'wand' | 'sprout';

export type ModularState =
  | 'idle'
  | 'walk-right'
  | 'walk-left'
  | 'working'
  | 'thinking'
  | 'celebrate'
  | 'alert'
  | 'error'
  | 'sleeping';

export interface LayerPixelSink {
  put(x: number, y: number, color: string): void;
  rect(x: number, y: number, w: number, h: number, color: string): void;
  grid(map: PixelGrid, pal: Record<string, string>, ox: number, oy: number): void;
}

/* ==================== BODY, HEAD, LEGS & SHOES ==================== */

export const HEAD_FRONT: PixelGrid = [
  '........OOOOOOOO........',
  '......OOLLLLLLLLOO......',
  '.....OLLLLLLLLLLLLO.....',
  '....OLLLLLLLLLLLLLLO....',
  '....OLLHHHHHHHHHHLLO....',
  '....OLLHHHHHHHHHHLLO....',
  '....OLLLLLLLLLLLLLLO....',
  '....DMMMMMMMMMMMMMMD....',
  '....DMMMMMMMMMMMMMMD....',
  '....OBMMMMMMMMMMMMBO....',
  '.....OMMMMMMMMMMMMO.....',
  '......ODMMMMMMMMDO......',
  '.......OOODDDDOOO.......',
];

export const HEAD_SIDE: PixelGrid = [
  '........OOOOOOOO........',
  '......OOLLLLLLLLOO......',
  '.....OLLLLLLLLLLLLO.....',
  '....OLLLLLLLLLLLLLLO....',
  '....OLLHHHHHHHHHHLLO....',
  '....OLLHHHHHHHHHHLLO....',
  '....OLLLLLLLLLLLLLLO....',
  '....DMMMMMMMMMMMMMMO....',
  '....DMMMMMMMMMMMMMMO....',
  '....OMMMMMBMMMMMMBBO....',
  '.....OMMMMMMMMMMMMO.....',
  '......ODMMMMMMMMDO......',
  '.......OOODDDDOOO.......',
];

export const BODY_SKIN_POSES: Record<BodyPoseKey, PixelGrid> = {
  front: [
    '.........ODDDDO.........',
    '.........OMMMMO.........',
    '........................',
    '........................',
    '........................',
    '........................',
    '.....OLL........LLO.....',
    '.....ODD........DDO.....',
    '......OO........OO......',
  ],
  'work-a': [
    '.........ODDDDO.........',
    '.........OMMMMO.........',
    '........................',
    '........................',
    '........................',
    '......OLL...............',
    '......ODD.......LLO.....',
    '.......OO.......DDO.....',
    '.................OO.....',
  ],
  'work-b': [
    '.........ODDDDO.........',
    '.........OMMMMO.........',
    '........................',
    '........................',
    '........................',
    '...............LLO......',
    '.....OLL.......DDO......',
    '.....ODD........OO......',
    '......OO................',
  ],
  'walk-a': [
    '.........ODDDDO.........',
    '.........OMMMMO.........',
    '........................',
    '........................',
    '........................',
    '........................',
    '....OLL..........DDO....',
    '....ODD..........DDO....',
    '.....OO..........OO.....',
  ],
  'walk-pass': [
    '.........ODDDDO.........',
    '.........OMMMMO.........',
    '........................',
    '........................',
    '........................',
    '........................',
    '..........OLLO..........',
    '..........ODDO..........',
    '...........OO...........',
  ],
  'walk-b': [
    '.........ODDDDO.........',
    '.........OMMMMO.........',
    '........................',
    '........................',
    '........................',
    '........................',
    '.....ODD........LLO.....',
    '.....ODD........DDO.....',
    '......OO........OO......',
  ],
  react: [
    '...OO....ODDDDO....OO...',
    '..OLLO...OMMMMO...OLLO..',
    '..ODDO............ODDO..',
    '...OO..............OO...',
    '........................',
    '........................',
    '........................',
    '........................',
    '........................',
  ],
};

export const LEGS_POSES: Record<LegsPoseKey, PixelGrid> = {
  front: [
    '........pppppppp........',
    '.......pqrrrrrrqp.......',
    '.......pqrp..prqp.......',
    '.......pqrp..prqp.......',
    '.......pqrp..prqp.......',
    '.......pqrp..prqp.......',
    '......kvwuk..kuwvk......',
    '.......kkk....kkk.......',
  ],
  'walk-a': [
    '........pppppppp........',
    '.......pqrrrrrrqp.......',
    '.......pqrrpqrrqp.......',
    '......pqrp..pqrrp.......',
    '.....pqrp....pqrqp......',
    '.....pqrp....pqrqp......',
    '....kvuuk....kvwvuk.....',
    '.....kkk......kkkk......',
  ],
  'walk-pass': [
    '........pppppppp........',
    '........pqrrrrqp........',
    '........pqrrrrqp........',
    '........pqrrqqp.........',
    '.........pqrqp..........',
    '.........pqrqp..........',
    '........kvwvuk..........',
    '.........kkkk...........',
  ],
  'walk-b': [
    '........pppppppp........',
    '.......pqqrrrrqqp.......',
    '.......pqqrpqrrqp.......',
    '......pqqp..pqrrp.......',
    '.....pqqp....prrqp......',
    '.....pqqp....prrqp......',
    '....kvwvuk....kvuuk.....',
    '.....kkkk......kkk......',
  ],
  react: [
    '........pppppppp........',
    '.......pqrrrrrrqp.......',
    '......pqrrp..prrqp......',
    '......pqrp....prqp......',
    '......pqrp....prqp......',
    '......pqrp...kvwuk......',
    '.....kvwuk....kkk.......',
    '......kkk...............',
  ],
};

/* ==================== HAIRSTYLES (8) ==================== */

export const HAIR_STYLES: readonly { id: HairStyleId; label: string }[] = [
  { id: 'messy',    label: 'Messy Dev' },
  { id: 'neat',     label: 'Short Neat' },
  { id: 'spiky',    label: 'Spiky' },
  { id: 'bob',      label: 'Bob Cut' },
  { id: 'long',     label: 'Long Flow' },
  { id: 'parted',   label: 'Side Part' },
  { id: 'ponytail', label: 'Ponytail' },
  { id: 'curly',    label: 'Curly Puff' },
];

export interface HairLayerDef {
  readonly back?: { readonly oy: number; readonly map: PixelGrid };
  readonly front: { readonly oy: number; readonly map: PixelGrid };
  readonly side: { readonly oy: number; readonly map: PixelGrid };
}

export const HAIR_LAYERS: Record<HairStyleId, HairLayerDef> = {
  messy: {
    front: {
      oy: 0,
      map: [
        '........OO.OOO..........',
        '......OOMMLMLLOO........',
        '.....OMLLHHHHLLMO.......',
        '....OMMLLLLLLLLMMO......',
        '....OMMMMMMMMMMMMO......',
        '...OMDMOMMMDMMOMDMO.....',
        '...ODMO.OMDMO.OMMDO.....',
        '...OO....O.O....OO......',
      ],
    },
    side: {
      oy: 0,
      map: [
        '........OO.OOO..........',
        '......OOMMLMLLOO........',
        '.....OMLLHHHHLLMO.......',
        '....ODMMLLLLLLLMMO......',
        '....ODMMMMMMMMMMMO......',
        '...ODMMMMDMMMDMMMDMO....',
        '...ODMMO.OMMO.OMM.O.....',
        '...ODDO...OO...O........',
        '....OO..................',
      ],
    },
  },
  neat: {
    front: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....OMMLLLLLLLLLLMMO....',
        '....OMMMMMMMMMMMMMMO....',
        '...OMMMMDMMMMDMMMMMMO...',
        '...ODMO..OMMO..OMMMDO...',
        '...OO.....OO.....OOO....',
      ],
    },
    side: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....ODMMLLLLLLLLLMMO....',
        '....ODMMMMMMMMMMMMMO....',
        '...ODMMMMDMMMMDMMMMDO...',
        '...ODMMO..OMMO..OMMOO...',
        '...ODDO....OO....OO.....',
        '....OO..................',
      ],
    },
  },
  spiky: {
    front: {
      oy: -1,
      map: [
        '..........OOO...........',
        '.....OO..OMHMO..OO......',
        '....OMLOOLLLLLOOLMO.....',
        '....OMMLLHHHHHLLMMO.....',
        '...OMMMLLLLLLLLLMMMO....',
        '...ODMMMMDMMMDMMMMDO....',
        '...ODMO.OMDMOMO.OMDO....',
        '...OO....O...O....OO....',
      ],
    },
    side: {
      oy: -1,
      map: [
        '..........OOO...........',
        '.....OO..OMHMO..OO......',
        '....ODLOOLLLLLOOLMO.....',
        '....ODMMLLHHHHLLMMO.....',
        '...ODMMLLLLLLLLLMMMO....',
        '...ODMMMMDMMMDMMMMDO....',
        '...ODMMMO.OMMO.OM..O....',
        '...ODDO....OO...O.......',
        '....OO..................',
      ],
    },
  },
  bob: {
    back: {
      oy: 5,
      map: [
        '...OO..............OO...',
        '..ODDO............ODDO..',
        '..ODDO............ODDO..',
        '..ODDO............ODDO..',
        '..ODDO............ODDO..',
        '..ODDO............ODDO..',
        '...ODDO..........ODDO...',
        '....OOO..........OOO....',
      ],
    },
    front: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....OMMLLLLLLLLLLMMO....',
        '...OMMMMMMMMMMMMMMMMO...',
        '...OMMMMDMMM..MMMDMMO...',
        '..OMMO..OMMO..OMMO.OMMO.',
        '..OMMO...OO....OO..OMMO.',
        '..OMMO.............OMMO.',
        '..OMDO.............ODMO.',
        '...ODDO...........ODDO..',
        '....OO.............OO...',
      ],
    },
    side: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....ODMMLLLLLLLLLMMO....',
        '...ODMMMMMMMMMMMMMMMO...',
        '...ODMMMMMMDMMMDMMMMO...',
        '..ODMMMMO..OMMO..OMMO...',
        '..ODMMMO....OO....OO....',
        '..ODMMMO................',
        '..ODMMDO................',
        '...ODDDO................',
        '....OOO.................',
      ],
    },
  },
  long: {
    back: {
      oy: 5,
      map: [
        '...OO..............OO...',
        '..ODDO............ODDO..',
        '..ODDO............ODDO..',
        '..ODDO............ODDO..',
        '..ODDO............ODDO..',
        '..ODDO............ODDO..',
        '..ODDDDO........ODDDDO..',
        '..ODDDDDDOOOOOODDDDDDO..',
        '...ODDDDDDDDDDDDDDDDO...',
        '...ODDDDDDDDDDDDDDDDO...',
        '....OODDDDDDDDDDDDOO....',
        '......OOOOOOOOOOOO......',
      ],
    },
    front: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....OMMLLLLLLLLLLMMO....',
        '...OMMMMMMMMMMMMMMMMO...',
        '...OMMMMDMMM..MMMDMMO...',
        '..OMMO..OMMO..OMMO.OMMO.',
        '..OMMO...OO....OO..OMMO.',
        '..OMMO.............OMMO.',
        '..OMMO.............OMMO.',
        '..OMDO.............ODMO.',
        '..ODDO.............ODDO.',
        '...ODDO...........ODDO..',
        '....OO.............OO...',
      ],
    },
    side: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....ODMMLLLLLLLLLMMO....',
        '...ODMMMMMMMMMMMMMMMO...',
        '...ODMMMMMMDMMMDMMMMO...',
        '..ODMMMMO..OMMO..OMMO...',
        '..ODMMMO....OO....OO....',
        '..ODMMMO................',
        '..ODMMMO................',
        '..ODMMDO................',
        '..ODDDDO................',
        '...ODDDO................',
        '....OOO.................',
      ],
    },
  },
  parted: {
    front: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....OMMLLLLLDLLLLMMO....',
        '....OMMMMMMMDMMMMMMO....',
        '...OMMMMMMMMDMMMMMMMO...',
        '...ODMMMMMOO..OMMOMDO...',
        '...OO..OOO......O..OO...',
      ],
    },
    side: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....ODMMLLLLLLLLLMMO....',
        '....ODMMMMMMMMMMMMMO....',
        '...ODMMMMMMMMDMMMMMDO...',
        '...ODMMO..OOO..OMMOO....',
        '...ODDO...........OO....',
      ],
    },
  },
  ponytail: {
    back: {
      oy: 4,
      map: [
        '........................',
        '...OOO............OOO...',
        '..OMLMO..........OMLMO..',
        '..OMMMO..........OMMMO..',
        '..ODMMO..........OMMDO..',
        '...ODDO..........ODDO...',
        '....OO............OO....',
      ],
    },
    front: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....OMMLLLLLLLLLLMMO....',
        '....OMMMMMMMMMMMMMMO....',
        '...OMMMMDMMMMDMMMMMMO...',
        '...ODMO..OMMO..OMMMDO...',
        '...OO.....OO.....OOO....',
      ],
    },
    side: {
      oy: 0,
      map: [
        '........OOOOOOOO........',
        '......OOMMLLLLMMOO......',
        '.....OMLLHHHHHHLLMO.....',
        '....OMMLLLLLLLLLLMMO....',
        '..OODMMMMMMMMMMMMMMO....',
        '.OMLOMMMMDMMMMDMMMMDO...',
        '.OMMOMMMO.OMMO..OMMOO...',
        '.OMMOMDO...OO....OO.....',
        '.ODDO.O.................',
        '..OO....................',
      ],
    },
  },
  curly: {
    front: {
      oy: -1,
      map: [
        '.......OOOO..OOOO.......',
        '.....OOMMLMOOMLMMOO.....',
        '....OMLLHHLMMLHHLLMO....',
        '...OMMLLLLLLLLLLLLMMO...',
        '...OMMMLLMMLLLLMMLLMO...',
        '..ODMMMMMMMMMMMMMMMMDO..',
        '..ODMMMDMMMMDDMMMMDMDO..',
        '...OODDO..OOOO..ODDOO...',
        '....OO............OO....',
      ],
    },
    side: {
      oy: -1,
      map: [
        '.......OOOO..OOOO.......',
        '.....OOMMLMOOMLMMOO.....',
        '....OMLLHHLMMLHHLLMO....',
        '...ODMMLLLLLLLLLLLMMO...',
        '...ODMMMLLMMLLLMMLLMO...',
        '..ODMMMMMMMMMMMMMMMMDO..',
        '..ODMMMMDMMMMDMMMMMMO...',
        '..ODMMMDDO.OOO..OOOO....',
        '...ODDDDO...............',
        '....OOOO................',
      ],
    },
  },
};

/* ==================== OUTFITS (7) ==================== */

export const OUTFIT_STYLES: readonly { id: OutfitStyleId; label: string }[] = [
  { id: 'hoodie',   label: 'Hoodie' },
  { id: 'sweater',  label: 'Crew Sweater' },
  { id: 'jacket',   label: 'Open Jacket' },
  { id: 'shirt',    label: 'Collared Shirt' },
  { id: 'overalls', label: 'Overalls' },
  { id: 'labcoat',  label: 'Lab Coat' },
  { id: 'robe',     label: 'Mage Robe' },
];

const BASE_FRONT: PixelGrid = [
  '........................',
  '........O......O........',
  '......OOMDDDDDDMOO......',
  '.....OMLOMLLLLOMLMO.....',
  '.....OMDOMMMMMMDOMO.....',
  '.....ODDOMMMMMMODDO.....',
  '.....O..ODDDDDDO..O.....',
  '........OOOOOOOO........',
  '........................',
];

const BASE_WALK_A: PixelGrid = [
  '........................',
  '........O......O........',
  '.......OOMDDDDMOO.......',
  '......OMLOMLLOMLMO......',
  '.....OMDOMMMMMMDOMO.....',
  '....OMDOMMMMMMMMODMO....',
  '....O...ODDDDDDO...O....',
  '........OOOOOOOO........',
  '........................',
];

const BASE_WALK_PASS: PixelGrid = [
  '........................',
  '........O......O........',
  '.......OOMDDDDMOO.......',
  '.......OMLLLLLLMO.......',
  '.......OMDOLLODMO.......',
  '.......OMDOMMODMO.......',
  '........ODDDDDDO........',
  '........OOOOOOOO........',
  '........................',
];

const BASE_WALK_B: PixelGrid = [
  '........................',
  '........O......O........',
  '.......OOMDDDDMOO.......',
  '......OMDOMLLOMLMO......',
  '.....ODDOMMMMMMDOMO.....',
  '.....ODDOMMMMMMODMO.....',
  '.....O..ODDDDDDO..O.....',
  '........OOOOOOOO........',
  '........................',
];

const BASE_REACT: PixelGrid = [
  '........................',
  '....OO..O......O..OO....',
  '...OMMOOLLDDDDLLOOOMMO..',
  '....OMMLLLLLLLLLLMMO....',
  '......OODMMMMMMDOO......',
  '.......OMMMMMMMMO.......',
  '.......ODDDDDDDDO.......',
  '........OOOOOOOO........',
  '........................',
];

export const OUTFIT_DETAILS: Record<
  OutfitStyleId,
  { readonly front: PixelGrid; readonly side: PixelGrid }
> = {
  hoodie: {
    front: [
      '........................',
      '........OODDDDOO........',
      '.........DMMMMD.........',
      '..........H..H..........',
      '..........H..H..........',
      '.........DDDDDD.........',
      '.........DMMMMD.........',
      '........................',
      '........................',
    ],
    side: [
      '........................',
      '........OODDDDO.........',
      '.........DMMMMD.........',
      '.............H..........',
      '.............H..........',
      '..........DDDD..........',
      '..........DMMD..........',
      '........................',
      '........................',
    ],
  },
  sweater: {
    front: [
      '........................',
      '........OODDDDOO........',
      '.........DDDDDD.........',
      '........................',
      '........................',
      '.........DDDDDD.........',
      '.........DMDMDM.........',
      '........................',
      '........................',
    ],
    side: [
      '........................',
      '........OODDDDO.........',
      '.........DDDDD..........',
      '........................',
      '........................',
      '.........DDDDDD.........',
      '.........DMDMDM.........',
      '........................',
      '........................',
    ],
  },
  jacket: {
    front: [
      '........................',
      '.........GWWWWG.........',
      '.........GWWWWG.........',
      '.........GWWWWG.........',
      '.........GWWWWG.........',
      '.........GWWWWG.........',
      '.........GGGGGG.........',
      '........................',
      '........................',
    ],
    side: [
      '........................',
      '...........GWW..........',
      '...........GWW..........',
      '...........GWW..........',
      '...........GWW..........',
      '...........GWW..........',
      '...........GGG..........',
      '........................',
      '........................',
    ],
  },
  shirt: {
    front: [
      '........................',
      '.........WWWWWW.........',
      '.........WWYYWW.........',
      '...........YY...........',
      '...........YY...........',
      '...........YY...........',
      '...........DD...........',
      '........................',
      '........................',
    ],
    side: [
      '........................',
      '.........WWWWW..........',
      '...........WWY..........',
      '............YY..........',
      '............YY..........',
      '............YY..........',
      '........................',
      '........................',
      '........................',
    ],
  },
  overalls: {
    front: [
      '........................',
      '.........P....P.........',
      '.........P....P.........',
      '.........YPPPPY.........',
      '.........PPPPPP.........',
      '.........PPDDPP.........',
      '.........PPPPPP.........',
      '........................',
      '........................',
    ],
    side: [
      '........................',
      '..........P..P..........',
      '..........P..P..........',
      '.........YPPPPY.........',
      '.........PPPPPP.........',
      '.........PPPPPP.........',
      '.........PPPPPP.........',
      '........................',
      '........................',
    ],
  },
  labcoat: {
    front: [
      '........................',
      '.........WDDDDW.........',
      '........WWOMMOWG........',
      '........WWOMMOWG........',
      '........WWOMMOWG........',
      '........WWOYYOWG........',
      '........WWGGGGGG........',
      '........OO....OO........',
      '........................',
    ],
    side: [
      '........................',
      '.........WWDDW..........',
      '.........WWMMW..........',
      '.........WWMMW..........',
      '.........WWMMW..........',
      '.........WWYYW..........',
      '.........GGGGG..........',
      '........................',
      '........................',
    ],
  },
  robe: {
    front: [
      '........................',
      '.........YYYYYY.........',
      '.........DYYYYD.........',
      '...........YY...........',
      '...........YY...........',
      '.........YYYYYY.........',
      '.........DDYYDD.........',
      '........OMMYYMMO........',
      '........OOOOOOOO........',
    ],
    side: [
      '........................',
      '.........YYYYY..........',
      '..........DYYY..........',
      '...........YY...........',
      '...........YY...........',
      '.........YYYYYY.........',
      '.........DDDDDD.........',
      '........OMMMMMMO........',
      '........OOOOOOOO........',
    ],
  },
};

export function getOutfitBaseMap(poseKey: BodyPoseKey): PixelGrid {
  if (poseKey === 'react') return BASE_REACT;
  if (poseKey === 'walk-a') return BASE_WALK_A;
  if (poseKey === 'walk-pass') return BASE_WALK_PASS;
  if (poseKey === 'walk-b') return BASE_WALK_B;
  return BASE_FRONT;
}

/* ==================== FACE & EXPRESSIONS ==================== */

export const EYE_STYLES: readonly { id: EyeStyleId; label: string }[] = [
  { id: 'classic',  label: 'Classic RPG' },
  { id: 'sparkle',  label: 'Starry' },
  { id: 'calm',     label: 'Zen Closed' },
  { id: 'focused',  label: 'Focused' },
  { id: 'cheerful', label: 'Happy ^ ^' },
];

type EffectiveEye = EyeStyleId | 'blink' | 'sleep' | 'happy' | 'surprised' | 'error';

function emitSingleEye(
  sink: LayerPixelSink,
  x: number,
  y: number,
  style: EffectiveEye,
  irisColor: string,
  skinOutline: string,
): void {
  if (style === 'blink' || style === 'calm' || style === 'sleep') {
    sink.rect(x, y + 2, 2, 1, '#362326');
    return;
  }
  if (style === 'happy') {
    sink.put(x, y + 2, '#2b1c24');
    sink.put(x + 1, y + 1, '#2b1c24');
    sink.put(x + 2, y + 2, '#2b1c24');
    return;
  }
  if (style === 'error') {
    sink.put(x, y, '#261b26');
    sink.put(x + 2, y, '#261b26');
    sink.put(x + 1, y + 1, '#261b26');
    sink.put(x, y + 2, '#261b26');
    sink.put(x + 2, y + 2, '#261b26');
    return;
  }
  if (style === 'surprised') {
    sink.rect(x, y, 3, 3, '#ffffff');
    sink.rect(x + 1, y + 1, 2, 2, '#1f1621');
    sink.put(x + 1, y + 1, '#ffffff');
    return;
  }

  // Tall 2x3 Chibi RPG eye with top-left catchlight and luminous lower iris rim.
  sink.put(x, y, '#ffffff');
  sink.put(x + 1, y, '#1c141f');
  sink.rect(x, y + 1, 2, 1, '#1c141f');
  sink.put(x, y + 2, irisColor);
  sink.put(x + 1, y + 2, '#4a2b1e');

  if (style === 'sparkle') {
    sink.put(x + 1, y + 2, '#fef08a');
  } else if (style === 'focused') {
    sink.rect(x, y - 1, 2, 1, skinOutline);
  }
}

export function emitFaceLayer(
  sink: LayerPixelSink,
  opts: {
    eyeStyle: EyeStyleId;
    irisColor: string;
    skinOutline: string;
    skinShadow: string;
    isSide: boolean;
    isBlink: boolean;
    state: ModularState;
    headDy: number;
  },
): void {
  const ey = 8 + opts.headDy;
  const my = 11 + opts.headDy;

  let effectiveEye: EffectiveEye = opts.eyeStyle;
  if (opts.state === 'sleeping') effectiveEye = 'sleep';
  else if (opts.state === 'error') effectiveEye = 'error';
  else if (opts.state === 'alert') effectiveEye = 'surprised';
  else if (opts.state === 'celebrate') effectiveEye = opts.eyeStyle === 'calm' ? 'calm' : 'happy';
  else if (opts.isBlink) effectiveEye = 'blink';
  else if (opts.eyeStyle === 'cheerful') effectiveEye = 'happy';

  const wideLeftShift =
    effectiveEye === 'happy' || effectiveEye === 'error' || effectiveEye === 'surprised' ? -1 : 0;

  if (opts.isSide) {
    emitSingleEye(sink, 10, ey, effectiveEye, opts.irisColor, opts.skinOutline);
    emitSingleEye(sink, 15, ey, effectiveEye, opts.irisColor, opts.skinOutline);
  } else {
    emitSingleEye(sink, 8 + wideLeftShift, ey, effectiveEye, opts.irisColor, opts.skinOutline);
    emitSingleEye(sink, 14, ey, effectiveEye, opts.irisColor, opts.skinOutline);
  }

  const mx = opts.isSide ? 13 : 11;
  if (opts.state === 'alert' || opts.state === 'error') {
    sink.rect(mx, my, 2, 2, '#2b1c24');
    sink.rect(mx, my + 1, 2, 1, '#e05353');
  } else if (opts.state === 'celebrate') {
    sink.rect(mx, my, 2, 1, '#4a2626');
    sink.rect(mx, my + 1, 2, 1, '#e86f78');
  } else if (opts.state === 'sleeping') {
    sink.put(mx + 1, my, opts.skinShadow);
  } else {
    sink.rect(mx, my, 2, 1, opts.skinShadow);
  }
}

/* ==================== FACE ACCESSORIES, HEADGEAR & HELD PROPS ==================== */

export const FACE_ACCESSORIES: readonly { id: FaceAccessoryId; label: string }[] = [
  { id: 'none',          label: 'None' },
  { id: 'glasses',       label: 'Dev Glasses' },
  { id: 'round-glasses', label: 'Round Glasses' },
  { id: 'shades',        label: 'Pixel Shades' },
  { id: 'bandaid',       label: 'Cheek Bandage' },
];

export const HEADGEAR_STYLES: readonly { id: HeadgearId; label: string }[] = [
  { id: 'none',       label: 'None' },
  { id: 'headphones', label: 'Headphones' },
  { id: 'straw-hat',  label: 'Straw Hat' },
  { id: 'cap',        label: 'Dev Cap' },
  { id: 'beanie',     label: 'Cozy Beanie' },
  { id: 'crown',      label: 'Gold Crown' },
  { id: 'halo',       label: 'Agent Halo' },
  { id: 'cat-ears',   label: 'Cat Ears' },
];

export const HELD_ITEMS: readonly { id: HeldItemId; label: string }[] = [
  { id: 'none',   label: 'None' },
  { id: 'book',   label: 'Spell Book' },
  { id: 'badge',  label: 'ID Badge' },
  { id: 'coffee', label: 'Coffee Mug' },
  { id: 'wand',   label: 'Code Wand' },
  { id: 'sprout', label: 'Head Sprout' },
];

export function emitFaceAccessory(
  sink: LayerPixelSink,
  id: FaceAccessoryId,
  opts: { isSide: boolean; headDy: number },
): void {
  if (!id || id === 'none') return;
  const oy = 7 + opts.headDy;

  if (id === 'glasses') {
    const pal = { K: '#1e2433', W: '#e4eef8' };
    const frontMap: PixelGrid = [
      '......KKKKK..KKKKK......',
      '.....KW...KKKK...WK.....',
      '.....K....K..K....K.....',
      '.....K....K..K....K.....',
      '......KKKK....KKKK......',
    ];
    const sideMap: PixelGrid = [
      '..........KKKK.KKKK.....',
      '.........KW...KKW..K....',
      '.........K....KK...K....',
      '.........K....KK...K....',
      '..........KKKK.KKKK.....',
    ];
    sink.grid(opts.isSide ? sideMap : frontMap, pal, 0, oy);
  } else if (id === 'round-glasses') {
    const pal = { K: '#78350f', Y: '#d97706', W: '#f7ead6' };
    const frontMap: PixelGrid = [
      '.......YYY....YYY.......',
      '......YW..YKKY..WY......',
      '......Y...Y..Y...Y......',
      '......Y...Y..Y...Y......',
      '.......YYY....YYY.......',
    ];
    const sideMap: PixelGrid = [
      '...........YYY..YYY.....',
      '..........YW..YYW.Y.....',
      '..........Y...YY..Y.....',
      '..........Y...YY..Y.....',
      '...........YYY..YYY.....',
    ];
    sink.grid(opts.isSide ? sideMap : frontMap, pal, 0, oy);
  } else if (id === 'shades') {
    const pal = { K: '#0f172a', D: '#1e293b', S: '#38bdf8' };
    const frontMap: PixelGrid = [
      '......KKKKKKKKKKKK......',
      '......KSDDKKKKSDDK......',
      '......KDDDKKKKDDDK......',
      '.......KKK....KKK.......',
    ];
    const sideMap: PixelGrid = [
      '.........KKKKKKKKKK.....',
      '.........KSDDKKSDDK.....',
      '.........KDDDKKDDDK.....',
      '..........KKK..KKK......',
    ];
    sink.grid(opts.isSide ? sideMap : frontMap, pal, 0, oy + 1);
  } else if (id === 'bandaid') {
    const pal = { O: '#9a5b3b', L: '#fde6c4', D: '#e5b88a' };
    const bx = opts.isSide ? 11 : 15;
    sink.grid(['OLDO', 'ODLO'], pal, bx, oy + 3);
  }
}

export function emitHeadgear(
  sink: LayerPixelSink,
  id: HeadgearId,
  opts: { isSide: boolean; isReact: boolean; headDy: number; tick: number; outfitRamp: ColorRamp },
): void {
  if (!id || id === 'none') return;
  const oy = opts.headDy;

  if (id === 'headphones') {
    const pal = { K: '#1e2433', D: '#64748b', M: '#cbd5e1', W: '#f8fafc' };
    const front: PixelGrid = [
      '.......KKKKKKKKKK.......',
      '.....KKMMMMMMMMMMKK.....',
      '....KMK..........KMK....',
      '...KMK............KMK...',
      '...KDK............KDK...',
      '...KDK............KDK...',
      '...KDK............KDK...',
      '..KKMK............KMKK..',
      '..KWMD............DMWK..',
      '..KWMD............DMWK..',
      '..KMMD............DMMK..',
      '...KK..............KK...',
    ];
    const side: PixelGrid = [
      '.......KKKKKKKKKK.......',
      '.....KKMMMMMMMMMMKK.....',
      '....KMK..........KM.....',
      '....KMK.................',
      '......KDK...............',
      '......KDK...............',
      '......KDK...............',
      '.....KKMKK..............',
      '.....KWWMD..............',
      '.....KWWMD..............',
      '.....KMMMD..............',
      '......KKK...............',
    ];
    sink.grid(opts.isSide ? side : front, pal, 0, oy - 1);
  } else if (id === 'straw-hat') {
    const pal = { K: '#5c3410', D: '#c47b21', M: '#edb93e', L: '#fae078', R: '#b83b2d' };
    sink.grid(
      [
        '........KKKKKKKK........',
        '......KKMLLLLLLMKK......',
        '.....KMMLLLLLLLLMMK.....',
        '.....KRRRRRRRRRRRRK.....',
        '..KKKKMMMMMMMMMMMMKKKK..',
        '.KLLLLLLLLLLLLLLLLLLLLK.',
        '..KKKKDDDDDDDDDDDDKKKK..',
      ],
      pal,
      0,
      oy - 2,
    );
  } else if (id === 'cap') {
    const r = opts.outfitRamp;
    const pal = { K: r.o, D: r.d, M: r.m, L: r.l, H: r.h, W: '#ffffff' };
    const front: PixelGrid = [
      '.......KKKKKKKKKK.......',
      '.....KKLLLHHHHLLLKK.....',
      '....KMMLLLWWWWLLLMMK....',
      '....KMMMMMMMMMMMMMMK....',
      '...KKDDDDDDDDDDDDDDKK...',
      '....KKKKKKKKKKKKKKKK....',
    ];
    const side: PixelGrid = [
      '.......KKKKKKKKKK.......',
      '.....KKLLLHHHHLLLKK.....',
      '....KMMLLLLLLLLWWMMK....',
      '....KMMMMMMMMMMMMMMK....',
      '....KKDDDDDDDDDDDDDDKK..',
      '.....KKKKKKKKKKKKKKKKK..',
    ];
    sink.grid(opts.isSide ? side : front, pal, 0, oy - 1);
  } else if (id === 'beanie') {
    const r = opts.outfitRamp;
    const pal = { K: r.o, D: r.d, M: r.m, L: r.l, H: r.h };
    sink.grid(
      [
        '..........KKKK..........',
        '.........KHHHLK.........',
        '......KKKKLLLLKKKK......',
        '.....KMMLLLLLLLLMMK.....',
        '....KMMMMMMMMMMMMMMK....',
        '....KDDMDDMDDMDDMDDK....',
        '....KKKKKKKKKKKKKKKK....',
      ],
      pal,
      0,
      oy - 2,
    );
  } else if (id === 'crown') {
    const pal = { K: '#451a03', D: '#ca8a04', M: '#facc15', H: '#fef08a', R: '#ef4444', B: '#38bdf8' };
    sink.grid(
      [
        '.......K...KK...K.......',
        '.......KM.KHHK.MK.......',
        '.......KMMKMMKMMK.......',
        '.......KMRMKKBRMK.......',
        '.......KKKKKKKKKK.......',
      ],
      pal,
      0,
      oy - 4,
    );
  } else if (id === 'halo') {
    // Keep halo inside the 8px headroom even on airborne react frames.
    const floatDy = opts.isReact ? 0 : opts.tick % 2 === 0 ? 0 : -1;
    const pal = { Y: '#facc15', H: '#fef9c3' };
    sink.grid(
      [
        '........YYYYYYYY........',
        '.......YHHHHHHHHY.......',
        '.......Y........Y.......',
        '........YYYYYYYY........',
      ],
      pal,
      0,
      oy - 6 + floatDy,
    );
  } else if (id === 'cat-ears') {
    const pal = { K: '#1e2433', M: '#334155', P: '#f472b6' };
    sink.grid(
      [
        '......KK........KK......',
        '.....KMPK......KPMK.....',
        '.....KMMK......KMMK.....',
        '.....KKKK......KKKK.....',
      ],
      pal,
      0,
      oy - 2,
    );
  }
}

export function emitHeldItem(
  sink: LayerPixelSink,
  id: HeldItemId,
  opts: { isSide: boolean; isReact: boolean; headDy: number; torsoDy: number; tick: number },
): void {
  if (!id || id === 'none') return;

  if (id === 'sprout') {
    const sway = opts.tick % 2 === 0 ? 0 : 1;
    const pal = { K: '#14532d', G: '#22c55e', L: '#86efac' };
    sink.grid(
      [
        '...KK.KK...',
        '..KGLKGLK..',
        '...KKGKK...',
        '.....G.....',
      ],
      pal,
      6 + sway,
      -4 + opts.headDy,
    );
    return;
  }

  if (id === 'badge' && !opts.isSide) {
    const pal = { K: '#475569', W: '#f8fafc', B: '#38bdf8' };
    sink.grid(
      [
        'K..K',
        '.KK.',
        'KKKK',
        'KWKK',
        'KWWK',
        'KKKK',
      ],
      pal,
      10,
      14 + opts.torsoDy,
    );
    return;
  }

  if (id === 'book' && !opts.isReact) {
    const pal = { K: '#3b1f10', D: '#6e3c20', M: '#9c5a32', W: '#f8fafc', Y: '#facc15' };
    sink.grid(
      [
        'KKKKK',
        'KWWWK',
        'KMMMK',
        'KMYMK',
        'KMDMK',
        'KKKKK',
      ],
      pal,
      12,
      15 + opts.torsoDy,
    );
    return;
  }

  if (id === 'coffee' && !opts.isReact) {
    const pal = {
      K: '#292524',
      W: '#f8fafc',
      C: '#92400e',
      S: opts.tick % 2 === 0 ? '#cbd5e1' : '#e2e8f0',
    };
    const bx = opts.isSide ? 14 : 17;
    sink.grid(
      [
        '.S.S.',
        'KKKK.',
        'KWWKK',
        'KCCKK',
        'KWWK.',
        'KKKK.',
      ],
      pal,
      bx,
      15 + opts.torsoDy,
    );
    return;
  }

  if (id === 'wand') {
    const pal = {
      K: '#3b1f10',
      M: '#8c5332',
      Y: opts.tick % 2 === 0 ? '#fde047' : '#38bdf8',
      W: '#ffffff',
    };
    const bx = opts.isReact ? 18 : 17;
    const by = opts.isReact ? 8 + opts.torsoDy : 14 + opts.torsoDy;
    sink.grid(
      [
        '..Y..',
        '.YWY.',
        '..Y..',
        '.KM..',
        'KM...',
        'K....',
      ],
      pal,
      bx,
      by,
    );
  }
}

/** Crisp pixel laptop + floating holographic sparks (used when working away from a desk). */
export function emitWorkingProp(sink: LayerPixelSink, tick: number): void {
  const pulse = tick % 2 === 0;
  sink.grid(
    [
      '.KKKKKKKK.',
      'KSSSSSSSSK',
      'KSBGGGGGBK',
      'KSBBGGGBBK',
      'KKKKKKKKKK',
      '.DDDDDDDD.',
    ],
    {
      K: '#1e2433',
      S: '#94a3b8',
      D: '#475569',
      B: '#0f172a',
      G: pulse ? '#38bdf8' : '#34d399',
    },
    7,
    18,
  );
  sink.put(9 + (tick % 3), 16 - (tick % 2), pulse ? '#38bdf8' : '#a78bfa');
  sink.put(14 - (tick % 2), 16 - ((tick + 1) % 2), '#34d399');
}
