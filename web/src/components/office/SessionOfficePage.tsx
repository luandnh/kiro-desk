import { useEffect, useState } from 'react';
import { Link } from 'react-router';
import type { ChatSummary } from '@kiro-desk/shared';
import { api } from '../../api/rest.js';
import { useStore } from '../../state/store.js';
import { pathForChat } from '../../util/route.js';
import { ConnDot } from '../common/ConnBanner.js';
import { ArrowLeftIcon, MenuIcon } from '../common/icons.js';
import { useFadingScrollbar } from '../common/useFadingScrollbar.js';
import { WidthToggleButton } from '../controls/AppearanceControls.js';
import { OfficeAgentList } from './OfficeAgentList.js';
import { OfficeCanvas } from './OfficeCanvas.js';

interface Props {
  chatId: string;
  navOpen: boolean;
  onToggleNav: () => void;
}

function sessionPillFor(summary: ChatSummary | null): { label: string; tone: string } {
  if (summary?.waitingFor === 'permission') return { label: 'Waiting for approval', tone: 'is-waiting' };
  if (summary?.waitingFor === 'choice') return { label: 'Waiting for choice', tone: 'is-waiting' };
  if (summary?.running) return { label: 'Running', tone: 'is-running' };
  if (summary?.lastTurnStatus === 'failed') return { label: 'Failed', tone: 'is-failed' };
  if (summary?.lastTurnStatus === 'interrupted') {
    return { label: 'Interrupted', tone: 'is-interrupted' };
  }
  return { label: 'Idle', tone: 'is-idle' };
}

/** The open chat's agent office: canvas floor plus the accessible agent list. */
export function SessionOfficePage({ chatId, navOpen, onToggleNav }: Props) {
  const summary = useStore((s) => s.chats.find((c) => c.chatId === chatId) ?? null);
  const agents = useStore((s) => s.officeAgents);
  const live = useStore((s) => s.officeLive);
  const refreshKey = useStore((s) => s.officeRefreshKey);
  const connStatus = useStore((s) => s.connStatus);
  const { scrolled, onScroll } = useFadingScrollbar();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api
      .office(chatId)
      .then((snapshot) => {
        if (cancelled) return;
        useStore.getState().setOfficeSnapshot(snapshot);
        setLoading(false);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : 'Failed to load the office.');
        setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [chatId, refreshKey]);

  const title = summary?.title ?? 'Session';
  const pill = sessionPillFor(summary);
  const offline = !loading && !error && !live;
  const canvasLabel = `Agent office for ${title}: ${agents.length} ${
    agents.length === 1 ? 'agent' : 'agents'
  }`;

  return (
    <main className="chatpane chats-page office-page" data-office="session" aria-label="Agent office">
      <div className="chats-scroll fade-scroll" onScroll={onScroll}>
        <header className={`chats-head${scrolled ? ' is-scrolled' : ''}`}>
          <div className="chats-head-row office-head-row">
            <button
              className="navbtn"
              onClick={onToggleNav}
              aria-label={navOpen ? 'Hide sessions' : 'Show sessions'}
              aria-expanded={navOpen}
            >
              <MenuIcon size={20} />
            </button>
            <Link className="office-back" to={pathForChat(chatId)} aria-label="Back to chat">
              <ArrowLeftIcon size={14} />
              <span className="office-back-label">Back to chat</span>
            </Link>
            <h1 className="chats-heading office-title" title={title}>
              {title}
            </h1>
            <span className={`activity-pill ${pill.tone}`}>{pill.label}</span>
            <ConnDot status={connStatus} />
            <WidthToggleButton />
          </div>
        </header>

        <div className="chats-body office-body">
          <div className="office-stage-wrap">
            <OfficeCanvas
              mode="session"
              agents={agents}
              sessionId={chatId}
              label={canvasLabel}
            />
            {loading && agents.length === 0 && (
              <div className="office-stage-note">Loading office…</div>
            )}
          </div>

          {error && agents.length === 0 && (
            <p className="chats-empty office-error" role="alert">
              {error}
            </p>
          )}
          {offline && (
            <p className="office-offline-note">
              This session is not running; showing its last recorded state.
            </p>
          )}
          {error && agents.length > 0 && (
            <p className="office-offline-note office-error" role="alert">
              {error}
            </p>
          )}

          {agents.length > 0 ? (
            <OfficeAgentList agents={agents} sessionId={chatId} ariaLabel="Agents in this office" />
          ) : (
            !loading &&
            !error && (
              <p className="chats-empty">
                {live
                  ? 'No agents in this office yet.'
                  : 'No agent activity was recorded for this session.'}
              </p>
            )
          )}
        </div>
      </div>
    </main>
  );
}
