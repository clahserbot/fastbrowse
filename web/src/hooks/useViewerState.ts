import { useCallback, useState } from 'react';
import { emptyViewer, useWorkspace, type ViewerState } from '../store/workspace';

/**
 * Viewer state (zoom, rotation, playback position, …) lives in the tab so that
 * switching tabs preserves it. QuickLook has no tab, so it keeps local state.
 */
export function useViewerState(tabId?: string): [ViewerState, (patch: Partial<ViewerState>) => void] {
  const stored = useWorkspace((s) => (tabId ? s.tabs.find((t) => t.id === tabId)?.viewer : undefined));
  const [local, setLocal] = useState<ViewerState>(emptyViewer());
  const patch = useCallback(
    (p: Partial<ViewerState>) => {
      if (tabId) useWorkspace.getState().setViewer(tabId, p);
      else setLocal((s) => ({ ...s, ...p }));
    },
    [tabId],
  );
  return [stored ?? local, patch];
}
