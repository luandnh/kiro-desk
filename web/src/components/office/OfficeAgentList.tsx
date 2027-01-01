import { useMemo } from 'react';
import { Link } from 'react-router';
import type { OfficeAgent, OfficeSessionView } from '@kiro-desk/shared';
import { activityKindOf, poseForActivity } from '../../util/officeActivity.js';
import {
  SPRITE_H,
  SPRITE_W,
  archetypeForAgent,
  characterSvgRects,
  hueForSeed,
  personaForAgent,
  type Archetype,
} from '../../util/officeSprites.js';

export type OfficeAgentTone = 'running' | 'waiting' | 'failed' | 'done' | 'idle';

/** The activity label shown in the accessible text lists: the reported phrase, else a status fallback. */
export function agentActivityLabel(agent: OfficeAgent): string {
  const label = agent.activity?.label?.trim();
  if (label) return label;
  switch (agent.status) {
    case 'pending':
    case 'working':
    case 'running':
      return 'Working';
    case 'waiting':
      return 'Waiting';
    case 'completed':
      return 'Done';
    case 'failed':
      return 'Failed';
    case 'stopped':
      return 'Stopped';
    case 'idle':
    default:
      return 'Idle';
  }
}

export function agentActivityTone(agent: OfficeAgent): OfficeAgentTone {
  const kind = activityKindOf(agent);
  switch (kind) {
    case 'waitingPermission':
    case 'waitingChoice':
      return 'waiting';
    case 'failed':
      return 'failed';
    case 'done':
      return 'done';
    case 'idle':
    case 'stopped':
      return 'idle';
    default:
      return 'running';
  }
}

const ROLE_LABEL: Record<Archetype, string> = {
  lead: 'Lead',
  builder: 'Builder',
  validator: 'Validator',
  documenter: 'Documenter',
  member: 'Agent',
};

/** Crisp pixel-vector miniature of the agent's modular chibi sprite, matching the canvas. */
function OfficeAgentAvatar({ agent, zoneHue }: { agent: OfficeAgent; zoneHue?: number }) {
  const pose = poseForActivity(activityKindOf(agent));
  const rects = useMemo(() => {
    const persona = personaForAgent(agent, zoneHue);
    return characterSvgRects(persona, pose, 0, 'right');
  }, [agent.id, agent.role, agent.name, agent.stageName, zoneHue, pose]);

  return (
    <span className="office-agent-avatar-wrap" aria-hidden="true">
      <svg
        className="office-agent-avatar"
        viewBox={`0 0 ${SPRITE_W} ${SPRITE_H}`}
        width={SPRITE_W}
        height={SPRITE_H}
        shapeRendering="crispEdges"
        focusable="false"
      >
        {rects.map((r, i) => (
          <rect key={i} x={r.x} y={r.y} width={r.w} height={r.h} fill={r.color} />
        ))}
      </svg>
    </span>
  );
}

/** One fixed-height agent row: pixel avatar, role badge, name (and purpose), activity label. */
export function OfficeAgentRow({ agent, zoneHue }: { agent: OfficeAgent; zoneHue?: number }) {
  const role = archetypeForAgent(agent);
  const label = agentActivityLabel(agent);
  const tone = agentActivityTone(agent);
  return (
    <li className="office-agent-row" data-agent-id={agent.id} data-agent-role={agent.role}>
      <OfficeAgentAvatar agent={agent} zoneHue={zoneHue} />
      <span className={`office-role-badge is-${role}`}>{ROLE_LABEL[role]}</span>
      <span className="office-agent-main">
        <span className="office-agent-name" title={agent.name}>
          {agent.name}
        </span>
        {agent.purpose && (
          <span className="office-agent-purpose" title={agent.purpose}>
            {agent.purpose}
          </span>
        )}
      </span>
      <span className={`office-agent-activity tone-${tone}`} title={label}>
        <span className="office-agent-dot" aria-hidden="true" />
        <span className="office-agent-activity-text">{label}</span>
      </span>
    </li>
  );
}

/** The session office's agent list: every agent, main first as the server sent them. */
export function OfficeAgentList({
  agents,
  ariaLabel,
  sessionId,
}: {
  agents: OfficeAgent[];
  ariaLabel: string;
  sessionId?: string;
}) {
  const zoneHue = sessionId ? hueForSeed(sessionId) : undefined;
  return (
    <ul className="office-agent-list" aria-label={ariaLabel}>
      {agents.map((agent) => (
        <OfficeAgentRow key={agent.id} agent={agent} zoneHue={zoneHue} />
      ))}
    </ul>
  );
}

export interface OfficeSessionListProps {
  sessions: OfficeSessionView[];
  /** Builds the target for a session header link (office or chat, per the feature toggle). */
  hrefForSession: (chatId: string) => string;
  /** Called when a session link is followed, for the loading state bookkeeping. */
  onFollowSession?: (chatId: string) => void;
}

/** The shared office's text alternative: one section per session with its agents. */
export function OfficeSessionList({
  sessions,
  hrefForSession,
  onFollowSession,
}: OfficeSessionListProps) {
  return (
    <div className="office-session-list">
      {sessions.map((session) => {
        const title = session.title?.trim() || 'Untitled session';
        const zoneHue = hueForSeed(session.chatId);
        const pill = session.waitingFor
          ? {
              label: 'Waiting',
              tone: 'is-waiting',
              hint:
                session.waitingFor === 'permission'
                  ? 'Waiting for approval'
                  : 'Waiting for a choice',
            }
          : session.running
            ? { label: 'Running', tone: 'is-running', hint: 'Running' }
            : null;
        return (
          <section
            key={session.chatId}
            className="office-session-section"
            aria-label={title}
            data-session-id={session.chatId}
          >
            <header className="office-session-head">
              <Link
                className="office-session-link"
                to={hrefForSession(session.chatId)}
                onClick={() => onFollowSession?.(session.chatId)}
              >
                <span className="office-session-title" title={title}>
                  {title}
                </span>
                {pill && (
                  <span className={`activity-pill ${pill.tone}`} title={pill.hint}>
                    {pill.label}
                  </span>
                )}
              </Link>
            </header>
            {session.agents.length > 0 ? (
              <ul className="office-agent-list" aria-label={`Agents in ${title}`}>
                {session.agents.map((agent) => (
                  <OfficeAgentRow key={agent.id} agent={agent} zoneHue={zoneHue} />
                ))}
              </ul>
            ) : (
              <p className="office-session-empty">No agents active.</p>
            )}
          </section>
        );
      })}
    </div>
  );
}
