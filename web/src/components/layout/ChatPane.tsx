import { lazy, Suspense, useCallback, useMemo, useState, useEffect, useRef } from 'react';
import { Link, useInRouterContext } from 'react-router';
import { usePhoneSheetDismiss } from '../../util/usePhoneSheetDismiss.js';
import { useStore } from '../../state/store.js';
import { usePreferences } from '../../state/preferences.js';
import { pathForOffice } from '../../util/route.js';
import { sessionController } from '../../state/sessionController.js';
import { pickSplitChat, resolveSplitSecondary } from '../../state/splitView.js';
import { useSplitAvailable } from '../../state/useSplitAvailable.js';
import {
  clampTerminalHeight,
  clampWorkspaceWidth,
  collapsedSidebarWidth,
  DEFAULT_TERMINAL_HEIGHT,
  DEFAULT_WORKSPACE_WIDTH,
  loadSidebarWidth,
  loadTerminalHeight,
  loadPreviewWidth,
  loadWorkspaceWidth,
  MAX_TERMINAL_HEIGHT,
  MAX_WORKSPACE_WIDTH,
  MIN_TERMINAL_HEIGHT,
  MIN_WORKSPACE_WIDTH,
  saveTerminalHeight,
  saveWorkspaceWidth,
  shareRightPaneWidths,
} from '../../state/panelSizes.js';
import {
  downloadMarkdown,
  fetchFullTranscript,
  formatConversationMarkdown,
  slugifyFilename,
} from '../../util/exportMarkdown.js';
import { Transcript } from '../chat/Transcript.js';
import { WorkspacePanel } from '../chat/WorkspacePanel.js';
import { FilePreview } from '../chat/FilePreview.js';
import { Composer } from '../chat/Composer.js';
import { ProjectPicker } from '../controls/ProjectPicker.js';
import { WidthToggleButton } from '../controls/AppearanceControls.js';
import { ConnDot } from '../common/ConnBanner.js';
import { PopoverMenu } from '../common/PopoverMenu.js';
import { ResizeHandle } from '../common/ResizeHandle.js';
import {
  BranchIcon,
  ChatBubbleIcon,
  Spinner,
  CheckIcon,
  DownloadIcon,
  FilesIcon,
  LockIcon,
  MenuIcon,
  MoreIcon,
  OfficeIcon,
  RefreshIcon,
  SplitIcon,
  TrashIcon,
  WarningIcon,
  CloseIcon,
} from '../common/icons.js';
import { ThreadIconPicker, renderThreadIcon } from '../chat/ThreadIconPicker.js';
import { WorkspaceRail } from './WorkspaceRail.js';
import { TurnTicker } from '../chat/TurnTicker.js';
import { DraftCommands } from '../chat/DraftCommands.js';
import { EmptyVignette } from '../common/EmptyState.js';

const TerminalPanel = lazy(() =>
  import('../chat/TerminalPanel.js').then((mod) => ({ default: mod.TerminalPanel })),
);

interface Props {
  isDraft: boolean;
  navOpen: boolean;
  onToggleNav: () => void;
}

