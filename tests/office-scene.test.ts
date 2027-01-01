// Pure Node tests for the office activity mapping, sprite/persona helpers and the scene
// model. No DOM and no canvas: drawCharacter is driven through a recording context.

import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import type { ActivityKind, OfficeAgent, OfficeSessionView } from '@kiro-desk/shared';
import {
  ACTIVITY_KINDS,
  POSES,
  STATIONS,
  activityKindOf,
  poseForActivity,
  stationForActivity,
  type OfficeStation,
} from '../web/src/util/officeActivity.js';
import {
  DELIVER_MS,
  MAX_SHARED_ZONES,
  MAX_STEP_MS,
  OfficeScene,
  WALK_SPEED,
  WORLD_H,
  WORLD_W,
  crispCanvasMetrics,
  selectSharedSessions,
  stationPoint,
  type SceneCharacter,
} from '../web/src/util/officeScene.js';
import {
  CHARACTER_FPS,
  SPRITE_H,
  SPRITE_HEADROOM,
  SPRITE_W,
  WALK_FPS,
  animationFrame,
  archetypeForAgent,
  characterColors,
  characterPixels,
  characterSvgRects,
  characterVisualHeight,
  drawCharacter,
  hashSeed,
  hueForSeed,
  personaForAgent,
  resolveThemePalette,
  type Persona,
} from '../web/src/util/officeSprites.js';
import {
  HAIR_SWATCHES,
  OUTFIT_SWATCHES,
  PANTS_SWATCHES,
  SKIN_PALETTES,
  makeHueShiftedRamp,
} from '../web/src/util/pixelAgent/palette.js';
import {
  CANONICAL_POSES,
  PRESET_CHARACTERS,
  composeModularPixels,
  generateAgentFromSeed,
  pixelsToSvgRects,
} from '../web/src/util/pixelAgent/compositor.js';
import {
  OFFICE_OBJECTS,
  activeReactionFor,
  addObjectEffect,
  agentClickLine,
  createInteractionState,
  hasActiveObjectEffect,
  hitTestOfficeObject,
  nextSkyMode,
  objectEffectProgress,
  pingAgent,
  stepInteractionState,
  triggerStartleWave,
} from '../web/src/util/officeInteractions.js';
import {
  DEFAULT_OFFICE_WIDTH,
  MAX_OFFICE_WIDTH,
  MIN_OFFICE_WIDTH,
  OFFICE_WIDTH_KEY,
  clampOfficeWidth,
  loadOfficeWidth,
  saveOfficeWidth,
} from '../web/src/state/panelSizes.js';

const T0 = '2026-01-01T00:00:00.000Z';
const WEB_UTIL = path.resolve(import.meta.dirname, '../web/src/util');

function agent(
  overrides: Partial<OfficeAgent> = {},
  kind: ActivityKind | null = 'thinking',
): OfficeAgent {
  const a: OfficeAgent = {
    id: 'main',
    role: 'main',
    name: 'Agent',
    status: 'running',
    createdAt: T0,
    updatedAt: T0,
    ...overrides,
  };
  if (kind !== null && !overrides.activity) {
    a.activity = { kind, label: kind, startedAt: T0, updatedAt: T0 };
  }
  return a;
}

function subagent(
  id: string,
  name: string,
  kind: ActivityKind | null = 'reading',
  overrides: Partial<OfficeAgent> = {},
): OfficeAgent {
  return agent(
    {
      id,
      role: 'subagent',
      name,
      stageName: name,
      status: 'working',
      createdAt: T0,
      ...overrides,
    },
    kind,
  );
}

function session(
  chatId: string,
  overrides: Partial<OfficeSessionView> = {},
): OfficeSessionView {
  const out: OfficeSessionView = {
    chatId,
    title: overrides.title ?? `Chat ${chatId}`,
    running: overrides.running ?? true,
    agents: overrides.agents ?? [agent({ id: 'main', role: 'main', name: 'Agent' }, 'thinking')],
  };
  if (overrides.waitingFor !== undefined) out.waitingFor = overrides.waitingFor;
  return out;
}

/** Steps until a condition holds; fails after a tick budget so nothing waits forever. */
function advance(scene: OfficeScene, done: () => boolean, maxTicks = 3000, dt = 25): number {
  for (let i = 0; i < maxTicks; i++) {
    scene.step(dt);
    if (done()) return i + 1;
  }
  assert.fail('condition was not reached within the tick budget');
}

const dist = (c: { x: number; y: number }, p: { x: number; y: number }): number =>
  Math.hypot(c.x - p.x, c.y - p.y);

describe('officeActivity', () => {
  it('maps every ActivityKind to its station and pose', () => {
    assert.equal(ACTIVITY_KINDS.length, 17);
    const expected: Record<ActivityKind, OfficeStation> = {
      thinking: 'desk',
      replying: 'desk',
      reading: 'library',
      searching: 'cabinet',
      editing: 'workbench',
      running: 'terminal',
      fetching: 'whiteboard',
      browsing: 'whiteboard',
      planning: 'planning',
      delegating: 'lead',
      waitingPermission: 'door',
      waitingChoice: 'door',
      compacting: 'archive',
      idle: 'lounge',
      done: 'lounge',
      failed: 'failed',
      stopped: 'lounge',
    };
    assert.deepEqual([...ACTIVITY_KINDS].sort(), [...Object.keys(expected)].sort());
    for (const kind of ACTIVITY_KINDS) {
      assert.equal(stationForActivity(kind), expected[kind], kind);
      assert.ok(STATIONS.includes(stationForActivity(kind)), kind);
      assert.ok(POSES.includes(poseForActivity(kind)), kind);
    }
    assert.equal(poseForActivity('thinking'), 'thinking');
    assert.equal(poseForActivity('replying'), 'typing');
    assert.equal(poseForActivity('editing'), 'editing');
    assert.equal(poseForActivity('waitingPermission'), 'waiting');
    assert.equal(poseForActivity('waitingChoice'), 'waiting');
    assert.equal(poseForActivity('done'), 'sleeping');
    assert.equal(poseForActivity('failed'), 'error');
    assert.equal(poseForActivity('stopped'), 'idle');
  });

  it('falls back to status only when there is no activity', () => {
    assert.equal(activityKindOf({ status: 'failed' }), 'failed');
    assert.equal(activityKindOf({ status: 'stopped' }), 'stopped');
    assert.equal(activityKindOf({ status: 'completed' }), 'done');
    assert.equal(activityKindOf({ status: 'waiting' }), 'waitingPermission');
    assert.equal(activityKindOf({ status: 'idle' }), 'idle');
    assert.equal(activityKindOf({ status: 'running' }), 'idle');
    assert.equal(
      activityKindOf({
        status: 'failed',
        activity: { kind: 'reading', label: 'Reading', startedAt: T0, updatedAt: T0 },
      }),
      'reading',
    );
  });
});

