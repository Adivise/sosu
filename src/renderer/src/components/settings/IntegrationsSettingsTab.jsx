import React, { useState, useEffect, useCallback } from 'react';
import { Monitor, Power, Copy, Check, Layers, ExternalLink } from 'lucide-react';

const IntegrationsSettingsTab = ({
  discordRpcEnabled,
  onSetDiscordRpcEnabled,
  widgetServerEnabled,
  onSetWidgetServerEnabled,
  overlayServerEnabled,
  onSetOverlayServerEnabled,
}) => {
  const [widgetServerRunning, setWidgetServerRunning] = useState(widgetServerEnabled);
  const [widgetUrl, setWidgetUrl] = useState(widgetServerEnabled ? 'http://localhost:3737/docs' : '');
  const [copySuccess, setCopySuccess] = useState(false);
  const [serverOperation, setServerOperation] = useState(null);

  // osu! Overlay Server (tosu!-compatible, independent from Widget Server, Windows only)
  const [overlaySupported, setOverlaySupported] = useState(true);
  const [overlayRunning, setOverlayRunning] = useState(Boolean(overlayServerEnabled));
  const [overlayManagedByApp, setOverlayManagedByApp] = useState(false);
  const [overlayExternalRunning, setOverlayExternalRunning] = useState(false);
  const [overlayOperation, setOverlayOperation] = useState(null);
  const [overlayPort, setOverlayPort] = useState(24050);
  const [overlayManagerUrl, setOverlayManagerUrl] = useState('http://localhost:24050/overlays');
  const [overlayCopySuccess, setOverlayCopySuccess] = useState(false);
  const [shortcutState, setShortcutState] = useState('idle');

  const refreshOverlayStatus = useCallback(async () => {
    if (!window.electronAPI?.overlayGetStatus) return;
    try {
      const st = await window.electronAPI.overlayGetStatus();
      const supported = st?.supported !== false;
      setOverlaySupported(supported);
      if (!supported) {
        setOverlayRunning(false);
        setOverlayManagedByApp(false);
        setOverlayExternalRunning(false);
        return;
      }
      const isRunning = Boolean(st?.running);
      const isManaged = Boolean(st?.managedByApp);
      const isExternal = Boolean(st?.externalRunning) || (isRunning && !isManaged);
      setOverlayRunning(isRunning);
      setOverlayManagedByApp(isManaged);
      setOverlayExternalRunning(isExternal);
      if (st?.port) setOverlayPort(st.port);
      if (st?.managerUrl) {
        setOverlayManagerUrl(st.managerUrl);
      } else if (st?.port) {
        setOverlayManagerUrl(`http://localhost:${st.port}/overlays`);
      }
    } catch (e) {
      console.error('Failed to get overlay status:', e);
    }
  }, []);

  useEffect(() => {
    refreshOverlayStatus();
    const timer = setInterval(refreshOverlayStatus, 2500);
    return () => clearInterval(timer);
  }, [refreshOverlayStatus]);

  const handleStartOverlayServer = async () => {
    if (!window.electronAPI?.overlayStartServer || overlayOperation || overlayRunning) return;
    setOverlayOperation('starting');
    try {
      const result = await window.electronAPI.overlayStartServer(overlayPort || 24050);
      if (result?.success) {
        setOverlayRunning(true);
        setOverlayManagedByApp(true);
        setOverlayExternalRunning(false);
        if (result.port) setOverlayPort(result.port);
        if (result.managerUrl) setOverlayManagerUrl(result.managerUrl);
        onSetOverlayServerEnabled?.(true);
      } else {
        await refreshOverlayStatus();
        if (result?.alreadyRunning) {
          alert('Overlay server is already running on port ' + (overlayPort || 24050) + '.');
        } else if (result?.error) {
          alert('Failed to start overlay server: ' + result.error);
        }
      }
    } catch (e) {
      console.error('Failed to start overlay server:', e);
      alert('Failed to start overlay server: ' + (e?.message || e));
    } finally {
      setOverlayOperation(null);
    }
  };

  const handleStopOverlayServer = async () => {
    if (!window.electronAPI?.overlayStopServer || overlayOperation || !overlayManagedByApp) return;
    setOverlayOperation('stopping');
    try {
      const result = await window.electronAPI.overlayStopServer();
      if (result?.success) {
        setOverlayRunning(false);
        setOverlayManagedByApp(false);
        setOverlayExternalRunning(false);
        onSetOverlayServerEnabled?.(false);
      }
      await refreshOverlayStatus();
    } catch (e) {
      console.error('Failed to stop overlay server:', e);
    } finally {
      setOverlayOperation(null);
    }
  };

  const handleCreateOverlayShortcut = async () => {
    if (!window.electronAPI?.createOverlayShortcut || shortcutState === 'creating') return;
    setShortcutState('creating');
    try {
      const result = await window.electronAPI.createOverlayShortcut();
      if (result?.success) {
        setShortcutState('created');
        setTimeout(() => setShortcutState('idle'), 2500);
      } else {
        setShortcutState('idle');
        alert('Failed to create overlay shortcut: ' + (result?.error || 'Unknown error'));
      }
    } catch (e) {
      setShortcutState('idle');
      alert('Failed to create overlay shortcut: ' + (e?.message || e));
    }
  };

  const overlayDocsUrl = `http://localhost:${overlayPort || 24050}/docs`;

  const handleCopyOverlayUrl = () => {
    navigator.clipboard.writeText(overlayDocsUrl);
    setOverlayCopySuccess(true);
    setTimeout(() => setOverlayCopySuccess(false), 2000);
  };

  useEffect(() => {
    setWidgetServerRunning(widgetServerEnabled);
    setWidgetUrl(widgetServerEnabled ? 'http://localhost:3737/docs' : '');
  }, [widgetServerEnabled]);

  const handleStartServer = async () => {
    if (window.electronAPI && !serverOperation) {
      setServerOperation('starting');
      const result = await window.electronAPI.widgetStartServer(3737);
      if (result.success) {
        setWidgetServerRunning(true);
        setWidgetUrl(result.url + '/docs');
        onSetWidgetServerEnabled(true);
      } else {
        alert('Failed to start widget server: ' + result.error);
      }
      setServerOperation(null);
    }
  };

  const handleStopServer = async () => {
    if (window.electronAPI && !serverOperation) {
      setServerOperation('stopping');
      
      const result = await window.electronAPI.widgetStopServer();
      if (result.success) {
        setWidgetServerRunning(false);
        setWidgetUrl('');
        onSetWidgetServerEnabled(false);
      } else {
        console.error('Failed to stop widget server:', result.error);
      }
      setServerOperation(null);
    }
  };

  const handleCopyUrl = () => {
    const urlToCopy = widgetUrl || 'http://localhost:3737/docs';
    navigator.clipboard.writeText(urlToCopy);
    setCopySuccess(true);
    setTimeout(() => setCopySuccess(false), 2000);
  };

  return (
    <>
      {/* DISCORD RPC SECTION */}
      <div className="settings-section settings-card">
        <h3 className="settings-section-title">Discord Rich Presence</h3>
        <p className="settings-section-sub">Show current song on your Discord profile while playing.</p>
        <div className="settings-item">
          <label className="toggle-switch">
            <input type="checkbox" checked={discordRpcEnabled} onChange={e => onSetDiscordRpcEnabled(e.target.checked)} />
            <span className="switch-slider"></span>
          </label>
          <span className="settings-discord-desc">Enable Discord integration to display now-playing information.</span>
        </div>
      </div>

      {/* WIDGET SERVER SECTION */}
      <div className="settings-section settings-card">
        <h3 className="settings-section-title">
          <Monitor size={18} />
          Widget Server
          {widgetServerRunning && (
            <span className="widget-status-badge">
              <span className="status-dot-inline"></span>
              Running
            </span>
          )}
        </h3>
        <p className="settings-section-sub">
          Start a local HTTP + WebSocket server to display now-playing info in OBS, StreamLabs, or any browser source.
        </p>
        
        <div className="widget-server-actions">
          <button 
            className={`settings-button widget-power-btn ${widgetServerRunning ? 'active' : ''} ${serverOperation ? 'loading' : ''}`}
            onClick={widgetServerRunning ? handleStopServer : handleStartServer}
            disabled={serverOperation !== null}
            style={{ pointerEvents: serverOperation ? 'none' : 'auto' }}
          >
            <Power size={16} />
            {serverOperation === 'starting' && 'Starting...'}
            {serverOperation === 'stopping' && 'Stopping...'}
            {!serverOperation && (widgetServerRunning ? 'Stop Server' : 'Start Server')}
          </button>
          
          {widgetServerRunning && (
            <button 
              className="settings-button widget-browse-btn"
              onClick={() => window.electronAPI.openExternal('http://localhost:3737/widgets')}
            >
              <Monitor size={16} />
              Browse Widgets
            </button>
          )}
        </div>
      </div>

      {widgetServerRunning && (
        <>
          <div className="settings-section settings-card widget-info-card">
            <h3 className="widget-info-title">
              <span className="widget-info-icon">📡</span>
              API Widget Document
            </h3>
            <p className="settings-section-sub">
              View all endpoints, WebSocket protocol, and integration guides
            </p>
            
            <div className="widget-url-container">
              <input 
                type="text" 
                readOnly 
                value={widgetUrl || 'http://localhost:3737/docs'} 
                className="widget-url-input"
                onClick={(e) => e.target.select()}
              />
              <button 
                className={`settings-button copy-button ${copySuccess ? 'copied' : ''}`}
                onClick={handleCopyUrl}
              >
                {copySuccess ? <Check size={16} /> : <Copy size={16} />}
                {copySuccess ? 'Copied!' : 'Copy'}
              </button>
            </div>
          </div>
        </>
      )}

      {/* OVERLAY SERVER SECTION (Windows only) */}
      {overlaySupported && (
      <>
      <div className="settings-section settings-card">
        <h3 className="settings-section-title">
          <Layers size={18} />
          Overlay Server
          {overlayRunning && (
            <span className="widget-status-badge">
              <span className="status-dot-inline"></span>
              {overlayExternalRunning ? 'Running (Shortcut)' : 'Running'}
            </span>
          )}
        </h3>
        <p className="settings-section-sub">
          Run the tosu!-compatible HTTP + WebSocket overlay server directly from here or via the <strong>sosu! overlay</strong> Desktop shortcut.
        </p>

        <div className="widget-server-actions">
          {overlayManagedByApp ? (
            <button
              className={`settings-button widget-power-btn active ${overlayOperation ? 'loading' : ''}`}
              onClick={handleStopOverlayServer}
              disabled={overlayOperation !== null}
            >
              <Power size={16} />
              {overlayOperation === 'stopping' ? 'Stopping...' : 'Stop Server'}
            </button>
          ) : (
            <button
              className={`settings-button widget-power-btn ${overlayOperation ? 'loading' : ''}`}
              onClick={handleStartOverlayServer}
              disabled={overlayRunning || overlayOperation !== null}
              title={overlayExternalRunning ? 'Overlay server is already running externally' : 'Start Overlay Server'}
            >
              <Power size={16} />
              {overlayOperation === 'starting'
                ? 'Starting...'
                : overlayExternalRunning
                  ? 'Already Running'
                  : 'Start Server'}
            </button>
          )}

          <button
            className={`settings-button widget-shortcut-btn ${shortcutState === 'created' ? 'created' : ''}`}
            onClick={handleCreateOverlayShortcut}
            disabled={shortcutState === 'creating'}
          >
            {shortcutState === 'created' ? <Check size={16} /> : <ExternalLink size={16} />}
            {shortcutState === 'creating'
              ? 'Creating...'
              : shortcutState === 'created'
                ? 'Shortcut Created!'
                : 'Create Shortcut'}
          </button>

          {overlayRunning && (
            <button
              className="settings-button widget-browse-btn"
              onClick={() => window.electronAPI.openExternal(overlayManagerUrl)}
            >
              <Layers size={16} />
              Browse Overlays
            </button>
          )}
        </div>

        {overlayExternalRunning && (
          <p className="settings-section-sub overlay-external-note">
            Overlay server is currently running via an external instance (e.g., Desktop shortcut). Close that window first if you want to start it from Settings.
          </p>
        )}
      </div>

      {overlayRunning && (
        <div className="settings-section settings-card widget-info-card">
          <h3 className="widget-info-title">
            <span className="widget-info-icon">📡</span>
            API Overlay Document
          </h3>
          <p className="settings-section-sub">
            View all endpoints, WebSocket protocol, and integration guides
          </p>
          <div className="widget-url-container">
            <input
              type="text"
              readOnly
              value={overlayDocsUrl}
              className="widget-url-input"
              onClick={(e) => e.target.select()}
            />
            <button
              className={`settings-button copy-button ${overlayCopySuccess ? 'copied' : ''}`}
              onClick={handleCopyOverlayUrl}
            >
              {overlayCopySuccess ? <Check size={16} /> : <Copy size={16} />}
              {overlayCopySuccess ? 'Copied!' : 'Copy'}
            </button>
          </div>
        </div>
      )}
      </>
      )}
    </>
  );
};

export default IntegrationsSettingsTab;
