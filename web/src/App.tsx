import { useCallback, useEffect, useRef, useState } from 'react';
import { BrowserRouter, Navigate, Route, Routes, useNavigate } from 'react-router';
import { useStore } from './state/store.js';
import { usePhoneSheetDismiss } from './util/usePhoneSheetDismiss.js';
import { usePreferences } from './state/preferences.js';
import { api, logout } from './api/rest.js';
import { sessionController } from './state/sessionController.js';
import { subscribeOfficeFeed } from './state/officeFeed.js';
import { useDraftProjectSync } from './state/useDraftProjectSync.js';
import { useShellRoute } from './state/useShellRoute.js';
import { useDrawerSwipe } from './util/useDrawerSwipe.js';
import { Sidebar } from './components/layout/Sidebar.js';
import { DesktopTitlebar } from './components/layout/DesktopTitlebar.js';
import { ErrorBoundary } from './components/common/ErrorBoundary.js';
import { checkForUpdate, isDesktop } from './util/desktop.js';
import { ChatsPage } from './components/layout/ChatsPage.js';
import { ActivityPage } from './components/layout/ActivityPage.js';
import { AnalyticsPage } from './components/layout/AnalyticsPage.js';
import { ProjectHomePage } from './components/layout/ProjectHomePage.js';
import { ExternalSessionsPage } from './components/layout/ExternalSessionsPage.js';
import { ExternalSessionView } from './components/layout/ExternalSessionView.js';
import { SessionOfficePage } from './components/office/SessionOfficePage.js';
import { SharedOfficePage } from './components/office/SharedOfficePage.js';
import { SplitView } from './components/layout/SplitView.js';
import { PreviewWindowPage } from './components/chat/PreviewWindowPage.js';
import { TokenGate } from './components/common/TokenGate.js';
import { ShortcutsModal } from './components/common/ShortcutsModal.js';
import { ResizeHandle } from './components/common/ResizeHandle.js';
import {
  clampSidebarWidth,
  collapsedSidebarWidth,
  DEFAULT_SIDEBAR_WIDTH,
  loadSidebarWidth,
  MAX_SIDEBAR_WIDTH,
  MIN_SIDEBAR_WIDTH,
  MOBILE_MAX_WIDTH,
  saveSidebarWidth,
} from './state/panelSizes.js';
import { isSplitAvailable, pickSplitChat } from './state/splitView.js';
import { useSplitAvailable } from './state/useSplitAvailable.js';
import {
  ACTIVITY_PAGE,
  ANALYTICS_PAGE,
  CHAT_ROUTE,
  CHATS_PAGE,
  DRAFT_PATH,
  EXTERNAL_PAGE,
  EXTERNAL_ROUTE,
  OFFICE_ROUTE,
  PREVIEW_ROUTE,
  PROJECT_DRAFT_ROUTE,
  PROJECT_HOME_ROUTE,
  SHARED_OFFICE_PAGE,
  pathForChat,
} from './util/route.js';

type AuthState = 'checking' | 'gate' | 'ready';

function isEditableTarget(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el || typeof el.tagName !== 'string') return false;
  const tag = el.tagName.toUpperCase();
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true;
  if (el.isContentEditable) return true;
  if (typeof el.getAttribute === 'function') {
    const ce = el.getAttribute('contenteditable');
    if (ce === '' || ce === 'true') return true;
  }
  return (
    typeof el.closest === 'function' &&
    Boolean(el.closest('[contenteditable="true"], [contenteditable=""]'))
  );
}

const UPDATE_STARTUP_DELAY_MS = 1500;
const UPDATE_INTERVAL_MS = 6 * 60 * 60 * 1000;

export function App() {
  return (
    <ErrorBoundary>
      <AppRoutes />
    </ErrorBoundary>
  );
}