export function ChatPane({ isDraft, navOpen, onToggleNav }: Props) {
  const loadingChatId = useStore((s) => s.loadingChatId);
  const connStatus = useStore((s) => s.connStatus);
  const createError = useStore((s) => s.createError);
  const chats = useStore((s) => s.chats);
  const activeSummary = useStore((s) => s.chats.find((x) => x.chatId === s.activeId));
  const title = activeSummary?.title;
  const hasItems = useStore((s) => s.items.length > 0);
  const composing = useStore((st) => isDraft && st.pending.length === 0 && st.items.length === 0);
  const activeId = useStore((s) => s.activeId);
  const chatId = useStore((s) => s.chatId);
  const chatNotice = useStore((s) => s.chatNotice);
  const reloading = useStore((s) => s.reloadingId !== null && s.reloadingId === s.activeId);
  const turnRunning = useStore((s) => s.observability.turnStatus === 'running');
  const dismissChatNotice = useStore((s) => s.dismissChatNotice);
  const draftProject = useStore((s) => s.projects.find((p) => p.projectId === s.draftProjectId));
  const draftEphemeral = useStore((s) => s.draftEphemeral);
  const setDraftEphemeral = useStore((s) => s.setDraftEphemeral);
  const showTree = useStore((s) => s.workspacePanelOpen);
  const setShowTree = useStore((s) => s.setWorkspacePanelOpen);
  const toggleTree = useStore((s) => s.toggleWorkspacePanel);
  usePhoneSheetDismiss(showTree, () => setShowTree(false));
  const splitOpen = useStore((s) => s.splitOpen);
  const splitChatId = useStore((s) => s.splitChatId);
  const splitFocused = useStore((s) => s.splitFocused);
  const splitAvailable = useSplitAvailable();
  const previewPath = useStore((s) => s.previewPath);
  const previewMode = useStore((s) => s.previewMode);
  const previewDockOpen = Boolean(previewPath && previewMode === 'dock');
  const terminalOpen = useStore((s) => s.terminalOpen);
  const setTerminalOpen = useStore((s) => s.setTerminalOpen);
  const sessionOffice = usePreferences((s) => s.features.sessionOffice);
  const inRouter = useInRouterContext();
  const [branchAnchor, setBranchAnchor] = useState<HTMLElement | null>(null);
  const [exportAnchor, setExportAnchor] = useState<HTMLElement | null>(null);
  const [paneMenuAnchor, setPaneMenuAnchor] = useState<HTMLElement | null>(null);
  const [iconPickerOpen, setIconPickerOpen] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [copiedMd, setCopiedMd] = useState(false);
  const [workspaceWidth, setWorkspaceWidth] = useState<number>(() => loadWorkspaceWidth());
  const [terminalHeight, setTerminalHeight] = useState<number>(() => loadTerminalHeight());
  const copiedTimer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const handleTerminalResize = useCallback((next: number) => {
    setTerminalHeight(clampTerminalHeight(next, window.innerHeight));
  }, []);

  const handleTerminalCommit = useCallback((finalValue: number) => {
    const clamped = clampTerminalHeight(finalValue, window.innerHeight);
    setTerminalHeight(clamped);
    saveTerminalHeight(clamped);
  }, []);

  const handleTerminalReset = useCallback(() => {
    const clamped = clampTerminalHeight(DEFAULT_TERMINAL_HEIGHT, window.innerHeight);
    setTerminalHeight(clamped);
    saveTerminalHeight(clamped);
  }, []);

  const rightOccupiedByDock = previewDockOpen ? loadPreviewWidth() : 0;
  const sidebarForClamp = navOpen
    ? loadSidebarWidth()
    : collapsedSidebarWidth(window.innerWidth);

  const handleWorkspaceResize = useCallback(
    (next: number) => {
      setWorkspaceWidth(
        clampWorkspaceWidth(next, window.innerWidth, sidebarForClamp + rightOccupiedByDock),
      );
    },
    [sidebarForClamp, rightOccupiedByDock],
  );

  const handleWorkspaceCommit = useCallback(
    (finalValue: number) => {
      const clamped = clampWorkspaceWidth(
        finalValue,
        window.innerWidth,
        sidebarForClamp + rightOccupiedByDock,
      );
      setWorkspaceWidth(clamped);
      saveWorkspaceWidth(clamped);
    },
    [sidebarForClamp, rightOccupiedByDock],
  );

  const handleWorkspaceReset = useCallback(() => {
    const clamped = clampWorkspaceWidth(
      DEFAULT_WORKSPACE_WIDTH,
      window.innerWidth,
      sidebarForClamp + rightOccupiedByDock,
    );
    setWorkspaceWidth(clamped);
    saveWorkspaceWidth(clamped);
  }, [sidebarForClamp, rightOccupiedByDock]);

  const parentChat = useMemo(
    () => (activeSummary?.parentChatId ? chats.find((c) => c.chatId === activeSummary.parentChatId) : undefined),
    [chats, activeSummary?.parentChatId],
  );
  const childBranches = useMemo(
    () => (activeId ? chats.filter((c) => c.parentChatId === activeId) : []),
    [chats, activeId],
  );
  const hasLineage = Boolean(activeSummary?.parentChatId || childBranches.length > 0);
  const branchLabel =
    childBranches.length > 0
      ? childBranches.length === 1
        ? '1 branch'
        : `${childBranches.length} branches`
      : 'Branched';

  // Tied to the session: without this a switch keeps the panel open as component
  // state, and a new session pops it open as soon as the first prompt gives it an id.
  useEffect(() => {
    useStore.getState().setWorkspacePanelOpen(false);
    useStore.getState().setWorkspacePanelTab('files');
    useStore.getState().setTerminalOpen(false);
    setBranchAnchor(null);
    setExportAnchor(null);
    setPaneMenuAnchor(null);
    setIconPickerOpen(false);
    setCopiedMd(false);
    clearTimeout(copiedTimer.current);
  }, [activeId]);

  useEffect(() => () => clearTimeout(copiedTimer.current), []);

  const exportConversation = async (mode: 'download' | 'copy') => {
    setExportAnchor(null);
    if (!activeId || exporting) return;
    const { items, remainingOlder } = useStore.getState();
    const meta = activeSummary
      ? {
          title: activeSummary.title,
          createdAt: activeSummary.createdAt,
          updatedAt: activeSummary.updatedAt,
          modelId: activeSummary.modelId,
          cwd: activeSummary.cwd,
        }
      : undefined;

    setExporting(true);
    try {
      const fullItems = await fetchFullTranscript(activeId, items, remainingOlder);
      if (useStore.getState().activeId !== activeId) return;
      const md = formatConversationMarkdown(fullItems, meta);
      if (mode === 'download') {
        downloadMarkdown(slugifyFilename(activeSummary?.title), md);
      } else {
        await navigator.clipboard?.writeText(md);
        setCopiedMd(true);
        clearTimeout(copiedTimer.current);
        copiedTimer.current = setTimeout(() => setCopiedMd(false), 1500);
      }
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      useStore.getState().setChatNotice({
        title: "Couldn't export the conversation",
        fix: detail,
        detail,
      });
    } finally {
      setExporting(false);
    }
  };

  // Checked before the main branch, so a slow hydrate doesn't leave the previous
  // session's transcript on screen under the new header.
  if (loadingChatId) {
    return (
      <main className="chatpane">
        <header className="chat-head">
          <button
            className="navbtn"
            onClick={onToggleNav}
            aria-label={navOpen ? 'Hide sessions' : 'Show sessions'}
            aria-expanded={navOpen}
          >
            <MenuIcon size={20} />
          </button>
          <span className="chat-title">Opening session…</span>
        </header>
        <div className="chat-blank">
          <Spinner size={48} className="chat-spinner" />
        </div>
      </main>
    );
  }

  if (createError) {
    return (
      <main className="chatpane">
        <header className="chat-head">
          <button
            className="navbtn"
            onClick={onToggleNav}
            aria-label={navOpen ? 'Hide sessions' : 'Show sessions'}
            aria-expanded={navOpen}
          >
            <MenuIcon size={20} />
          </button>
          <span className="chat-title">New session</span>
        </header>
        <div className="chat-blank">
          <p className="chat-blank-title">Couldn't start the session</p>
          <p className="chat-blank-sub">{createError}</p>
          <div className="chat-error-actions">
            <button className="btn-primary" onClick={() => sessionController.retryCreate()}>
              Try again
            </button>
            <button className="btn-ghost" onClick={() => sessionController.dismissCreateError()}>
              Back to sessions
            </button>
          </div>
        </div>
      </main>
    );
  }

  const notice = chatNotice && (
    <div className="notice-banner" role="alert">
      <WarningIcon size={16} className="notice-icon" />
      <div className="notice-text">
        <p className="notice-title">{chatNotice.title}</p>
        {chatNotice.fix && <p className="notice-sub">{chatNotice.fix}</p>}
      </div>
      <button
        className="notice-x"
        onClick={dismissChatNotice}
        aria-label="Dismiss"
      >
        <CloseIcon size={14} />
      </button>
    </div>
  );

  const archived = !isDraft && Boolean(activeSummary?.archived);

  const composer =
    archived && activeId ? (
      <div className="composer-wrap">
        {notice}
        <div className="archived-banner" role="status" aria-label="Archived chat">
          <span className="archived-banner-icon" aria-hidden>
            <LockIcon size={16} />
          </span>
          <div className="archived-banner-text">
            <p className="archived-banner-title">This chat is archived</p>
            <p className="archived-banner-sub">
              The transcript is read-only. Unarchive to keep prompting in this chat.
            </p>
          </div>
          <button
            type="button"
            className="btn-primary archived-unarchive"
            onClick={() => void sessionController.archiveChat(activeId, false)}
          >
            Unarchive
          </button>
        </div>
      </div>
    ) : (
      <div className="composer-wrap">
        {notice}
        <Composer
          chatId={chatId}
          connStatus={connStatus}
          draft={isDraft}
        />
      </div>
    );

  const draftBody = (
    <div className="chat-draft">
      <div className="draft-hero">
        <img className="draft-logo" src="/logo.svg" alt="" />
        <h1 className="draft-title">What are you working on?</h1>
        <EmptyVignette kind="draft" className="draft-vignette" />
        <DraftCommands />
      </div>
      {/* One fixed-height row whichever project is chosen, so the draft never shifts. */}
      <div className="draft-project">
        <ProjectPicker />
        <span
          className={`draft-project-path${draftProject ? '' : ' is-scratch'}`}
          title={draftProject?.cwd}
        >
          {draftProject ? draftProject.cwd : 'No folder'}
        </span>
        <button
          type="button"
          className={`draft-temp-toggle${draftEphemeral ? ' is-on' : ''}`}
          aria-pressed={draftEphemeral}
          title={
            draftEphemeral
              ? 'Temporary chat: hidden from sidebar history'
              : 'Start a temporary chat (hidden from sidebar history)'
          }
          onClick={() => setDraftEphemeral(!draftEphemeral)}
        >
          Temporary chat
        </button>
      </div>
      {composer}
    </div>
  );

  const sessionBody = (
    <>
      <div className="chat-body">
        <Transcript />
      </div>
      <TurnTicker />
      {composer}
    </>
  );

  const splitSecondaryId = resolveSplitSecondary(chats, activeId, {
    open: splitOpen,
    chatId: splitChatId,
  });
  const splitActive = splitAvailable && splitSecondaryId !== null;
  const splitCanOpen = splitActive || pickSplitChat(chats, activeId) !== null;
  const splitFocusedPrimary = splitActive && splitFocused === 'primary';
  const focusPrimaryPane = () => {
    if (splitActive) useStore.getState().focusSplitPane('primary');
  };
  const toggleSplitView = () => {
    const s = useStore.getState();
    s.toggleSplit(pickSplitChat(s.chats, s.activeId));
  };
  const removePrimaryFromSplit = () => {
    const target = splitSecondaryId;
    useStore.getState().closeSplit();
    if (target && target !== activeId) sessionController.goToChat(target);
  };
  // The workspace panel and file preview follow the focused pane; the store's active
  // chat drives the primary pane, and the secondary pane's chat is read from its detail.
  const workspaceChatId =
    splitActive && splitFocused === 'secondary' && splitSecondaryId ? splitSecondaryId : activeId;

  const dockOpen = Boolean(workspaceChatId && previewDockOpen);
  const rightShare =
    showTree && dockOpen
      ? shareRightPaneWidths(
          workspaceWidth,
          loadPreviewWidth(),
          window.innerWidth,
          sidebarForClamp,
        )
      : null;
  const workspaceFits = !rightShare || rightShare.bothFit;
  const layoutWorkspaceWidth = rightShare?.bothFit ? rightShare.workspace : workspaceWidth;

  return (
    <main
      className={`chatpane chatpane-split chatpane-primary ${showTree ? 'has-tree' : ''}${
        splitActive ? ` pane-split-active${splitFocusedPrimary ? ' is-focused-pane' : ''}` : ''
      }`}
      data-pane="primary"
      data-focused={splitFocusedPrimary ? 'true' : 'false'}
      onPointerDownCapture={focusPrimaryPane}
      onFocusCapture={focusPrimaryPane}
      style={{ ['--wsp-w' as string]: `${layoutWorkspaceWidth}px` }}
    >
      <div className="chat-col">
        <header className="chat-head">
          <button
            className="navbtn"
            onClick={onToggleNav}
            aria-label={navOpen ? 'Hide sessions' : 'Show sessions'}
            aria-expanded={navOpen}
          >
            <MenuIcon size={20} />
          </button>
          {!isDraft && (
            <span className="chat-title" title={title}>
              {title ?? 'Session'}
            </span>
          )}
          {!isDraft && activeId && (
            <button
              type="button"
              className="chat-head-btn chat-icon-btn"
              aria-label="Choose chat icon"
              title="Choose chat icon"
              aria-haspopup="dialog"
              aria-expanded={iconPickerOpen}
              onClick={() => setIconPickerOpen((v) => !v)}
            >
              {activeSummary?.icon ? (
                renderThreadIcon(activeSummary.icon, { size: 16 })
              ) : (
                <ChatBubbleIcon size={16} />
              )}
            </button>
          )}
          {!isDraft && activeId && hasLineage && (
            <>
              <button
                type="button"
                className="chat-branch-pill"
                onClick={(e) => {
                  const anchor = e.currentTarget;
                  setBranchAnchor((prev) => (prev ? null : anchor));
                }}
                aria-label="Branch lineage"
                aria-haspopup="menu"
                aria-expanded={branchAnchor !== null}
                title={parentChat ? `Branched from ${parentChat.title}` : 'Branch lineage'}
              >
                <BranchIcon size={13} />
                <span>{branchLabel}</span>
              </button>
              {branchAnchor && (
                <PopoverMenu anchor={branchAnchor} onClose={() => setBranchAnchor(null)}>
                  {activeSummary?.parentChatId && (
                    <button
                      role="menuitem"
                      className="menu-item chat-branch-item"
                      onClick={() => {
                        setBranchAnchor(null);
                        sessionController.goToChat(activeSummary.parentChatId!);
                      }}
                    >
                      <span className="chat-branch-item-meta">Branched from</span>
                      <span className="chat-branch-item-title">{parentChat?.title ?? 'Parent chat'}</span>
                    </button>
                  )}
                  {childBranches.length > 0 && (
                    <>
                      {activeSummary?.parentChatId && <div className="menu-sep" role="separator" />}
                      <div className="chat-branch-heading">
                        {childBranches.length === 1 ? 'Branch' : `Branches (${childBranches.length})`}
                      </div>
                      {childBranches.map((child) => (
                        <button
                          key={child.chatId}
                          role="menuitem"
                          className="menu-item chat-branch-item"
                          onClick={() => {
                            setBranchAnchor(null);
                            sessionController.goToChat(child.chatId);
                          }}
                        >
                          <BranchIcon size={13} className="chat-branch-item-icon" />
                          <span className="chat-branch-item-title">{child.title}</span>
                        </button>
                      ))}
                    </>
                  )}
                </PopoverMenu>
              )}
            </>
          )}
          {!isDraft && activeId && activeSummary?.ephemeral && (
            <span className="chat-temp-pill" title="Temporary chat: hidden from sidebar history">
              <span>Temporary</span>
              <button
                type="button"
                className="chat-temp-delete"
                aria-label="Delete temporary chat"
                title="Delete temporary chat"
                onClick={() => void sessionController.deleteChat(activeId)}
              >
                <TrashIcon size={13} />
              </button>
            </span>
          )}
          {!isDraft && !archived && <ConnDot status={connStatus} />}
          <WorkspaceRail isDraft={isDraft} />
          <WidthToggleButton />
          {!isDraft && !archived && (
            <button
              className="chat-head-btn chat-reload"
              onClick={() => void sessionController.reloadChat()}
              disabled={reloading || turnRunning}
              title={turnRunning ? 'Reload after the turn' : 'Reload session'}
              aria-label="Reload session"
            >
              {reloading ? <Spinner size={18} /> : <RefreshIcon size={18} />}
            </button>
          )}
          {!isDraft && activeId && (
            <>
              <button
                className={`chat-head-btn chat-export${copiedMd ? ' is-copied' : ''}`}
                onClick={(e) => setExportAnchor((prev) => (prev ? null : e.currentTarget))}
                disabled={!hasItems || exporting}
                title={copiedMd ? 'Copied as Markdown' : 'Export conversation'}
                aria-label="Export conversation"
                aria-haspopup="menu"
                aria-expanded={exportAnchor !== null}
              >
                {exporting ? <Spinner size={18} /> : copiedMd ? <CheckIcon size={18} /> : <DownloadIcon size={18} />}
              </button>
              {exportAnchor && (
                <PopoverMenu anchor={exportAnchor} onClose={() => setExportAnchor(null)}>
                  <button
                    role="menuitem"
                    className="menu-item"
                    onClick={() => void exportConversation('download')}
                  >
                    Download Markdown (.md)
                  </button>
                  <button
                    role="menuitem"
                    className="menu-item"
                    onClick={() => void exportConversation('copy')}
                  >
                    Copy as Markdown
                  </button>
                </PopoverMenu>
              )}
            </>
          )}
          {!isDraft && activeId && sessionOffice &&
            (inRouter ? (
              <Link
                className="chat-head-btn office-entry"
                to={pathForOffice(activeId)}
                aria-label="Open agent office"
                title="Agent office"
              >
                <OfficeIcon size={18} />
              </Link>
            ) : (
              <a
                className="chat-head-btn office-entry"
                href={pathForOffice(activeId)}
                aria-label="Open agent office"
                title="Agent office"
              >
                <OfficeIcon size={18} />
              </a>
            ))}
          {(!isDraft || splitActive) && (
            <button
              className={`chat-head-btn ftree-toggle ${showTree ? 'is-active' : ''}`}
              onClick={toggleTree}
              title="Toggle file tree"
              aria-label="Toggle file tree"
              aria-pressed={showTree}
            >
              <FilesIcon size={18} />
            </button>
          )}
          {splitAvailable && (
            <>
              <button
                type="button"
                className={`chat-head-btn split-toggle${splitActive ? ' is-active' : ''}`}
                onClick={toggleSplitView}
                disabled={!splitCanOpen}
                title={
                  splitActive
                    ? 'Close split view (Cmd/Ctrl+\\)'
                    : splitCanOpen
                      ? 'Split view (Cmd/Ctrl+\\)'
                      : 'Open another chat to split'
                }
                aria-label={splitActive ? 'Close split view' : 'Split view'}
                aria-pressed={splitActive}
              >
                <SplitIcon size={18} />
              </button>
              {splitActive && (
                <>
                  <button
                    type="button"
                    className="chat-head-btn pane-menu-btn"
                    aria-label="Pane actions"
                    title="Pane actions"
                    aria-haspopup="menu"
                    aria-expanded={paneMenuAnchor !== null}
                    onClick={(e) => {
                      const anchor = e.currentTarget;
                      setPaneMenuAnchor((prev) => (prev ? null : anchor));
                    }}
                  >
                    <MoreIcon size={18} />
                  </button>
                  {paneMenuAnchor && (
                    <PopoverMenu anchor={paneMenuAnchor} onClose={() => setPaneMenuAnchor(null)}>
                      <button
                        role="menuitem"
                        className="menu-item"
                        onClick={() => {
                          setPaneMenuAnchor(null);
                          sessionController.startDraft();
                        }}
                      >
                        Replace with new chat
                      </button>
                      <button
                        role="menuitem"
                        className="menu-item"
                        onClick={() => {
                          setPaneMenuAnchor(null);
                          removePrimaryFromSplit();
                        }}
                      >
                        Remove from split
                      </button>
                    </PopoverMenu>
                  )}
                </>
              )}
            </>
          )}
        </header>

        {composing ? draftBody : sessionBody}
        {activeId && terminalOpen && (
          <>
            <ResizeHandle
              side="top"
              label="Resize terminal"
              value={terminalHeight}
              min={MIN_TERMINAL_HEIGHT}
              max={MAX_TERMINAL_HEIGHT}
              defaultValue={DEFAULT_TERMINAL_HEIGHT}
              onChange={handleTerminalResize}
              onCommit={handleTerminalCommit}
              onReset={handleTerminalReset}
            />
            <div className="terminal-drawer" style={{ height: `${terminalHeight}px` }}>
              <Suspense
                fallback={
                  <div className="terminal-panel terminal-fallback" role="status">
                    Loading terminal…
                  </div>
                }
              >
                <TerminalPanel chatId={activeId} onClose={() => setTerminalOpen(false)} />
              </Suspense>
            </div>
          </>
        )}
      </div>

      {workspaceChatId && showTree && workspaceFits && (
        <ResizeHandle
          side="right"
          label="Resize workspace panel"
          value={layoutWorkspaceWidth}
          min={MIN_WORKSPACE_WIDTH}
          max={MAX_WORKSPACE_WIDTH}
          defaultValue={DEFAULT_WORKSPACE_WIDTH}
          onChange={handleWorkspaceResize}
          onCommit={handleWorkspaceCommit}
          onReset={handleWorkspaceReset}
        />
      )}
      {workspaceChatId && (
        <aside className={`ftree-aside ${showTree && workspaceFits ? 'is-open' : ''}`}>
          {showTree && workspaceFits && <WorkspacePanel chatId={workspaceChatId} />}
        </aside>
      )}
      {workspaceChatId && (
        <FilePreview
          workspaceOpen={showTree}
          workspaceWidth={layoutWorkspaceWidth}
          navOpen={navOpen}
          chatId={workspaceChatId}
        />
      )}
      {workspaceChatId && showTree && (
        <div
          className="ftree-backdrop"
          onClick={() => setShowTree(false)}
          aria-hidden
        />
      )}
      {iconPickerOpen && activeId && (
        <ThreadIconPicker
          icon={activeSummary?.icon ?? null}
          title={activeSummary?.title}
          onSelect={(icon) => void sessionController.setChatIcon(activeId, icon)}
          onClose={() => setIconPickerOpen(false)}
        />
      )}
    </main>
  );
}
