import { useEffect, useRef } from 'react';

/** The width at and below which a side panel is a sheet over the page. */
const PHONE_QUERY = '(max-width: 768px)';

/**
 * On a phone, the sessions drawer and the workspace panel are sheets over the chat.
 * A sheet closes the way a phone user expects: with Escape, and with the system Back
 * button, which otherwise navigated away (out of the chat, or out of Desk).
 *
 * Back is caught with one history entry that the open sheet owns; when the sheet is
 * closed any other way (its X, a tap outside), that entry is removed again, so the
 * history stays as it was. Wider screens are left alone.
 */
export function usePhoneSheetDismiss(open: boolean, close: () => void): void {
  const closeRef = useRef(close);
  closeRef.current = close;
  useEffect(() => {
    if (!open || typeof window === 'undefined') return;
    if (!window.matchMedia?.(PHONE_QUERY).matches) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') closeRef.current();
    };
    window.history.pushState({ ...(window.history.state ?? {}), deskSheet: true }, '');
    const onPop = () => closeRef.current();
    window.addEventListener('keydown', onKey);
    window.addEventListener('popstate', onPop);
    return () => {
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('popstate', onPop);
      // Closed without Back: drop the entry this sheet pushed.
      if (window.history.state?.deskSheet) window.history.back();
    };
  }, [open]);
}
