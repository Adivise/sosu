import { useState } from 'react';
import { AlertTriangle } from 'lucide-react';

const GeneralSettingsTab = ({
  onClearCache,
  onClose,
  scanAllMaps,
  setScanAllMaps,
  itemsPerPage,
  setItemsPerPage,
  closeToTray,
  onSetCloseToTray,
  askBeforeClose,
  onSetAskBeforeClose,
  totalScanned = 0,
  stableCount = 0,
  lazerCount = 0,
  crossfadeDuration = 8,
  setCrossfadeDuration,
}) => {
  const [pendingScanAllMaps, setPendingScanAllMaps] = useState(null);

  return (
    <>
      {/* MUSIC LIBRARY STATS SECTION */}
      <div className="settings-section settings-card">
        <h3 className="settings-section-title">Music Library</h3>
        <p className="settings-section-sub">Automatically detected from osu!stable and osu!lazer on this PC.</p>
        <div
          className="settings-folder-stats"
          style={{
            marginTop: '10px',
            padding: '12px 14px',
            background: 'rgba(255, 255, 255, 0.05)',
            borderRadius: '10px',
            display: 'grid',
            gridTemplateColumns: 'repeat(3, minmax(0, 1fr))',
            gap: '12px',
          }}
        >
          <div>
            <div style={{ fontSize: '12px', color: 'rgba(255, 255, 255, 0.55)', marginBottom: '4px' }}>Total Songs</div>
            <div style={{ fontSize: '18px', fontWeight: 700, color: 'var(--accent-color)' }}>
              {totalScanned.toLocaleString()}
            </div>
          </div>
          <div>
            <div style={{ fontSize: '12px', color: 'rgba(255, 255, 255, 0.55)', marginBottom: '4px' }}>osu!stable</div>
            <div style={{ fontSize: '18px', fontWeight: 700, color: '#fff' }}>
              {stableCount.toLocaleString()}
            </div>
          </div>
          <div>
            <div style={{ fontSize: '12px', color: 'rgba(255, 255, 255, 0.55)', marginBottom: '4px' }}>osu!lazer</div>
            <div style={{ fontSize: '18px', fontWeight: 700, color: '#ff66aa' }}>
              {lazerCount.toLocaleString()}
            </div>
          </div>
        </div>
      </div>

      {/* SCAN SETTINGS SECTION */}
      <div className="settings-section settings-card">
        <h3 className="settings-section-title">Scan Settings</h3>
        <p className="settings-section-sub">Configure how beatmaps are scanned.</p>
        <div className="settings-item">
          <label className="toggle-switch">
            <input 
              type="checkbox" 
              checked={scanAllMaps} 
              onChange={(e) => {
                setPendingScanAllMaps(e.target.checked);
              }} 
            />
            <span className="switch-slider"></span>
          </label>
          <span className="settings-discord-desc">
            Scan all beatmaps (including those without beatmapId). When disabled, only beatmaps with valid beatmapId will be scanned.
          </span>
        </div>
      </div>

      {pendingScanAllMaps !== null && (
        <div
          onClick={() => setPendingScanAllMaps(null)}
          style={{
            position: 'fixed',
            inset: 0,
            zIndex: 9999,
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
              border: '1px solid rgba(255, 255, 255, 0.16)',
              borderRadius: 12,
              padding: '20px 22px',
              boxShadow: '0 20px 50px rgba(0, 0, 0, 0.65)',
              color: '#fff',
            }}
          >
            <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 10 }}>
              <AlertTriangle size={20} color="var(--accent-color, #1db954)" />
              <h4 style={{ margin: 0, fontSize: 16, fontWeight: 700 }}>Change Scan Mode?</h4>
            </div>
            <p style={{ margin: '0 0 18px 0', fontSize: 13.5, lineHeight: 1.5, color: 'rgba(255,255,255,0.78)' }}>
              {pendingScanAllMaps
                ? 'Enable scanning all beatmaps (including local/unsubmitted maps without beatmapId)? This will clear the scan cache and rescan your library.'
                : 'Disable scanning maps without beatmapId? This will clear the scan cache and rescan your library.'}
            </p>
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 10 }}>
              <button
                type="button"
                className="settings-button"
                onClick={() => setPendingScanAllMaps(null)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="settings-button primary"
                onClick={() => {
                  const next = pendingScanAllMaps;
                  setPendingScanAllMaps(null);
                  setScanAllMaps(next);
                  onClearCache(next);
                  onClose();
                }}
              >
                Confirm & Rescan
              </button>
            </div>
          </div>
        </div>
      )}

      {/* CROSSFADE SECTION */}
      {setCrossfadeDuration && (
        <div className="settings-section settings-card">
          <h3 className="settings-section-title">Crossfade</h3>
          <p className="settings-section-sub">Smoothly fade out the current song and fade in the next track (0 = Off).</p>
          <div className="duration-control-container">
            <div className="duration-control">
              <label className="duration-label">Crossfade Duration:</label>
              <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                <input
                  type="range"
                  min="0"
                  max="8"
                  step="1"
                  value={crossfadeDuration}
                  onChange={(e) => setCrossfadeDuration(Number(e.target.value) || 0)}
                  style={{ accentColor: 'var(--accent-color)', width: '180px', cursor: 'pointer' }}
                />
                <span className="duration-unit">
                  {crossfadeDuration > 0 ? `${crossfadeDuration}s` : 'Off'}
                </span>
              </div>
            </div>
          </div>
        </div>
      )}

      {/* SONGS PER PAGE SECTION */}
      <div className="settings-section settings-card">
        <h3 className="settings-section-title">Songs Per Page</h3>
        <p className="settings-section-sub">Set the number of songs to display per page.</p>
        
        <div className="duration-control-container">
          <div className="duration-control">
            <label className="duration-label">
              Songs Per Page:
            </label>
            <div style={{ display: 'flex', alignItems: 'center' }}>
              <input 
                type="number" 
                min="10" 
                max="500" 
                step="10" 
                value={itemsPerPage} 
                onChange={e => setItemsPerPage(Math.max(10, Number(e.target.value) || 50))}
                className="duration-input"
              /> 
              <span className="duration-unit">songs</span>
            </div>
          </div>
        </div>
      </div>

      {/* WINDOW BEHAVIOR SECTION */}
      <div className="settings-section settings-card">
        <h3 className="settings-section-title">Window Behavior</h3>
        <p className="settings-section-sub">Customize how the app closes and minimizes.</p>
        
        <div className="settings-item">
          <label className="toggle-switch">
            <input 
              type="checkbox" 
              checked={closeToTray} 
              onChange={(e) => onSetCloseToTray(e.target.checked)} 
            />
            <span className="switch-slider"></span>
          </label>
          <span className="settings-discord-desc">
            Keep the app running in the background - minimize to system tray instead of closing.
          </span>
        </div>

        <div className="settings-item" style={{ marginTop: '12px' }}>
          <label className="toggle-switch">
            <input 
              type="checkbox" 
              checked={askBeforeClose} 
              onChange={(e) => onSetAskBeforeClose(e.target.checked)} 
            />
            <span className="switch-slider"></span>
          </label>
          <span className="settings-discord-desc">
            Show a confirmation dialog before closing the app.
          </span>
        </div>
      </div>

    </>
  );
};

export default GeneralSettingsTab;
