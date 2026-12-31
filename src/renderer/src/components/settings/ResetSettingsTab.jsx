import React, { useState, useEffect } from 'react';
import { RotateCcw, Trash2, AlertTriangle } from 'lucide-react';

const ResetSettingsTab = ({
  onResetSettings,
  onResetFull,
  onClearCache,
  onClose,
}) => {
  const [pendingAction, setPendingAction] = useState(null);
  const [isRunning, setIsRunning] = useState(false);
  const [statusMessage, setStatusMessage] = useState(null);
  const [overlaySupported, setOverlaySupported] = useState(true);

  useEffect(() => {
    window.electronAPI?.overlayGetStatus?.()
      .then((st) => {
        if (st && st.supported === false) setOverlaySupported(false);
      })
      .catch(() => {});
  }, []);

  const runConfirmedAction = async () => {
    if (!pendingAction || isRunning) return;
    setIsRunning(true);
    setStatusMessage(null);
    const action = pendingAction;
    try {
      if (action.id === 'clear-widgets') {
        const result = await window.electronAPI?.clearAllWidgets?.();
        if (result?.success) {
          setStatusMessage({ type: 'success', text: 'All widgets cleared successfully.' });
        } else {
          setStatusMessage({ type: 'error', text: 'Error clearing widgets: ' + (result?.error || 'Unknown error') });
        }
      } else if (action.id === 'clear-overlays') {
        const result = await window.electronAPI?.clearAllOverlays?.();
        if (result?.success) {
          setStatusMessage({ type: 'success', text: 'All overlays cleared successfully.' });
        } else {
          setStatusMessage({ type: 'error', text: 'Error clearing overlays: ' + (result?.error || 'Unknown error') });
        }
      } else if (action.id === 'clear-cache') {
        setPendingAction(null);
        if (onClearCache) onClearCache();
        onClose?.();
        return;
      } else if (action.id === 'reset-settings') {
        setPendingAction(null);
        if (onResetSettings) await onResetSettings();
        onClose?.();
        return;
      } else if (action.id === 'reset-full') {
        setPendingAction(null);
        if (onResetFull) await onResetFull();
        onClose?.();
        return;
      }
      setPendingAction(null);
    } catch (err) {
      setStatusMessage({ type: 'error', text: 'Operation failed: ' + (err?.message || String(err)) });
      setPendingAction(null);
    } finally {
      setIsRunning(false);
    }
  };

  return (
    <>
      {statusMessage && (
        <div
          style={{
            padding: '10px 14px',
            borderRadius: 8,
            marginBottom: 14,
            fontSize: 13,
            fontWeight: 600,
            background: statusMessage.type === 'success' ? 'rgba(29, 185, 84, 0.14)' : 'rgba(232, 17, 35, 0.16)',
            border: `1px solid ${statusMessage.type === 'success' ? 'rgba(29, 185, 84, 0.45)' : 'rgba(232, 17, 35, 0.5)'}`,
            color: statusMessage.type === 'success' ? '#7ef0a6' : '#ff8a93',
          }}
        >
          {statusMessage.text}
        </div>
      )}

      {/* CLEAR WIDGETS SECTION */}
      <div className="settings-section settings-card danger-zone">
        <h3 className="settings-section-title danger">Clear Widgets</h3>
        <p className="settings-section-sub danger">Remove all downloaded widget themes (default theme will remain).</p>
        <div style={{ display: 'flex', gap: 8 }}>
          <button
            type="button"
            className="settings-button danger"
            onClick={() =>
              setPendingAction({
                id: 'clear-widgets',
                title: 'Clear Widgets',
                message: 'Delete all downloaded widget themes? The default theme will remain. This action cannot be undone.',
                confirmLabel: 'Clear Widgets',
              })
            }
          >
            <Trash2 size={16} /> Clear Widgets
          </button>
        </div>
      </div>

      {/* CLEAR OVERLAYS SECTION (Windows only) */}
      {overlaySupported && (
      <div className="settings-section settings-card danger-zone">
        <h3 className="settings-section-title danger">Clear Overlays</h3>
        <p className="settings-section-sub danger">Remove all installed osu! overlays from the overlays folder.</p>
        <div style={{ display: 'flex', gap: 8 }}>
          <button
            type="button"
            className="settings-button danger"
            onClick={() =>
              setPendingAction({
                id: 'clear-overlays',
                title: 'Clear Overlays',
                message: 'Delete all installed overlays? You can reinstall them anytime from Browse Overlays. This action cannot be undone.',
                confirmLabel: 'Clear Overlays',
              })
            }
          >
            <Trash2 size={16} /> Clear Overlays
          </button>
        </div>
      </div>
      )}

      {/* CLEAR CACHE SECTION */}
      <div className="settings-section settings-card danger-zone">
        <h3 className="settings-section-title danger">Clear Songs Cache</h3>
        <p className="settings-section-sub danger">Clear all cached beatmap metadata and rescan your osu! Songs folder.</p>
        <div style={{ display: 'flex', gap: 8 }}>
          <button
            type="button"
            className="settings-button danger"
            onClick={() =>
              setPendingAction({
                id: 'clear-cache',
                title: 'Clear Songs Cache',
                message: 'Clear all cached beatmap metadata and rescan your osu! Songs folder? This may take a while depending on your library size.',
                confirmLabel: 'Rescan & Clear Cache',
              })
            }
          >
            <Trash2 size={16} /> Rescan & Clear Cache
          </button>
        </div>
      </div>

      {/* SETTINGS RESET SECTION */}
      <div className="settings-section settings-card danger-zone">
        <h3 className="settings-section-title danger">Settings Reset</h3>
        <p className="settings-section-sub danger">Reset settings only (visuals, filters, playback options). Your library data stays intact.</p>
        <div style={{ display: 'flex', gap: 8 }}>
          <button
            type="button"
            className="settings-button danger"
            onClick={() =>
              setPendingAction({
                id: 'reset-settings',
                title: 'Reset Settings',
                message: 'Reset all settings to defaults? This will NOT delete playlists, favorites, or songs cache.',
                confirmLabel: 'Reset Settings',
              })
            }
          >
            <RotateCcw size={16} /> Reset Settings
          </button>
        </div>
      </div>

      {/* FULL RESET SECTION */}
      <div className="settings-section settings-card danger-zone">
        <h3 className="settings-section-title danger">Full Reset</h3>
        <p className="settings-section-sub danger">Clear everything: settings, playlists, favorites, cache, widgets, overlays, and profiles.</p>
        <div style={{ display: 'flex', gap: 8 }}>
          <button
            type="button"
            className="settings-button danger"
            onClick={() =>
              setPendingAction({
                id: 'reset-full',
                title: 'Full Reset',
                message: 'Delete ALL local data, settings, playlists, favorites, cache, widgets, overlays, and profiles? This action cannot be undone.',
                confirmLabel: 'Full Reset',
              })
            }
          >
            <RotateCcw size={16} /> Full Reset
          </button>
        </div>
      </div>

      {pendingAction && (
        <div
          onClick={() => { if (!isRunning) setPendingAction(null); }}
          style={{
            position: 'fixed',
            inset: 0,
            zIndex: 10050,
            background: 'rgba(0, 0, 0, 0.7)',
            backdropFilter: 'blur(4px)',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            padding: 16,
          }}
        >
          <div
            onClick={(e) => e.stopPropagation()}
            style={{
              width: '100%',
              maxWidth: 420,
              background: '#1a1a20',
              border: '1px solid rgba(232, 17, 35, 0.45)',
              borderRadius: 12,
              padding: '20px 22px',
              boxShadow: '0 20px 50px rgba(0, 0, 0, 0.65)',
              color: '#fff',
            }}
          >
            <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 10 }}>
              <AlertTriangle size={20} color="#ff5c6c" />
              <h4 style={{ margin: 0, fontSize: 16, fontWeight: 700 }}>{pendingAction.title}</h4>
            </div>
            <p style={{ margin: '0 0 18px 0', fontSize: 13.5, lineHeight: 1.5, color: 'rgba(255,255,255,0.78)' }}>
              {pendingAction.message}
            </p>
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 10 }}>
              <button
                type="button"
                className="settings-button"
                disabled={isRunning}
                onClick={() => setPendingAction(null)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="settings-button danger"
                disabled={isRunning}
                onClick={runConfirmedAction}
              >
                {isRunning ? 'Working...' : pendingAction.confirmLabel}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
};

export default ResetSettingsTab;
