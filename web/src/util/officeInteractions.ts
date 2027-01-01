// Pure, deterministic interactive office helpers for Session Office mode:
// interactive room objects, status-aware agent ping dialogues, entrance startle wave (!),
// and Day / Dusk / Night sky cycling. No DOM, no Math.random, no Date.now.

import type { OfficeAgent } from '@kiro-desk/shared';
import { activityKindOf } from './officeActivity.js';
import type { SkyMode } from './officeArt.js';

export type InteractiveObjectId =
  | 'door'
  | 'window'
  | 'whiteboard'
  | 'espresso'
  | 'cooler'
  | 'fridge'
  | 'server'
  | 'bookcase';

export interface InteractiveObjectDef {
  readonly id: InteractiveObjectId;
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  readonly name: string;
  readonly hint: string;
  readonly toast: string;
}

export const OFFICE_OBJECTS: readonly InteractiveObjectDef[] = [
  {
    id: 'door',
    x: 11,
    y: 5,
    w: 28,
    h: 35,
    name: 'Office Door',
    hint: 'Click to knock',
    toast: 'Knock knock! The crew looks up.',
  },
  {
    id: 'window',
    x: 81,
    y: 6,
    w: 76,
    h: 24,
    name: 'Panoramic Window',
    hint: 'Click to cycle Day / Dusk / Night',
    toast: 'Switched window lighting.',
  },
  {
    id: 'whiteboard',
    x: 169,
    y: 7,
    w: 86,
    h: 22,
    name: 'Whiteboard & Kanban',
    hint: 'Click to check sprint notes',
    toast: 'Sprint board checked — everything on track.',
  },
  {
    id: 'espresso',
    x: 18,
    y: 143,
    w: 18,
    h: 18,
    name: 'Espresso Machine',
    hint: 'Click to brew fresh espresso',
    toast: 'Fresh espresso brewing in the Pantry!',
  },
  {
    id: 'cooler',
    x: 9,
    y: 125,
    w: 15,
    h: 26,
    name: 'Water Cooler',
    hint: 'Click for a hydration check',
    toast: 'Glug glug! Reminder to stay hydrated.',
  },
  {
    id: 'fridge',
    x: 93,
    y: 148,
    w: 19,
    h: 24,
    name: 'Mini Fridge',
    hint: 'Click to peek inside',
    toast: 'Stocked with cold brew, matcha, and snacks!',
  },
  {
    id: 'server',
    x: 288,
    y: 35,
    w: 20,
    h: 31,
    name: 'Server Rack',
    hint: 'Click to flash LED diagnostics',
    toast: 'Running rack LED diagnostics — all green!',
  },
  {
    id: 'bookcase',
    x: 181,
    y: 120,
    w: 26,
    h: 27,
    name: 'Lounge Bookcase',
    hint: 'Click to browse the shelf',
    toast: 'Reference docs and classic engineering books.',
  },
];

export interface OfficeHoverTarget {
  readonly kind: 'agent' | 'object';
  readonly id: string;
}

export interface ObjectEffect {
  readonly id: InteractiveObjectId;
  remainingMs: number;
  readonly durationMs: number;
}

export interface AgentReaction {
  readonly kind: 'startle' | 'ping';
  readonly text: string;
  delayMs: number;
  remainingMs: number;
}

export interface OfficeInteractionState {
  sky: SkyMode;
  hover: OfficeHoverTarget | null;
  effects: ObjectEffect[];
  reactions: Map<string, AgentReaction>;
  clickCounts: Map<string, number>;
}

const SKY_ORDER: readonly SkyMode[] = ['dusk', 'night', 'day'];

export function nextSkyMode(current: SkyMode): SkyMode {
  const idx = SKY_ORDER.indexOf(current);
  return SKY_ORDER[(idx + 1) % SKY_ORDER.length]!;
}

export function createInteractionState(): OfficeInteractionState {
  return {
    sky: 'dusk',
    hover: null,
    effects: [],
    reactions: new Map(),
    clickCounts: new Map(),
  };
}

export function hitTestOfficeObject(x: number, y: number): InteractiveObjectDef | null {
  for (const obj of OFFICE_OBJECTS) {
    if (x >= obj.x && x <= obj.x + obj.w && y >= obj.y && y <= obj.y + obj.h) {
      return obj;
    }
  }
  return null;
}

export function addObjectEffect(
  state: OfficeInteractionState,
  id: InteractiveObjectId,
  durationMs: number,
): void {
  state.effects = state.effects.filter((e) => e.id !== id);
  state.effects.push({ id, remainingMs: durationMs, durationMs });
}