describe('officeSprites: personas and palette', () => {
  const main = agent({ id: 'main', role: 'main', name: 'Agent' });
  const builder = subagent('sub-1', 'office-builder');
  const validator = subagent('sub-2', 'validator');
  const documenter = subagent('sub-3', 'documenter');

  it('is deterministic for the same agent', () => {
    assert.deepEqual(personaForAgent(builder, 210), personaForAgent(builder, 210));
    assert.deepEqual(personaForAgent(main, 210), personaForAgent(main, 210));
  });

  it('derives the archetype from role, name and stageName', () => {
    assert.equal(archetypeForAgent({ role: 'main', name: 'Anything' }), 'lead');
    assert.equal(archetypeForAgent({ role: 'subagent', name: 'office-builder', stageName: 'Builder' }), 'builder');
    assert.equal(archetypeForAgent({ role: 'subagent', name: 'sub', stageName: 'Validator' }), 'validator');
    assert.equal(archetypeForAgent({ role: 'subagent', name: 'docs-writer' }), 'documenter');
    assert.equal(archetypeForAgent({ role: 'subagent', name: 'team-lead' }), 'lead');
    assert.equal(archetypeForAgent({ role: 'subagent', name: 'researcher' }), 'member');
  });

  it('shares one team hue within a session and keeps the main agent distinct', () => {
    const m = personaForAgent(main, 210);
    const b = personaForAgent(builder, 210);
    const v = personaForAgent(validator, 210);
    const d = personaForAgent(documenter, 210);
    for (const p of [m, b, v, d]) assert.equal(p.hue, 210);

    assert.equal(m.archetype, 'lead');
    assert.equal(m.isLead, true);
    assert.equal(m.accessory, 'antenna');
    assert.equal(b.archetype, 'builder');
    assert.equal(b.accessory, 'helmet');
    assert.equal(b.isLead, false);
    assert.equal(v.archetype, 'validator');
    assert.equal(v.accessory, 'glasses');
    assert.equal(d.archetype, 'documenter');
    assert.equal(d.accessory, 'book');
    assert.notEqual(m.accessory, b.accessory);

    // A subagent lead gets a tie, not the main agent's antenna.
    const subLead = personaForAgent(subagent('sub-lead', 'team-lead'), 210);
    assert.equal(subLead.archetype, 'lead');
    assert.equal(subLead.isLead, false);
    assert.equal(subLead.accessory, 'tie');

    const otherTeam = personaForAgent(builder, 30);
    assert.equal(otherTeam.hue, 30);
    assert.notEqual(otherTeam.hue, b.hue);
  });

  it('hashes seeds stably and uses no Math.random or hard-coded colours', () => {
    assert.equal(hueForSeed('abc'), hueForSeed('abc'));
    assert.ok(hueForSeed('abc') >= 0 && hueForSeed('abc') < 360);
    assert.notEqual(hashSeed('a'), hashSeed('b'));
    for (const file of [
      'officeActivity.ts',
      'officeScene.ts',
      'officeSprites.ts',
      'officeArt.ts',
      'officeInteractions.ts',
      'pixelAgent/palette.ts',
      'pixelAgent/layers.ts',
      'pixelAgent/compositor.ts',
    ]) {
      const src = fs.readFileSync(path.join(WEB_UTIL, file), 'utf8');
      // Comments may mention them; only actual calls are forbidden.
      assert.doesNotMatch(src, /\bMath\s*\.\s*random\s*\(/, file);
      assert.doesNotMatch(src, /\bDate\s*\.\s*now\s*\(/, file);
    }
    const spriteSrc = fs.readFileSync(path.join(WEB_UTIL, 'officeSprites.ts'), 'utf8');
    assert.doesNotMatch(spriteSrc, /#[0-9a-fA-F]{3,8}\b/, 'no hard-coded hex colours');
  });

  it('resolves theme tokens through the getter with fallbacks', () => {
    const values: Record<string, string> = {
      '--n4': 'rgb(1, 2, 3)',
      '--n6': 'rgb(9, 9, 9)',
      '--aurora-red': 'rgb(200, 0, 0)',
      '--frost': 'rgb(10, 20, 30)',
    };
    const palette = resolveThemePalette((name) => values[name] ?? '');
    assert.equal(palette.colors.n4, 'rgb(1, 2, 3)');
    assert.equal(palette.ink, 'rgb(9, 9, 9)');
    assert.equal(palette.error, 'rgb(200, 0, 0)');
    assert.equal(palette.colors.frost, 'rgb(10, 20, 30)');
    assert.equal(palette.body, 'rgb(1, 2, 3)');
    assert.equal(palette.live, 'rgb(10, 20, 30)');
    // --frost-teal is missing, so teal falls through to --frost.
    assert.equal(palette.colors.teal, 'rgb(10, 20, 30)');
    for (const value of Object.values(palette.colors)) assert.ok(value.length > 0);
    for (const key of [
      'body',
      'head',
      'shade',
      'ink',
      'cut',
      'live',
      'liveDeep',
      'error',
      'warn',
      'ok',
      'backdrop',
      'surface',
      'raised',
      'line',
      'faint',
      'text',
      'muted',
    ] as const) {
      assert.ok(palette[key].length > 0, key);
    }

    const empty = resolveThemePalette(() => '');
    for (const value of Object.values(empty.colors)) assert.ok(value.length > 0);
    assert.ok(empty.ink.length > 0 && empty.error.length > 0 && empty.backdrop.length > 0);
    const throwing = resolveThemePalette(() => {
      throw new Error('no theme');
    });
    assert.ok(throwing.colors.frost.length > 0);
  });
});

describe('officeSprites: geometric characters', () => {
  const personas: Persona[] = [
    personaForAgent(agent({ id: 'main', role: 'main', name: 'Agent' }), 120),
    personaForAgent(subagent('b', 'builder'), 120),
    personaForAgent(subagent('v', 'validator'), 120),
    personaForAgent(subagent('d', 'documenter'), 120),
    personaForAgent(subagent('m', 'researcher'), 120),
  ];
  const topRow = (pixels: { y: number }[]) => Math.min(...pixels.map((p) => p.y));

  it('draws every archetype and pose inside the 24x36 modular sprite box', () => {
    assert.equal(SPRITE_W, 24);
    assert.equal(SPRITE_H, 36);
    for (const persona of personas) {
      for (const pose of POSES) {
        for (const facing of ['right', 'left'] as const) {
          const pixels = characterPixels(persona, pose, 0, facing);
          assert.ok(pixels.length > 0, `${persona.archetype} ${pose}`);
          for (const p of pixels) {
            assert.ok(Number.isInteger(p.x) && Number.isInteger(p.y));
            assert.ok(p.x >= 0 && p.y >= 0 && p.x < SPRITE_W && p.y < SPRITE_H);
            assert.match(p.color, /^#[0-9a-f]{6}$/i, `${persona.archetype} ${pose} colour`);
          }
        }
      }
    }
  });

  it('changes for walk frames, facing and each accessory', () => {
    const p = personas[4]!;
    assert.notDeepEqual(
      characterPixels(p, 'walk', 0, 'right'),
      characterPixels(p, 'walk', 1, 'right'),
    );
    assert.notDeepEqual(
      characterPixels(p, 'idle', 0, 'left'),
      characterPixels(p, 'idle', 0, 'right'),
    );
    const base: Persona = { ...p, accessory: 'none' };
    const variants = (['none', 'antenna', 'helmet', 'glasses', 'book', 'tie'] as const).map(
      (accessory) => JSON.stringify(characterPixels({ ...base, accessory }, 'idle', 0, 'right')),
    );
    assert.equal(new Set(variants).size, variants.length);
  });

  it('paints each persona from the 16-bit hue-shifted palette and keeps a crew off one solid colour', () => {
    const skinMids = new Set(Object.values(SKIN_PALETTES).map((p) => p.m));
    const hairMids = new Set(HAIR_SWATCHES.map((hex) => makeHueShiftedRamp(hex).m));
    const shirtMids = new Set(OUTFIT_SWATCHES.map((hex) => makeHueShiftedRamp(hex).m));
    const pantsMids = new Set(PANTS_SWATCHES.map((hex) => makeHueShiftedRamp(hex).m));
    for (const persona of personas) {
      const c = characterColors(persona);
      assert.deepEqual(c, characterColors(persona), 'colours are stable for a persona');
      assert.ok(skinMids.has(c.skin), 'skin from the 16-bit skin palettes');
      assert.ok(hairMids.has(c.hair), 'hair from the hue-shifted hair swatches');
      assert.ok(shirtMids.has(c.shirt), 'shirt from the hue-shifted outfit swatches');
      assert.ok(pantsMids.has(c.pants), 'trousers from the hue-shifted pants swatches');
      // A persona never wears its own hair colour as a shirt, nor a shirt as hair.
      assert.notEqual(c.shirt, c.hair);
      assert.notEqual(c.shirt, c.skin);
    }
    const shirts = new Set(personas.map((persona) => characterColors(persona).shirt));
    assert.ok(shirts.size >= 3, 'a crew is not all one colour');
  });

  it('dresses the lead in headphones, the builder in a dev cap and keeps archetypes distinct', () => {
    const main = personas[0]!;
    const builder = personas[1]!;
    const validator = personas[2]!;
    const documenter = personas[3]!;
    assert.equal(main.config.headgear, 'headphones');
    assert.equal(builder.config.headgear, 'cap');
    assert.ok(
      validator.config.faceAcc === 'glasses' || validator.config.faceAcc === 'round-glasses',
    );
    assert.equal(documenter.config.heldItem, 'book');
    // Headgear sits above the 28px base crown inside the headroom band.
    assert.ok(
      topRow(characterPixels(main, 'idle', 0, 'right')) <= SPRITE_HEADROOM,
      'headphones reach above the base head crown',
    );
    assert.ok(characterVisualHeight(main) >= 28 && characterVisualHeight(main) <= SPRITE_H);
    assert.notDeepEqual(
      characterPixels(main, 'idle', 0, 'right'),
      characterPixels(builder, 'idle', 0, 'right'),
    );
  });

  it('composes all 8 pixel-agent presets, 13 canonical poses, and crisp merged SVG rects', () => {
    const presetIds = Object.keys(PRESET_CHARACTERS);
    assert.equal(presetIds.length, 8);
    for (const preset of Object.values(PRESET_CHARACTERS)) {
      for (const pose of CANONICAL_POSES) {
        const pixels = composeModularPixels(preset.config, pose, 'idle', 0);
        assert.ok(pixels.length > 50, `${preset.id} ${pose}`);
        for (const px of pixels) {
          assert.ok(px.x >= 0 && px.x < SPRITE_W && px.y >= 0 && px.y < SPRITE_H);
          assert.match(px.color, /^#[0-9a-f]{6}$/i);
        }
      }
      // Run-length SVG rect merging preserves every pixel without losing coverage.
      const basePixels = composeModularPixels(preset.config, 'idle_0', 'idle', 0);
      const rects = pixelsToSvgRects(basePixels);
      assert.ok(rects.length > 0 && rects.length < basePixels.length);
      const covered = rects.reduce((sum, r) => sum + r.w * r.h, 0);
      assert.equal(covered, basePixels.length);
    }
    // Seeded generator is deterministic and varies across seeds.
    assert.deepEqual(generateAgentFromSeed('agent-42'), generateAgentFromSeed('agent-42'));
    assert.notDeepEqual(generateAgentFromSeed('agent-42'), generateAgentFromSeed('agent-99'));
    // Character SVG rects match characterPixels coverage.
    const leadRects = characterSvgRects(personas[0]!, 'typing', 0, 'right');
    assert.equal(
      leadRects.reduce((s, r) => s + r.w * r.h, 0),
      characterPixels(personas[0]!, 'typing', 0, 'right').length,
    );
  });

  it('animates with 2-4 frame cycles that nudge whole layers inside the box', () => {
    const p = personas[1]!;
    for (const pose of ['idle', 'typing', 'reading', 'walk'] as const) {
      const frames = [0, 1, 2, 3].map((f) => JSON.stringify(characterPixels(p, pose, f, 'right')));
      const distinct = new Set(frames).size;
      assert.ok(distinct >= 2 && distinct <= 4, `${pose}: ${distinct} distinct frames`);
      // The 4th slot wraps at the cycle length: 2, 3 or 4 frames.
      const wrapped = JSON.stringify(characterPixels(p, pose, 4, 'right'));
      assert.ok(frames.includes(wrapped), `${pose} wraps within 4 frames`);
      // Every frame stays a valid sprite: no pixel escapes the 16x24 box.
      for (const f of [0, 1, 2, 3]) {
        for (const px of characterPixels(p, pose, f, 'right')) {
          assert.ok(px.x >= 0 && px.x < SPRITE_W && px.y >= 0 && px.y < SPRITE_H);
        }
      }
    }
    assert.notDeepEqual(
      characterPixels(p, 'typing', 0, 'right'),
      characterPixels(p, 'typing', 1, 'right'),
    );
    assert.notDeepEqual(
      characterPixels(p, 'reading', 0, 'right'),
      characterPixels(p, 'reading', 1, 'right'),
    );
    assert.notDeepEqual(
      characterPixels(p, 'idle', 0, 'right'),
      characterPixels(p, 'idle', 1, 'right'),
    );
  });

  it('draws through a canvas-like context anchored at the feet', () => {
    const palette = resolveThemePalette(() => '');
    const calls: { style: string; x: number; y: number; w: number; h: number }[] = [];
    let style = '';
    const ctx = {
      get fillStyle() {
        return style;
      },
      set fillStyle(value: unknown) {
        style = String(value);
      },
      fillRect(x: number, y: number, w: number, h: number) {
        calls.push({ style, x, y, w, h });
      },
    };
    const persona = personas[1]!;
    drawCharacter(
      ctx,
      { x: 100, y: 90, scale: 2, persona, pose: 'walk', frame: 1, facing: 'right' },
      palette,
    );
    const pixels = characterPixels(persona, 'walk', 1, 'right');
    assert.equal(calls.length, pixels.length);
    assert.ok(calls.length > 0);
    const originX = Math.round(100 - (SPRITE_W / 2) * 2);
    const originY = Math.round(90 - SPRITE_H * 2);
    for (const c of calls) {
      assert.ok(c.style.length > 0);
      assert.ok(Number.isInteger(c.x) && Number.isInteger(c.y));
      assert.equal(c.w, 2);
      assert.equal(c.h, 2);
      assert.ok(c.x >= originX && c.x + c.w <= originX + SPRITE_W * 2);
      assert.ok(c.y >= originY && c.y + c.h <= originY + SPRITE_H * 2);
    }
  });

  it('computes deterministic animation frames', () => {
    assert.equal(animationFrame('walk', 0), 0);
    assert.equal(animationFrame('walk', -5), 0);
    assert.equal(animationFrame('walk', Number.NaN), 0);
    assert.equal(animationFrame('walk', 1000 / WALK_FPS), 1);
    assert.equal(animationFrame('idle', 1000 / CHARACTER_FPS), 1);
    // Every cadence wraps inside its 2-4 frame cycle.
    for (const pose of POSES) {
      for (let ms = 0; ms <= 6000; ms += 37) {
        const frame = animationFrame(pose, ms);
        assert.ok(Number.isInteger(frame) && frame >= 0 && frame <= 3, `${pose} ${ms}`);
      }
    }
  });
});

describe('office geometry: crisp scaling and remembered size', () => {
  it('keeps integer device scales at 1x and 2x with no fractional CSS mapping', () => {
    const one = crispCanvasMetrics(960, 1);
    assert.deepEqual(one, { scale: 3, width: 960, height: 540, cssWidth: 960, cssHeight: 540 });
    const two = crispCanvasMetrics(960, 2);
    assert.deepEqual(two, { scale: 6, width: 1920, height: 1080, cssWidth: 960, cssHeight: 540 });
    assert.equal(one.width % WORLD_W, 0);
    assert.equal(one.height % WORLD_H, 0);
    assert.equal(two.width % WORLD_W, 0);
    assert.equal(two.height % WORLD_H, 0);
    for (const [css, dpr] of [
      [640, 1],
      [640, 2],
      [1280, 1],
      [1280, 2],
      [700, 1],
      [744, 1.5],
      [320, 3],
    ] as const) {
      const m = crispCanvasMetrics(css, dpr);
      assert.ok(Number.isInteger(m.scale) && m.scale >= 1, `${css}@${dpr}`);
      assert.equal(m.width, WORLD_W * m.scale);
      assert.equal(m.height, WORLD_H * m.scale);
      assert.ok(Math.abs(m.cssWidth * dpr - m.width) < 1e-9, `${css}@${dpr} css mapping`);
      assert.ok(m.cssWidth <= css + 1e-9, `${css}@${dpr} never overflows`);
    }
    // Invalid inputs fall back safely.
    const fallback = crispCanvasMetrics(Number.NaN, 0);
    assert.equal(fallback.scale, 1);
    assert.equal(fallback.cssWidth, WORLD_W);
  });

  it('clamps the office width to a comfortable minimum and a sane maximum', () => {
    assert.equal(clampOfficeWidth(10), MIN_OFFICE_WIDTH);
    assert.equal(clampOfficeWidth(9999), MAX_OFFICE_WIDTH);
    assert.equal(clampOfficeWidth(Number.NaN), DEFAULT_OFFICE_WIDTH);
    assert.equal(clampOfficeWidth(700), 700);
    // Viewport clamping never drops below the minimum.
    assert.equal(clampOfficeWidth(900, 1400, 260), 900);
    assert.equal(clampOfficeWidth(1500, 2000, 260), MAX_OFFICE_WIDTH);
    assert.equal(clampOfficeWidth(900, 500, 0), MIN_OFFICE_WIDTH);
  });

  it('remembers the size in localStorage and survives bad or blocked storage', () => {
    const key = OFFICE_WIDTH_KEY;
    const store = new Map<string, string>();
    const previous = (globalThis as { localStorage?: unknown }).localStorage;
    const stub = {
      getItem: (name: string) => (store.has(name) ? store.get(name)! : null),
      setItem: (name: string, value: string) => {
        store.set(name, String(value));
      },
    };
    (globalThis as { localStorage?: unknown }).localStorage = stub;
    try {
      assert.equal(loadOfficeWidth(), DEFAULT_OFFICE_WIDTH);
      saveOfficeWidth(700);
      assert.equal(store.get(key), '700');
      assert.equal(loadOfficeWidth(), 700);
      saveOfficeWidth(9999);
      assert.equal(store.get(key), String(MAX_OFFICE_WIDTH));
      assert.equal(loadOfficeWidth(), MAX_OFFICE_WIDTH);
      store.set(key, 'not-a-number');
      assert.equal(loadOfficeWidth(), DEFAULT_OFFICE_WIDTH);

      (globalThis as { localStorage?: unknown }).localStorage = {
        getItem: () => {
          throw new Error('blocked');
        },
        setItem: () => {
          throw new Error('blocked');
        },
      };
      assert.equal(loadOfficeWidth(), DEFAULT_OFFICE_WIDTH);
      assert.doesNotThrow(() => saveOfficeWidth(800));
    } finally {
      if (previous === undefined) {
        delete (globalThis as { localStorage?: unknown }).localStorage;
      } else {
        (globalThis as { localStorage?: unknown }).localStorage = previous;
      }
    }
  });
});

describe('OfficeScene: session mode', () => {
  const newScene = (): { scene: OfficeScene; zone: ReturnType<OfficeScene['getZones']>[number] } => {
    const scene = new OfficeScene('session');
    return { scene, zone: scene.getZones()[0]! };
  };

  it('places the main agent at its station without walking', () => {
    const { scene, zone } = newScene();
    scene.setAgents([agent({ id: 'main', role: 'main', name: 'Agent' }, 'thinking')]);
    const chars = scene.getCharacters();
    assert.equal(chars.length, 1);
    const main = chars[0]!;
    assert.equal(main.id, 'main');
    assert.equal(main.present, true);
    assert.equal(main.zoneIndex, 0);
    assert.equal(main.state, 'acting');
    assert.equal(main.station, 'desk');
    assert.equal(main.pose, 'thinking');
    assert.equal(main.walking, false);
    assert.ok(main.x >= 0 && main.x <= WORLD_W && main.y >= 0 && main.y <= WORLD_H);
    assert.ok(dist(main, stationPoint(zone, 'desk')) < 1);
    assert.equal(scene.step(16), false);
    assert.deepEqual(scene.getSummary(), { visibleSessions: 1, totalSessions: 1 });
    assert.equal(scene.zoneAt(5, 5)?.index, 0);
    assert.equal(scene.zoneAt(-1, 5), null);
  });

  it('keeps existing characters in place when a subagent is added', () => {
    const { scene, zone } = newScene();
    const main = agent({ id: 'main' }, 'thinking');
    scene.setAgents([main]);
    const mainCh = scene.getCharacters().find((c) => c.id === 'main')!;
    const pos = { x: mainCh.x, y: mainCh.y };
    const station = mainCh.station;

    const sub = subagent('sub-1', 'builder', 'reading');
    scene.setAgents([main, sub]);
    assert.equal(mainCh.x, pos.x);
    assert.equal(mainCh.y, pos.y);
    assert.equal(mainCh.station, station);
    assert.equal(mainCh.pose, 'thinking');

    const subCh = scene.getCharacters().find((c) => c.id === 'sub-1')!;
    assert.equal(subCh.present, true);
    assert.equal(subCh.zoneIndex, 0);
    assert.equal(subCh.walking, true);
    assert.equal(subCh.pose, 'walk');
    assert.ok(dist(subCh, stationPoint(zone, 'door')) < 1, 'enters at the door');

    advance(scene, () => subCh.state === 'acting');
    assert.equal(subCh.station, 'library');
    assert.equal(subCh.pose, 'reading');
    assert.equal(subCh.walking, false);
    assert.ok(dist(subCh, stationPoint(zone, 'library')) < 1);
    // Main stayed seated the whole time.
    assert.equal(mainCh.x, pos.x);
    assert.equal(mainCh.y, pos.y);
  });

  it('walks to the new station on activity change via a bounded path', () => {
    const { scene, zone } = newScene();
    const main = agent({ id: 'main' }, 'thinking');
    scene.setAgents([main]);
    const ch = scene.getCharacters()[0]!;

    scene.setAgents([agent({ id: 'main' }, 'reading')]);
    assert.equal(ch.station, 'library');
    assert.equal(ch.state, 'toStation');
    assert.equal(ch.pose, 'walk');
    assert.equal(ch.walking, true);

    let prev = { x: ch.x, y: ch.y };
    let ticks = 0;
    while (ch.state !== 'acting' && ticks < 3000) {
      assert.equal(scene.step(20), true);
      const moved = Math.hypot(ch.x - prev.x, ch.y - prev.y);
      assert.ok(moved <= (WALK_SPEED * 20) / 1000 + 1e-6, `moved ${moved} in one tick`);
      assert.ok(ch.x >= 0 && ch.x <= WORLD_W && ch.y >= 0 && ch.y <= WORLD_H);
      prev = { x: ch.x, y: ch.y };
      ticks++;
    }
    assert.ok(ticks < 3000, 'arrived within the tick budget');
    assert.equal(ch.state, 'acting');
    assert.equal(ch.station, 'library');
    assert.equal(ch.pose, 'reading');
    assert.equal(ch.walking, false);
    assert.ok(dist(ch, stationPoint(zone, 'library')) < 0.01);
    assert.equal(scene.step(20), false);
  });

  it('clamps large deltas and ignores non-finite deltas', () => {
    const { scene } = newScene();
    scene.setAgents([agent({ id: 'main' }, 'thinking')]);
    const ch = scene.getCharacters()[0]!;
    scene.setAgents([agent({ id: 'main' }, 'running')]);
    const start = { x: ch.x, y: ch.y };
    assert.equal(scene.step(Number.NaN), true, 'still animating');
    assert.equal(ch.x, start.x);
    assert.equal(ch.y, start.y);
    scene.step(1_000_000);
    const moved = Math.hypot(ch.x - start.x, ch.y - start.y);
    assert.ok(moved <= (WALK_SPEED * MAX_STEP_MS) / 1000 + 1e-6, `moved ${moved}`);
  });

  it('queues for a single-capacity station and promotes the next agent', () => {
    const { scene, zone } = newScene();
    const main = agent({ id: 'main' }, 'thinking');
    const sub = subagent('sub-1', 'builder', 'reading');
    scene.setAgents([main, sub]);
    const subCh = scene.getCharacters().find((c) => c.id === 'sub-1')!;
    const mainCh = scene.getCharacters().find((c) => c.id === 'main')!;
    advance(scene, () => subCh.state === 'acting');
    assert.equal(subCh.station, 'library');
    const library = stationPoint(zone, 'library');
    assert.ok(dist(subCh, library) < 0.01);

    // Main now also wants the library: one slot, so it queues nearby.
    const mainReading = agent({ id: 'main' }, 'reading');
    const subReading = subagent('sub-1', 'builder', 'reading');
    scene.setAgents([mainReading, subReading]);
    assert.equal(subCh.station, 'library');
    advance(scene, () => mainCh.state === 'queued');
    assert.equal(mainCh.station, 'library');
    assert.ok(dist(mainCh, library) > 1, 'does not overlap the station slot');
    assert.ok(dist(mainCh, subCh) > 1, 'does not overlap the occupant');
    const atStation = scene
      .getCharacters()
      .filter((c) => c.present && dist(c, library) < 2);
    assert.equal(atStation.length, 1);

    // The subagent leaves for the desk: the queued main is promoted and walks in.
    scene.setAgents([mainReading, subagent('sub-1', 'builder', 'thinking')]);
    assert.equal(mainCh.station, 'library');
    assert.notEqual(mainCh.state, 'queued');
    let prev = { x: mainCh.x, y: mainCh.y };
    let ticks = 0;
    while (mainCh.state !== 'acting' && ticks < 3000) {
      scene.step(20);
      assert.ok(
        Math.hypot(mainCh.x - prev.x, mainCh.y - prev.y) <= (WALK_SPEED * 20) / 1000 + 1e-6,
        'promoted agent walks rather than teleports',
      );
      prev = { x: mainCh.x, y: mainCh.y };
      ticks++;
    }
    assert.equal(mainCh.state, 'acting');
    assert.ok(dist(mainCh, library) < 0.01);
    advance(scene, () => subCh.state === 'acting');
    assert.equal(subCh.station, 'desk');
    assert.equal(subCh.pose, 'thinking');
  });

  for (const status of ['completed', 'failed', 'stopped'] as const) {
    it(`returns a ${status} subagent to the lead desk, then hides it`, () => {
      const { scene, zone } = newScene();
      const main = agent({ id: 'main' }, 'thinking');
      const sub = subagent('sub-1', 'builder', 'reading');
      scene.setAgents([main, sub]);
      const mainCh = scene.getCharacters().find((c) => c.id === 'main')!;
      const mainPos = { x: mainCh.x, y: mainCh.y };
      const subCh = scene.getCharacters().find((c) => c.id === 'sub-1')!;
      advance(scene, () => subCh.state === 'acting');

      const kind =
        status === 'completed' ? 'done' : status === 'failed' ? 'failed' : 'stopped';
      scene.setAgents([main, subagent('sub-1', 'builder', kind, { status })]);
      assert.equal(subCh.state, 'returning');
      assert.equal(subCh.station, null);
      assert.equal(subCh.walking, true);

      advance(scene, () => subCh.state === 'delivering');
      const lead = stationPoint(zone, 'lead');
      assert.ok(dist(subCh, lead) < 20, 'delivers at the lead desk');
      assert.equal(subCh.present, true);

      // Delivering pauses for a deterministic beat, then it walks out and hides.
      let seenDelivering = 0;
      for (let i = 0; i < 100; i++) {
        scene.step(25);
        if (subCh.state === 'delivering') seenDelivering++;
        if (subCh.state === 'gone') break;
      }
      assert.ok(seenDelivering > 0, 'paused to deliver');
      advance(scene, () => subCh.state === 'gone');
      assert.equal(subCh.present, false);
      assert.equal(mainCh.x, mainPos.x);
      assert.equal(mainCh.y, mainPos.y);

      // A later snapshot that still lists the finished subagent must not resurrect it.
      scene.setAgents([main, subagent('sub-1', 'builder', kind, { status })]);
      for (let i = 0; i < 20; i++) scene.step(25);
      assert.equal(subCh.present, false);
      assert.ok(DELIVER_MS >= 100, 'delivery pause is measurable');
    });
  }

  it('walks a removed agent out and hides it', () => {
    const { scene, zone } = newScene();
    const main = agent({ id: 'main' }, 'thinking');
    const sub = subagent('sub-1', 'builder', 'reading');
    scene.setAgents([main, sub]);
    const subCh = scene.getCharacters().find((c) => c.id === 'sub-1')!;
    advance(scene, () => subCh.state === 'acting');

    scene.setAgents([main]);
    assert.equal(subCh.state, 'leaving');
    advance(scene, () => subCh.state === 'gone');
    assert.equal(subCh.present, false);
    assert.ok(dist(subCh, stationPoint(zone, 'door')) < 0.01);
    // Main keeps working.
    const mainCh = scene.getCharacters().find((c) => c.id === 'main')!;
    assert.equal(mainCh.present, true);
    assert.equal(mainCh.state, 'acting');
  });

  it('hit-tests characters on logical coordinates', () => {
    const { scene } = newScene();
    scene.setAgents([agent({ id: 'main' }, 'thinking')]);
    const ch = scene.getCharacters()[0]!;
    assert.equal(scene.hitTestCharacter(ch.x, ch.y - 8), ch);
    assert.equal(scene.hitTestCharacter(ch.x, ch.y), ch);
    assert.equal(scene.hitTestCharacter(ch.x + 40, ch.y), null);
    assert.equal(scene.hitTestCharacter(ch.x, ch.y - 40), null);
  });

  it('is deterministic for identical inputs', () => {
    const run = (): { id: string; x: number; y: number; pose: string; state: string }[] => {
      const scene = new OfficeScene('session');
      scene.setAgents([
        agent({ id: 'main' }, 'thinking'),
        subagent('sub-1', 'builder', 'reading'),
      ]);
      for (let i = 0; i < 80; i++) scene.step(25);
      return scene.getCharacters().map((c: SceneCharacter) => ({
        id: c.id,
        x: c.x,
        y: c.y,
        pose: c.pose,
        state: c.state,
      }));
    };
    assert.deepEqual(run(), run());
  });
});

describe('OfficeScene: shared mode', () => {
  it('caps selection at 12 zones, prioritising waiting then running', () => {
    const sessions: OfficeSessionView[] = [];
    for (let i = 0; i < 10; i++) {
      sessions.push(session(`s${String(i).padStart(2, '0')}`, { running: false }));
    }
    sessions.push(session('s10', { running: true }));
    sessions.push(session('s11', { running: true }));
    sessions.push(session('s12', { running: false, waitingFor: 'permission' }));
    sessions.push(session('s13', { running: true, waitingFor: 'choice' }));

    const { visible, total } = selectSharedSessions(sessions);
    assert.equal(total, 14);
    assert.equal(visible.length, MAX_SHARED_ZONES);
    assert.deepEqual(
      visible.map((s) => s.chatId),
      ['s00', 's01', 's02', 's03', 's04', 's05', 's06', 's07', 's10', 's11', 's12', 's13'],
    );
    assert.ok(visible.some((s) => s.waitingFor === 'permission'));
    assert.ok(visible.some((s) => s.waitingFor === 'choice'));

    const orderBefore = sessions.map((s) => s.chatId);
    assert.deepEqual(
      selectSharedSessions(sessions).visible.map((s) => s.chatId),
      visible.map((s) => s.chatId),
    );
    assert.deepEqual(
      sessions.map((s) => s.chatId),
      orderBefore,
      'input order is untouched',
    );
  });

  it('assigns stable zones per session and keeps them across updates', () => {
    const scene = new OfficeScene('shared');
    const s1 = session('chat-a');
    const s2 = session('chat-b');
    const s3 = session('chat-c');
    scene.setSessions([s3, s1, s2]);

    const zones = scene.getZones();
    assert.deepEqual(zones.map((z) => z.sessionId), ['chat-a', 'chat-b', 'chat-c']);
    assert.deepEqual(zones.map((z) => z.index), [0, 1, 2]);
    for (const zone of zones) {
      assert.ok(zone.x >= 0 && zone.y >= 0);
      assert.ok(zone.x + zone.width <= WORLD_W && zone.y + zone.height <= WORLD_H);
      assert.equal(zone.hue, hueForSeed(zone.sessionId));
      assert.equal(zone.colorSeed, zone.sessionId);
      assert.equal(zone.title, `Chat ${zone.sessionId}`);
    }
    assert.equal(scene.zoneAt(zones[1]!.x + 1, zones[1]!.y + 1)?.sessionId, 'chat-b');
    const before = new Map(zones.map((z) => [z.sessionId, { ...z }]));

    // A new session sorting first gets the next free slot; existing zones stay put.
    const s0 = session('chat-0');
    scene.setSessions([s0, s1, s2, s3]);
    for (const zone of scene.getZones()) {
      const old = before.get(zone.sessionId);
      if (old) {
        assert.equal(zone.index, old.index);
        assert.equal(zone.x, old.x);
        assert.equal(zone.y, old.y);
      }
    }
    const z0 = scene.getZones().find((z) => z.sessionId === 'chat-0')!;
    assert.equal(z0.index, 3);
    assert.deepEqual(scene.getSummary(), { visibleSessions: 4, totalSessions: 4 });

    // Changing agents inside sessions does not move any zone.
    const zonesBefore = scene.getZones().map((z) => ({ ...z }));
    scene.setSessions([
      session('chat-0', { agents: [agent({ id: 'main' }, 'reading')] }),
      session('chat-a', { agents: [agent({ id: 'main' }, 'editing')] }),
      s2,
      s3,
    ]);
    assert.deepEqual(scene.getZones().map((z) => ({ ...z })), zonesBefore);

    // Removing a session removes its zone and characters; the rest stay.
    scene.setSessions([s0, s1, s3]);
    assert.deepEqual(
      scene.getZones().map((z) => z.sessionId).sort(),
      ['chat-0', 'chat-a', 'chat-c'],
    );
    assert.ok(!scene.getCharacters().some((c) => c.id.startsWith('chat-b:')));
    assert.ok(scene.getCharacters().some((c) => c.id === 'chat-a:main'));
    assert.deepEqual(scene.getSummary(), { visibleSessions: 3, totalSessions: 3 });
  });

  it('reports visible and total session counts for the caption', () => {
    const scene = new OfficeScene('shared');
    const sessions: OfficeSessionView[] = [];
    for (let i = 0; i < 14; i++) {
      sessions.push(session(`c${String(i).padStart(2, '0')}`, { running: i < 12 }));
    }
    scene.setSessions(sessions);
    assert.deepEqual(scene.getSummary(), { visibleSessions: 12, totalSessions: 14 });
    assert.equal(scene.getZones().length, 12);

    // A waiting session displaces the lowest-priority visible one.
    const updated = sessions.map((s, i) =>
      i === 13 ? { ...s, waitingFor: 'permission' as const } : s,
    );
    scene.setSessions(updated);
    assert.deepEqual(scene.getSummary(), { visibleSessions: 12, totalSessions: 14 });
    assert.ok(scene.getZones().some((z) => z.sessionId === 'c13'));
    assert.ok(!scene.getZones().some((z) => z.sessionId === 'c11'));

    scene.setSessions(updated.slice(0, 3));
    assert.deepEqual(scene.getSummary(), { visibleSessions: 3, totalSessions: 3 });
    assert.equal(scene.getZones().length, 3);
  });

  it('keeps each session\u2019s agents in their own zone without cross-session queues', () => {
    const scene = new OfficeScene('shared');
    const s1 = session('chat-a', {
      agents: [
        agent({ id: 'main', role: 'main', name: 'Agent' }, 'thinking'),
        subagent('sub-1', 'builder', 'reading'),
      ],
    });
    const s2 = session('chat-b', {
      agents: [
        agent({ id: 'main', role: 'main', name: 'Agent' }, 'thinking'),
        subagent('sub-1', 'validator', 'reading'),
      ],
    });
    scene.setSessions([s1, s2]);
    const zones = scene.getZones();
    advance(scene, () => scene.getCharacters().every((c) => c.state === 'acting'));

    const chars = scene.getCharacters();
    assert.equal(chars.length, 4);
    for (const ch of chars) {
      const zone = zones.find((z) => z.index === ch.zoneIndex);
      assert.ok(zone, `${ch.id} has a zone`);
      assert.ok(ch.x >= zone.x && ch.x <= zone.x + zone.width, `${ch.id} x stays in zone`);
      assert.ok(ch.y >= zone.y && ch.y <= zone.y + zone.height, `${ch.id} y stays in zone`);
    }

    // Both subagents read in their own zone's library: they act, they do not queue.
    const subs = chars.filter((c) => c.agent.role === 'subagent');
    assert.equal(subs.length, 2);
    for (const sub of subs) {
      assert.equal(sub.state, 'acting');
      assert.equal(sub.station, 'library');
    }
    assert.notEqual(subs[0]!.zoneIndex, subs[1]!.zoneIndex);
    const subZones = subs.map((s) => zones.find((z) => z.index === s.zoneIndex)!);
    assert.ok(
      dist(subs[0]!, stationPoint(subZones[0]!, 'library')) < 0.01 &&
        dist(subs[1]!, stationPoint(subZones[1]!, 'library')) < 0.01,
    );

    // Team hue comes from the zone, shared by the main agent and its subagent.
    const mains = chars.filter((c) => c.agent.role === 'main');
    assert.equal(mains.length, 2);
    for (const main of mains) {
      const zone = zones.find((z) => z.index === main.zoneIndex)!;
      const sub = subs.find((s) => s.zoneIndex === main.zoneIndex)!;
      assert.equal(main.persona.hue, zone.hue);
      assert.equal(sub.persona.hue, zone.hue);
    }
    assert.notEqual(mains[0]!.persona.hue, mains[1]!.persona.hue);

    // Reassigning activity makes agents walk to other stations, still inside their zone.
    const reading = (a: OfficeAgent): OfficeAgent => ({
      ...a,
      activity: { kind: 'reading', label: 'Reading', startedAt: T0, updatedAt: T0 },
    });
    const editing = (a: OfficeAgent): OfficeAgent => ({
      ...a,
      activity: { kind: 'editing', label: 'Editing', startedAt: T0, updatedAt: T0 },
    });
    scene.setSessions([
      { ...s1, agents: [reading(s1.agents[0]!), s1.agents[1]!] },
      { ...s2, agents: [editing(s2.agents[0]!), s2.agents[1]!] },
    ]);
    for (let tick = 0; tick < 400; tick++) {
      scene.step(25);
      for (const ch of scene.getCharacters()) {
        const zone = zones.find((z) => z.index === ch.zoneIndex)!;
        assert.ok(ch.x >= zone.x && ch.x <= zone.x + zone.width, `${ch.id} x stays in zone`);
        assert.ok(ch.y >= zone.y && ch.y <= zone.y + zone.height, `${ch.id} y stays in zone`);
      }
    }
  });
});

describe('officeInteractions', () => {
  it('hit-tests all 8 interactive office objects and cycles sky lighting', () => {
    assert.equal(OFFICE_OBJECTS.length, 8);
    for (const obj of OFFICE_OBJECTS) {
      const hit = hitTestOfficeObject(obj.x + obj.w / 2, obj.y + obj.h / 2);
      assert.equal(hit?.id, obj.id);
    }
    assert.equal(hitTestOfficeObject(150, 115), null);
    assert.equal(nextSkyMode('dusk'), 'night');
    assert.equal(nextSkyMode('night'), 'day');
    assert.equal(nextSkyMode('day'), 'dusk');
  });

  it('triggers staggered startle waves, status-aware agent pings, and decaying object effects', () => {
    const state = createInteractionState();
    triggerStartleWave(state, ['main', 'sub-1'], true);
    assert.equal(hasActiveObjectEffect(state, 'door'), true);
    // Startle has a brief stagger delay before becoming active.
    assert.equal(activeReactionFor(state, 'main'), null);
    stepInteractionState(state, 100);
    assert.equal(activeReactionFor(state, 'main')?.text, '!');
    assert.ok(objectEffectProgress(state, 'door') > 0);

    const a = agent({ id: 'main' }, 'editing');
    const line1 = pingAgent(state, a);
    const line2 = pingAgent(state, a);
    assert.ok(line1.length > 0 && line2.length > 0);
    assert.notEqual(line1, line2);
    assert.equal(activeReactionFor(state, 'main')?.kind, 'ping');
    assert.equal(agentClickLine(agent({ id: 'x' }, 'waitingPermission'), 0), 'Waiting for your OK in chat!');

    addObjectEffect(state, 'server', 500);
    assert.equal(hasActiveObjectEffect(state, 'server'), true);
    for (let i = 0; i < 6; i++) stepInteractionState(state, 100);
    assert.equal(hasActiveObjectEffect(state, 'server'), false);
  });
});
