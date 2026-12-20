export interface DesktopServerInfo {
  url: string;
  lanUrl?: string;
}

export interface DesktopSettingsSnapshot {
  lanAccess: boolean;
  lanPort: number;
  lanUrls: string[];
  openAtLogin: boolean;
  canSetOpenAtLogin: boolean;
  appVersion: string;
}

export interface LanAccessResult {
  ok: boolean;
  error?: string;
  settings: DesktopSettingsSnapshot;
}

export interface KiroDesktopBridge {
  isDesktop: boolean;
  platform: string;
  pickDirectory(): Promise<string | null>;
  openExternal(url: string): Promise<boolean | void>;
  getServerInfo(): Promise<DesktopServerInfo>;
  getDesktopSettings?(): Promise<DesktopSettingsSnapshot>;
  setOpenAtLogin?(enabled: boolean): Promise<DesktopSettingsSnapshot>;
  setLanAccess?(enabled: boolean): Promise<LanAccessResult>;
  copyLanToken?(): Promise<{ ok: boolean }>;
}

interface TauriInternals {
  invoke: <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
}

declare global {
  interface Window {
    kiroDesktop?: KiroDesktopBridge;
    __TAURI_INTERNALS__?: TauriInternals;
  }
}

function detectTauriPlatform(): string {
  const nav =
    typeof window !== 'undefined'
      ? window.navigator
      : typeof navigator !== 'undefined'
        ? navigator
        : undefined;
  if (!nav) return 'linux';
  const raw = `${nav.platform ?? ''} ${nav.userAgent ?? ''}`.toLowerCase();
  if (raw.includes('mac')) return 'darwin';
  if (raw.includes('win')) return 'win32';
  return 'linux';
}

function createTauriFallbackBridge(internals: TauriInternals): KiroDesktopBridge {
  const invoke = internals.invoke.bind(internals);
  return {
    isDesktop: true,
    platform: detectTauriPlatform(),
    pickDirectory: () => invoke<string | null>('pick_directory'),
    openExternal: (url: string) => invoke<boolean>('open_external', { url }),
    getServerInfo: () => invoke<DesktopServerInfo>('get_server_info'),
    getDesktopSettings: () => invoke<DesktopSettingsSnapshot>('get_desktop_settings'),
    setOpenAtLogin: (enabled: boolean) =>
      invoke<DesktopSettingsSnapshot>('set_open_at_login', { enabled }),
    setLanAccess: (enabled: boolean) =>
      invoke<LanAccessResult>('set_lan_access', { enabled }),
    copyLanToken: () => invoke<{ ok: boolean }>('copy_lan_token'),
  };
}

function getBridge(): KiroDesktopBridge | undefined {
  if (typeof window === 'undefined') return undefined;
  if (window.kiroDesktop !== undefined) {
    return window.kiroDesktop?.isDesktop ? window.kiroDesktop : undefined;
  }
  const tauri = window.__TAURI_INTERNALS__;
  if (tauri && typeof tauri.invoke === 'function') {
    return createTauriFallbackBridge(tauri);
  }
  return undefined;
}

/**
 * Applies desktop shell document markers (`data-desktop="mac" | "other"`) and unregisters
 * any prior PWA service worker. Returns `true` when running inside Electron or Tauri.
 */
export function applyDesktopDocumentSetup(
  doc: Document | undefined = typeof document !== 'undefined' ? document : undefined,
  nav: Navigator | undefined = typeof navigator !== 'undefined' ? navigator : undefined,
): boolean {
  if (!isDesktop()) return false;
  if (doc?.documentElement) {
    doc.documentElement.dataset.desktop = isMacDesktop() ? 'mac' : 'other';
  }
  if (nav && 'serviceWorker' in nav && typeof nav.serviceWorker?.getRegistrations === 'function') {
    nav.serviceWorker
      .getRegistrations()
      .then((regs) => Promise.all(regs.map((r) => r.unregister())))
      .catch(() => {});
  }
  return true;
}

export function isDesktop(): boolean {
  return Boolean(getBridge());
}

export function isMacDesktop(): boolean {
  return getBridge()?.platform === 'darwin';
}

export async function pickDirectory(): Promise<string | null> {
  const bridge = getBridge();
  if (!bridge) return null;
  return bridge.pickDirectory();
}

export async function openExternal(url: string): Promise<void> {
  const bridge = getBridge();
  if (bridge) {
    await bridge.openExternal(url);
    return;
  }
  if (typeof window !== 'undefined' && typeof window.open === 'function') {
    window.open(url, '_blank', 'noopener,noreferrer');
  }
}

export async function getDesktopServerInfo(): Promise<DesktopServerInfo | null> {
  const bridge = getBridge();
  if (!bridge) return null;
  return bridge.getServerInfo();
}

export async function getDesktopSettings(): Promise<DesktopSettingsSnapshot | null> {
  const bridge = getBridge();
  if (!bridge || typeof bridge.getDesktopSettings !== 'function') return null;
  return bridge.getDesktopSettings();
}

export async function setOpenAtLogin(enabled: boolean): Promise<DesktopSettingsSnapshot | null> {
  const bridge = getBridge();
  if (!bridge || typeof bridge.setOpenAtLogin !== 'function') return null;
  return bridge.setOpenAtLogin(enabled);
}

export async function setLanAccess(enabled: boolean): Promise<LanAccessResult | null> {
  const bridge = getBridge();
  if (!bridge || typeof bridge.setLanAccess !== 'function') return null;
  return bridge.setLanAccess(enabled);
}

export async function copyLanToken(): Promise<{ ok: boolean }> {
  const bridge = getBridge();
  if (!bridge || typeof bridge.copyLanToken !== 'function') return { ok: false };
  return bridge.copyLanToken();
}