export function hasActiveObjectEffect(
  state: OfficeInteractionState | undefined,
  id: InteractiveObjectId,
): boolean {
  if (!state) return false;
  return state.effects.some((e) => e.id === id && e.remainingMs > 0);
}

export function objectEffectProgress(
  state: OfficeInteractionState | undefined,
  id: InteractiveObjectId,
): number {
  if (!state) return 0;
  const fx = state.effects.find((e) => e.id === id);
  if (!fx || fx.durationMs <= 0) return 0;
  return Math.max(0, Math.min(1, 1 - fx.remainingMs / fx.durationMs));
}

export function triggerStartleWave(
  state: OfficeInteractionState,
  agentIds: readonly string[],
  withDoorEffect = false,
): void {
  if (withDoorEffect) addObjectEffect(state, 'door', 1400);
  agentIds.forEach((id, idx) => {
    state.reactions.set(id, {
      kind: 'startle',
      text: '!',
      delayMs: 80 + idx * 80,
      remainingMs: 1300,
    });
  });
}

/** Status-aware friendly responses when the user clicks an agent on the office floor. */
export function agentClickLine(agent: OfficeAgent, clickCount: number): string {
  const kind = activityKindOf(agent);
  const idx = Math.abs(Math.trunc(clickCount));
  let pool: readonly string[];

  switch (kind) {
    case 'thinking':
    case 'planning':
      pool = ['Thinking it through…', 'Working out the next step!', 'Hi! Almost have a plan.'];
      break;
    case 'replying':
    case 'editing':
      pool = ['Hands on the keyboard!', 'Writing changes right now.', 'Hi! Shipping this edit.'];
      break;
    case 'reading':
    case 'searching':
    case 'browsing':
    case 'fetching':
      pool = ['Digging through the files…', 'Hi! Checking the context.', 'Almost found what I need.'];
      break;
    case 'running':
      pool = ['Running a command now!', 'Watching the terminal output.', 'Hi! Checks are running.'];
      break;
    case 'waitingPermission':
    case 'waitingChoice':
      pool = ['Waiting for your OK in chat!', 'Need your input to continue.'];
      break;
    case 'failed':
      pool = ['Hit a snag — check the chat.', 'Ready to retry whenever you are.'];
      break;
    case 'delegating':
      pool = ['Coordinating with the crew!', 'Hi! Handing off a subtask.'];
      break;
    case 'done':
      pool = ['All done here!', 'Task wrapped up cleanly.', 'Ready for the next one!'];
      break;
    case 'idle':
    case 'stopped':
    default:
      pool = ['Hi there! Ready when you are.', 'Standing by for your prompt!', 'Need a hand with anything?'];
      break;
  }

  return pool[idx % pool.length]!;
}

export function pingAgent(state: OfficeInteractionState, agent: OfficeAgent): string {
  const count = state.clickCounts.get(agent.id) ?? 0;
  state.clickCounts.set(agent.id, count + 1);
  const text = agentClickLine(agent, count);
  state.reactions.set(agent.id, {
    kind: 'ping',
    text,
    delayMs: 0,
    remainingMs: 2800,
  });
  return text;
}

/** Advance interaction timers; returns true while any effect or reaction is active. */
export function stepInteractionState(state: OfficeInteractionState, deltaMs: number): boolean {
  if (!Number.isFinite(deltaMs) || deltaMs <= 0) return hasActiveInteractions(state);
  const dt = Math.min(deltaMs, 100);

  for (const fx of state.effects) fx.remainingMs -= dt;
  state.effects = state.effects.filter((fx) => fx.remainingMs > 0);

  for (const [id, r] of [...state.reactions]) {
    if (r.delayMs > 0) {
      r.delayMs = Math.max(0, r.delayMs - dt);
    } else {
      r.remainingMs -= dt;
      if (r.remainingMs <= 0) state.reactions.delete(id);
    }
  }
  return hasActiveInteractions(state);
}

export function hasActiveInteractions(state: OfficeInteractionState): boolean {
  return state.effects.length > 0 || state.reactions.size > 0;
}

/** Active reaction for an agent (only once its staggered delay has elapsed). */
export function activeReactionFor(
  state: OfficeInteractionState | undefined,
  agentId: string,
): AgentReaction | null {
  if (!state) return null;
  const r = state.reactions.get(agentId);
  if (!r || r.delayMs > 0 || r.remainingMs <= 0) return null;
  return r;
}