function AppRoutes() {
  const [auth, setAuth] = useState<AuthState>('checking');

  useEffect(() => {
    if (auth !== 'ready') return;
    return subscribeOfficeFeed({
      onSnapshot: (sessions) => useStore.getState().setOfficeSessions(sessions),
    });
  }, [auth]);

  useEffect(() => {
    if (auth !== 'checking') return;
    api
      .listChats()
      .then((r) => {
        useStore.getState().setChats(r.chats);
        setAuth('ready');
      })
      .catch(() => setAuth('gate'));
  }, [auth]);

  if (auth === 'checking') return <div className="app-splash" />;
  if (auth === 'gate') return <TokenGate onReady={() => setAuth('ready')} />;
  return (
    <BrowserRouter>
      <Routes>
        {/* A layout route, so navigating doesn't remount Shell and drop the socket. */}
        <Route element={<Shell onLock={() => setAuth('gate')} />}>
          <Route index element={null} />
          <Route path={DRAFT_PATH} element={null} />
          <Route path={PROJECT_DRAFT_ROUTE} element={null} />
          <Route path={PROJECT_HOME_ROUTE} element={null} />
          <Route path={CHATS_PAGE} element={null} />
          <Route path={ACTIVITY_PAGE} element={null} />
          <Route path={ANALYTICS_PAGE} element={null} />
          <Route path={EXTERNAL_PAGE} element={null} />
          <Route path={EXTERNAL_ROUTE} element={null} />
          <Route path={OFFICE_ROUTE} element={null} />
          <Route path={SHARED_OFFICE_PAGE} element={null} />
          <Route path={CHAT_ROUTE} element={null} />
        </Route>
        {/* Standalone viewer for a popped-out file preview; no shell, no chat socket. */}
        <Route path={PREVIEW_ROUTE} element={<PreviewWindowPage />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </BrowserRouter>
  );
}

/**
 * Sidebar beside the chat on desktop, one pane at a time on mobile. Narrow
 * selectors, not the whole store: streaming mutates streamingText on every
 * chunk, and this renders both panes.
 */
export function Shell({ onLock }: { onLock: () => void }) {
  const sessions = useStore((s) => s.chats);
  const activeId = useStore((s) => s.activeId);
  const watchedPaths = useStore((s) => s.watchedPaths);
  const connStatus = useStore((s) => s.connStatus);
  const loadingChatId = useStore((s) => s.loadingChatId);
  const projects = useStore((s) => s.projects);
  const sessionOffice = usePreferences((s) => s.features.sessionOffice);
  const sharedOffice = usePreferences((s) => s.features.sharedOffice);
  const splitSupported = useSplitAvailable();
  const navigate = useNavigate();
  const {
    matchedId,
    officeId,
    onSharedOfficePage,
    projectId,
    projectHomeId,
    onChatsPage,
    onActivityPage,
    onAnalyticsPage,
    onExternalList,
    externalId,
    isDraft,
  } = useShellRoute();

  // Re-attached rather than set once: navigate's identity changes with router state.
  useEffect(() => {
    sessionController.attach({ navigate, onLock });
  }, [navigate, onLock]);

  useEffect(() => {
    sessionController.loadPickers();
    // Covers a fresh login; the auth probe already fetched the list otherwise.
    if (useStore.getState().chats.length === 0) sessionController.refreshSessions();
  }, []);

  useEffect(() => {
    sessionController.syncRoute(matchedId, isDraft);
  }, [matchedId, isDraft]);

  useEffect(() => {
    if (!isDesktop()) return;
    let cancelled = false;
    const run = () => {
      void checkForUpdate({ silent: true })
        .then((res) => {
          if (cancelled || !res || res.error) return;
          useStore.getState().setDesktopUpdate(res);
        })
        .catch(() => {});
    };
    const first = setTimeout(run, UPDATE_STARTUP_DELAY_MS);
    const interval = setInterval(run, UPDATE_INTERVAL_MS);
    return () => {
      cancelled = true;
      clearTimeout(first);
      clearInterval(interval);
    };
  }, []);

  useDraftProjectSync(isDraft, projectId);

  useEffect(() => {
    if (connStatus !== 'connected') return;
    sessionController.watchPaths(watchedPaths);
  }, [watchedPaths, connStatus]);

  const lock = useCallback(() => {
    void logout();
    sessionController.lock();
  }, []);

  const [navOpen, setNavOpen] = useState(() => window.innerWidth > MOBILE_MAX_WIDTH);
  // On a phone the drawer is a sheet: Escape and the Back button close it.
  usePhoneSheetDismiss(navOpen, () => setNavOpen(false));
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => loadSidebarWidth());
  const [searchOpen, setSearchOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  // On a phone the drawer follows the finger: swipe right to open, left to close.
  const layoutRef = useRef<HTMLDivElement>(null);
  const workspacePanelOpen = useStore((s) => s.workspacePanelOpen);
  const swipe = useDrawerSwipe({
    open: navOpen,
    enabled: !searchOpen && !shortcutsOpen && !workspacePanelOpen,
    setOpen: setNavOpen,
    layoutRef,
    drawerSelector: '.sidebar',
  });

  const handleSidebarResize = useCallback((next: number) => {
    setSidebarWidth(clampSidebarWidth(next, window.innerWidth, 0));
  }, []);

  const handleSidebarCommit = useCallback((finalValue: number) => {
    const clamped = clampSidebarWidth(finalValue, window.innerWidth, 0);
    setSidebarWidth(clamped);
    saveSidebarWidth(clamped);
  }, []);

  const handleSidebarReset = useCallback(() => {
    const clamped = clampSidebarWidth(DEFAULT_SIDEBAR_WIDTH, window.innerWidth, 0);
    setSidebarWidth(clamped);
    saveSidebarWidth(clamped);
  }, []);

  useEffect(() => {
    const mq = window.matchMedia(`(max-width: ${MOBILE_MAX_WIDTH}px)`);
    const onChange = (e: MediaQueryListEvent) => setNavOpen(!e.matches);
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  }, []);

  // Command Palette panel toggle for the sidebar, which is local state here.
  useEffect(() => {
    const onToggleSidebar = () => setNavOpen((o) => !o);
    window.addEventListener('kiro-desk:toggle-sidebar', onToggleSidebar);
    return () => window.removeEventListener('kiro-desk:toggle-sidebar', onToggleSidebar);
  }, []);

  // Global keyboard shortcuts (Cmd/Ctrl+K, Cmd/Ctrl+Shift+O, Cmd/Ctrl+B, Cmd/Ctrl+Shift+F, ?).
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      const mod = e.metaKey || e.ctrlKey;
      const key = e.key.toLowerCase();

      if (mod && !e.altKey && !e.shiftKey && key === 'k') {
        e.preventDefault();
        setShortcutsOpen(false);
        setSearchOpen((o) => !o);
        return;
      }
      if (mod && !e.altKey && e.shiftKey && key === 'o') {
        e.preventDefault();
        setSearchOpen(false);
        setShortcutsOpen(false);
        sessionController.startDraft();
        return;
      }
      if (mod && !e.altKey && !e.shiftKey && key === 'b') {
        e.preventDefault();
        setNavOpen((o) => !o);
        return;
      }
      if (mod && !e.altKey && e.shiftKey && key === 'f') {
        if (useStore.getState().activeId) {
          e.preventDefault();
          useStore.getState().toggleWorkspacePanel();
        }
        return;
      }
      if (mod && !e.altKey && !e.shiftKey && (e.key === '\\' || e.code === 'Backslash')) {
        if (!isSplitAvailable()) return;
        e.preventDefault();
        const s = useStore.getState();
        s.toggleSplit(pickSplitChat(s.chats, s.activeId));
        return;
      }
      if (
        e.ctrlKey &&
        !e.metaKey &&
        !e.altKey &&
        !e.shiftKey &&
        (e.code === 'Backquote' || e.key === '`')
      ) {
        if (useStore.getState().activeId) {
          e.preventDefault();
          useStore.getState().toggleTerminal();
        }
        return;
      }
      if (!mod && !e.altKey && e.key === '?' && !isEditableTarget(e.target)) {
        e.preventDefault();
        setSearchOpen(false);
        setShortcutsOpen((o) => !o);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const closeNavOnMobile = useCallback(() => {
    if (window.innerWidth <= MOBILE_MAX_WIDTH) setNavOpen(false);
  }, []);

  const layout = (
    <div
      ref={layoutRef}
      className={`layout ${navOpen ? 'nav-open' : ''} ${swipe.dragging ? 'drawer-dragging' : ''}`}
      style={{ ['--sidebar-w' as string]: `${sidebarWidth}px` }}
    >
      <Sidebar
        sessions={sessions}
        activeId={activeId}
        loadingId={loadingChatId}
        searchOpen={searchOpen}
        onSearchOpenChange={setSearchOpen}
        onOpen={(id) => {
          sessionController.markLoading(id);
          closeNavOnMobile();
        }}
        onPrefetch={(id) => sessionController.prefetchChat(id)}
        onViewAll={closeNavOnMobile}
        onOpenExternal={closeNavOnMobile}
        onNew={() => {
          sessionController.startDraft();
          closeNavOnMobile();
        }}
        onDelete={(id) => void sessionController.deleteChat(id)}
        onRename={(id, title) => void sessionController.renameChat(id, title)}
        onPin={(id, pinned) => void sessionController.pinChat(id, pinned)}
        onArchive={(id, archived) => void sessionController.archiveChat(id, archived)}
        onSetIcon={(id, icon) => void sessionController.setChatIcon(id, icon)}
        onLock={lock}
        onSplit={splitSupported ? (id) => useStore.getState().openSplit(id) : undefined}
        projects={projects}
        onNewInProject={(id) => {
          sessionController.startDraft(id);
          closeNavOnMobile();
        }}
        onProjectAdded={(p) => {
          sessionController.startDraft(p.projectId);
          closeNavOnMobile();
        }}
        onRenameProject={(id, name) => sessionController.renameProject(id, name)}
        onDeleteProject={(id) => sessionController.deleteProject(id)}
      />
      {navOpen && (
        <ResizeHandle
          side="left"
          label="Resize sidebar"
          value={sidebarWidth}
          min={MIN_SIDEBAR_WIDTH}
          max={MAX_SIDEBAR_WIDTH}
          defaultValue={DEFAULT_SIDEBAR_WIDTH}
          onChange={handleSidebarResize}
          onCommit={handleSidebarCommit}
          onReset={handleSidebarReset}
        />
      )}
      {(navOpen || swipe.dragging) && (
        <button
          className={`nav-scrim ${swipe.swiped ? 'nav-scrim-swiped' : ''}`}
          aria-label="Close session panel"
          onClick={() => setNavOpen(false)}
        />
      )}
      {officeId !== null ? (
        sessionOffice ? (
          <SessionOfficePage
            chatId={officeId}
            navOpen={navOpen}
            onToggleNav={() => setNavOpen((o) => !o)}
          />
        ) : (
          <Navigate to={pathForChat(officeId)} replace />
        )
      ) : onSharedOfficePage ? (
        sharedOffice ? (
          <SharedOfficePage navOpen={navOpen} onToggleNav={() => setNavOpen((o) => !o)} />
        ) : (
          <Navigate to="/" replace />
        )
      ) : externalId !== null ? (
        <ExternalSessionView
          sessionId={externalId}
          navOpen={navOpen}
          onToggleNav={() => setNavOpen((o) => !o)}
        />
      ) : onExternalList ? (
        <ExternalSessionsPage navOpen={navOpen} onToggleNav={() => setNavOpen((o) => !o)} />
      ) : projectHomeId !== null ? (
        <ProjectHomePage
          projectId={projectHomeId}
          navOpen={navOpen}
          onToggleNav={() => setNavOpen((o) => !o)}
        />
      ) : onActivityPage ? (
        <ActivityPage
          sessions={sessions}
          navOpen={navOpen}
          onToggleNav={() => setNavOpen((o) => !o)}
        />
      ) : onAnalyticsPage ? (
        <AnalyticsPage navOpen={navOpen} onToggleNav={() => setNavOpen((o) => !o)} />
      ) : onChatsPage ? (
        <ChatsPage
          chats={sessions}
          navOpen={navOpen}
          onToggleNav={() => setNavOpen((o) => !o)}
          onNew={() => sessionController.startDraft()}
        />
      ) : (
        <SplitView
          navOpen={navOpen}
          onToggleNav={() => setNavOpen((o) => !o)}
          isDraft={isDraft}
          sidebarWidth={navOpen ? sidebarWidth : collapsedSidebarWidth(window.innerWidth)}
          supported={splitSupported}
        />
      )}
      <ShortcutsModal open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
    </div>
  );

  if (!isDesktop()) return layout;
  return (
    <div className="app-shell">
      <DesktopTitlebar
        navOpen={navOpen}
        onToggleNav={() => setNavOpen((o) => !o)}
        onSearch={() => {
          setShortcutsOpen(false);
          setSearchOpen((o) => !o);
        }}
      />
      {layout}
    </div>
  );
}
