import { useState, useEffect, useCallback } from 'react';
import { Download, RefreshCw, Trash2, ExternalLink, CheckCircle2, ArrowUpCircle, ShieldCheck, Puzzle, FolderOpen, Plus, SlidersHorizontal, Power, Copy, Check } from 'lucide-react';
import { notifyModulesChanged } from '../../utils/moduleApi';

const KIND_LABELS = {
  window: 'Window',
  widget: 'Widget',
  overlay: 'Overlay',
  service: 'Service',
  'asset-pack': 'Asset Pack',
};

const OS_LABELS = {
  windows: 'Windows',
  macos: 'macOS',
  linux: 'Linux',
};

// Persist release/module cache across Settings modal open/close; reset only when user clicks Check
let cachedReleasesMap = {};
let cachedCheckNoticeText = '';

function formatBytes(bytes) {
  if (!bytes || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

const ModulesSettingsTab = ({
  activeSubTab = 'installed',
  onChangeSubTab = null,
}) => {
  const [modules, setModules] = useState([]);
  const [releasesById, setReleasesById] = useState(() => ({ ...cachedReleasesMap }));
  const [selectedVersionById, setSelectedVersionById] = useState({});
  const [loading, setLoading] = useState(true);
  const [checking, setChecking] = useState(false);
  const [checkNotice, setCheckNotice] = useState(cachedCheckNoticeText);
  const [busyById, setBusyById] = useState({});
  const [progressById, setProgressById] = useState({});
  const [errorMsg, setErrorMsg] = useState('');
  const [customRepo, setCustomRepo] = useState('');
  const [installingRepo, setInstallingRepo] = useState(false);

  // Per-module settings panel & generic sidecar service state
  const [openSettingsById, setOpenSettingsById] = useState({});
  const [serviceStatusById, setServiceStatusById] = useState({});
  const [servicePortById, setServicePortById] = useState({});
  const [serviceOpById, setServiceOpById] = useState({});
  const [serviceCopiedId, setServiceCopiedId] = useState(null);

  const refreshSidecarStatus = useCallback(async (moduleId) => {
    if (!window.electronAPI?.moduleServiceStatus) return;
    try {
      const st = await window.electronAPI.moduleServiceStatus(moduleId);
      if (st?.success) {
        setServiceStatusById((prev) => ({ ...prev, [moduleId]: st }));
        if (st.port) {
          setServicePortById((prev) => ({ ...prev, [moduleId]: st.port }));
        }
      }
    } catch (_) {}
  }, []);

  const handleStartSidecarService = async (mod) => {
    if (!window.electronAPI?.moduleServiceStart || serviceOpById[mod.id]) return;
    const rawPort = servicePortById[mod.id] ?? mod.service?.defaultPort ?? 3737;
    const portNum = Math.min(65535, Math.max(1024, Number(rawPort) || 3737));
    setServiceOpById((prev) => ({ ...prev, [mod.id]: 'starting' }));
    setErrorMsg('');
    try {
      const res = await window.electronAPI.moduleServiceStart(mod.id, portNum);
      if (res?.success) {
        setServiceStatusById((prev) => ({ ...prev, [mod.id]: res }));
        setServicePortById((prev) => ({ ...prev, [mod.id]: res.port || portNum }));
      } else {
        setErrorMsg(res?.error || `Failed to start ${mod.name}`);
      }
    } catch (err) {
      setErrorMsg(err?.message || String(err));
    } finally {
      setServiceOpById((prev) => {
        const next = { ...prev };
        delete next[mod.id];
        return next;
      });
    }
  };

  const handleStopSidecarService = async (moduleId) => {
    if (!window.electronAPI?.moduleServiceStop || serviceOpById[moduleId]) return;
    setServiceOpById((prev) => ({ ...prev, [moduleId]: 'stopping' }));
    setErrorMsg('');
    try {
      await window.electronAPI.moduleServiceStop(moduleId);
      await refreshSidecarStatus(moduleId);
    } catch (err) {
      setErrorMsg(err?.message || String(err));
    } finally {
      setServiceOpById((prev) => {
        const next = { ...prev };
        delete next[moduleId];
        return next;
      });
    }
  };

  const fetchReleasesForModules = useCallback(async (modList, forceRefresh = false) => {
    if (!window.electronAPI?.moduleListReleases || !Array.isArray(modList)) return;
    await Promise.all(
      modList.map(async (mod) => {
        if (!forceRefresh && Array.isArray(cachedReleasesMap[mod.id]) && cachedReleasesMap[mod.id].length > 0) {
          const cached = cachedReleasesMap[mod.id];
          setReleasesById((prev) => ({ ...prev, [mod.id]: cached }));
          setSelectedVersionById((prev) => {
            if (prev[mod.id]) return prev;
            const defaultTag = mod.installed && mod.version
              ? mod.version
              : (cached[0]?.tag || 'latest');
            return { ...prev, [mod.id]: defaultTag };
          });
          return;
        }
        try {
          const res = await window.electronAPI.moduleListReleases(mod.id, forceRefresh);
          if (res?.success && Array.isArray(res.releases)) {
            cachedReleasesMap = { ...cachedReleasesMap, [mod.id]: res.releases };
            setReleasesById((prev) => ({ ...prev, [mod.id]: res.releases }));
            setSelectedVersionById((prev) => {
              if (prev[mod.id] && !forceRefresh) return prev;
              const defaultTag = mod.installed && mod.version
                ? mod.version
                : (res.releases[0]?.tag || 'latest');
              return { ...prev, [mod.id]: defaultTag };
            });
          }
        } catch (_) {}
      })
    );
  }, []);

  const loadModules = useCallback(async (alsoEnsureReleases = false) => {
    if (!window.electronAPI?.modulesList) {
      setLoading(false);
      return;
    }
    try {
      const res = await window.electronAPI.modulesList();
      if (res?.success && Array.isArray(res.modules)) {
        setModules(res.modules);
        if (alsoEnsureReleases) {
          fetchReleasesForModules(res.modules, false);
        }
      }
    } catch (err) {
      setErrorMsg(err?.message || String(err));
    } finally {
      setLoading(false);
    }
  }, [fetchReleasesForModules]);

  useEffect(() => {
    loadModules(true);
    if (!window.electronAPI?.onModuleProgress) return;
    window.electronAPI.onModuleProgress((payload) => {
      if (!payload?.moduleId) return;
      setProgressById((prev) => ({
        ...prev,
        [payload.moduleId]: payload,
      }));
      if (payload.stage === 'ready' || payload.stage === 'error') {
        setTimeout(() => {
          setProgressById((prev) => {
            const next = { ...prev };
            delete next[payload.moduleId];
            return next;
          });
        }, 1800);
      }
    });
    return () => {
      window.electronAPI?.removeModuleProgressListener?.();
    };
  }, [loadModules]);

  const handleCheck = async () => {
    if (!window.electronAPI?.moduleCheckUpdates || checking) return;
    setChecking(true);
    setErrorMsg('');
    setCheckNotice('');
    cachedReleasesMap = {};
    try {
      const res = await window.electronAPI.moduleCheckUpdates(null);
      if (res?.success && Array.isArray(res.modules)) {
        setModules(res.modules);
        await fetchReleasesForModules(res.modules, true);
        const count = Array.isArray(res.updatesAvailable) ? res.updatesAvailable.length : 0;
        const notice = count > 0
          ? `${count} update${count > 1 ? 's' : ''} available`
          : 'All modules are up to date';
        cachedCheckNoticeText = notice;
        setCheckNotice(notice);
      }
    } catch (err) {
      setErrorMsg(err?.message || String(err));
    } finally {
      setChecking(false);
    }
  };

  const handleInstall = async (moduleId, targetVersion = null) => {
    if (!window.electronAPI?.moduleInstall || busyById[moduleId]) return;
    setBusyById((prev) => ({ ...prev, [moduleId]: 'installing' }));
    setErrorMsg('');
    try {
      const versionArg = targetVersion && targetVersion !== 'latest' ? targetVersion : null;
      const res = await window.electronAPI.moduleInstall(moduleId, versionArg);
      if (!res?.success) {
        setErrorMsg(res?.error || `Failed to install ${moduleId}`);
      } else {
        if (res.status?.version) {
          setSelectedVersionById((prev) => ({ ...prev, [moduleId]: res.status.version }));
        }
        notifyModulesChanged();
      }
      await loadModules(false);
    } catch (err) {
      setErrorMsg(err?.message || String(err));
    } finally {
      setBusyById((prev) => {
        const next = { ...prev };
        delete next[moduleId];
        return next;
      });
    }
  };

  const handleUninstall = async (moduleId) => {
    if (!window.electronAPI?.moduleUninstall || busyById[moduleId]) return;
    setBusyById((prev) => ({ ...prev, [moduleId]: 'uninstalling' }));
    setErrorMsg('');
    try {
      const res = await window.electronAPI.moduleUninstall(moduleId);
      if (!res?.success) {
        setErrorMsg(res?.error || `Failed to uninstall ${moduleId}`);
      } else {
        setServiceStatusById((prev) => {
          const next = { ...prev };
          delete next[moduleId];
          return next;
        });
        notifyModulesChanged();
      }
      await loadModules(false);
    } catch (err) {
      setErrorMsg(err?.message || String(err));
    } finally {
      setBusyById((prev) => {
        const next = { ...prev };
        delete next[moduleId];
        return next;
      });
    }
  };

  const handleAddRepo = async (e) => {
    e.preventDefault();
    const trimmed = customRepo.trim();
    if (!trimmed || installingRepo || !window.electronAPI?.moduleInstallRepo) return;
    setInstallingRepo(true);
    setErrorMsg('');
    try {
      const res = await window.electronAPI.moduleInstallRepo(trimmed, null);
      if (!res?.success) {
        setErrorMsg(res?.error || `Failed to install ${trimmed}`);
      } else {
        setCustomRepo('');
        notifyModulesChanged();
        await loadModules(true);
      }
    } catch (err) {
      setErrorMsg(err?.message || String(err));
    } finally {
      setInstallingRepo(false);
    }
  };

  const handleOpenModulesDir = () => {
    window.electronAPI?.moduleOpenDir?.();
  };

  const installedModules = modules.filter((m) => m.installed);
  const availableModules = modules.filter((m) => !m.installed);
  const visibleModules = activeSubTab === 'installed' ? installedModules : availableModules;

  return (
    <>
      <div className="modules-toolbar">
        <span className="modules-toolbar-notice">
          {checkNotice || (activeSubTab === 'installed'
            ? `${installedModules.length} installed module${installedModules.length === 1 ? '' : 's'}.`
            : 'Browse official modules or install from GitHub.')}
        </span>
        <div className="modules-toolbar-actions">
          {activeSubTab === 'installed' && (
            <button
              className="settings-button"
              onClick={handleOpenModulesDir}
              title="Open modules folder to drop in local modules"
            >
              <FolderOpen size={14} />
              Folder
            </button>
          )}
          <button
            className="settings-button"
            onClick={handleCheck}
            disabled={checking || loading}
          >
            <RefreshCw size={14} className={checking ? 'spin-icon' : ''} />
            {checking ? 'Checking...' : 'Check'}
          </button>
        </div>
      </div>

      {activeSubTab === 'browse' && (
        <form className="modules-add-repo-row" onSubmit={handleAddRepo}>
          <input
            type="text"
            className="settings-input modules-add-repo-input"
            placeholder="Install community module from GitHub (owner/repo)..."
            value={customRepo}
            onChange={(e) => setCustomRepo(e.target.value)}
            disabled={installingRepo}
          />
          <button
            type="submit"
            className="settings-button primary"
            disabled={installingRepo || !customRepo.trim()}
          >
            <Plus size={14} />
            {installingRepo ? 'Adding...' : 'Add'}
          </button>
        </form>
      )}

      {errorMsg && (
        <div className="modules-error-banner">
          {errorMsg}
        </div>
      )}

      {loading ? (
        <div className="settings-section settings-card">
          <p className="settings-section-sub" style={{ marginBottom: 0 }}>Loading modules...</p>
        </div>
      ) : visibleModules.length === 0 ? (
        <div className="settings-section settings-card modules-empty-state">
          <p className="settings-section-sub" style={{ marginBottom: activeSubTab === 'installed' ? 12 : 0 }}>
            {activeSubTab === 'installed'
              ? 'No modules installed yet.'
              : 'All official modules are already installed.'}
          </p>
          {activeSubTab === 'installed' && typeof onChangeSubTab === 'function' && (
            <button
              className="settings-button primary"
              onClick={() => onChangeSubTab('browse')}
            >
              Browse Modules
            </button>
          )}
        </div>
      ) : (
        visibleModules.map((mod) => {
          const busy = busyById[mod.id];
          const progress = progressById[mod.id];
          const kindLabel = KIND_LABELS[mod.kind] || mod.kind;
          const releases = releasesById[mod.id] || [];
          const latestTag = mod.latestVersion || releases[0]?.tag || null;
          const selectedVersion = selectedVersionById[mod.id] || (mod.installed ? mod.version : latestTag) || 'latest';
          const isSameAsInstalled = mod.installed && selectedVersion && mod.version && selectedVersion === mod.version;
          const isSelectingLatest = Boolean(latestTag && selectedVersion === latestTag);

          let primaryLabel = 'Install';
          if (busy === 'installing') {
            primaryLabel = mod.installed ? 'Applying...' : 'Installing...';
          } else if (mod.installed) {
            if (isSameAsInstalled) {
              primaryLabel = 'Reinstall';
            } else if (isSelectingLatest && mod.updateAvailable) {
              primaryLabel = `Update to ${selectedVersion}`;
            } else {
              primaryLabel = `Switch to ${selectedVersion}`;
            }
          }

          return (
            <div key={mod.id} className="settings-section settings-card module-card">
              <div className="module-card-header">
                <div className="module-title-group">
                  <h4 className="module-name">{mod.name}</h4>
                  {mod.official ? (
                    <span className="module-official-pill">
                      <ShieldCheck size={11} />
                      Official
                    </span>
                  ) : (
                    <span className="module-community-pill">
                      <Puzzle size={11} />
                      Community
                    </span>
                  )}
                  <span className="module-kind-pill">{kindLabel}</span>
                  {mod.installed ? (
                    <span className="widget-status-badge">
                      <CheckCircle2 size={12} />
                      {mod.version || 'Installed'}
                    </span>
                  ) : (
                    <span className="module-not-installed-pill">Not Installed</span>
                  )}
                  {mod.osSupported === false && (
                    <span className="module-unsupported-pill">Unsupported OS</span>
                  )}
                </div>
              </div>

              {mod.installed && mod.updateAvailable && mod.latestVersion && (
                <div className="module-update-banner">
                  <div className="module-update-banner-text">
                    <ArrowUpCircle size={15} />
                    <span>New version <strong>{mod.latestVersion}</strong> is available</span>
                  </div>
                  <button
                    className="settings-button primary module-update-btn"
                    onClick={() => handleInstall(mod.id, mod.latestVersion)}
                    disabled={Boolean(busy) || mod.osSupported === false}
                  >
                    Update
                  </button>
                </div>
              )}

              <p className="settings-section-sub module-desc">{mod.description}</p>

              <div className="module-meta-row">
                {mod.installed && <span>Size: {formatBytes(mod.sizeBytes)}</span>}
                {Array.isArray(mod.supportedOs) && mod.supportedOs.length > 0 && (
                  <span className="module-os-group">
                    OS:{' '}
                    {mod.supportedOs.map((os) => (
                      <span
                        key={os}
                        className={`module-meta-pill ${mod.currentOs === os ? 'current' : ''}`}
                      >
                        {OS_LABELS[os] || os}
                      </span>
                    ))}
                  </span>
                )}
              </div>

              {Array.isArray(mod.intents) && mod.intents.length > 0 ? (
                <div className="module-apis-row">
                  <span className="module-apis-label">Intents:</span>
                  {mod.intents.map((intent) => (
                    <span key={intent} className="module-api-pill">{intent}</span>
                  ))}
                </div>
              ) : Array.isArray(mod.apis) && mod.apis.length > 0 && (
                <div className="module-apis-row">
                  <span className="module-apis-label">APIs:</span>
                  {mod.apis.map((api) => (
                    <span key={api} className="module-api-pill">{api}</span>
                  ))}
                </div>
              )}

              {progress && (
                <div className="module-progress-wrap">
                  <div className="module-progress-text">
                    <span>{progress.message || progress.stage}</span>
                    <span>{progress.percent ?? 0}%</span>
                  </div>
                  <div className="module-progress-bar">
                    <div
                      className="module-progress-fill"
                      style={{ width: `${Math.min(100, Math.max(0, progress.percent ?? 0))}%` }}
                    />
                  </div>
                </div>
              )}

              <div className="module-version-row">
                <select
                  className="settings-select module-version-select"
                  value={selectedVersion}
                  onChange={(e) =>
                    setSelectedVersionById((prev) => ({ ...prev, [mod.id]: e.target.value }))
                  }
                  disabled={Boolean(busy) || releases.length === 0}
                  aria-label={`Select version for ${mod.name}`}
                >
                  {releases.length === 0 ? (
                    <option value={selectedVersion}>
                      {mod.version ? `${mod.version} (Current)` : 'Latest'}
                    </option>
                  ) : (
                    releases.map((rel, idx) => (
                      <option key={rel.tag} value={rel.tag}>
                        {rel.tag}
                        {idx === 0 ? ' (Latest)' : ''}
                        {mod.installed && mod.version === rel.tag ? ' • Installed' : ''}
                      </option>
                    ))
                  )}
                </select>

                <button
                  className={`settings-button ${!mod.installed || !isSameAsInstalled ? 'primary' : ''}`}
                  onClick={() => handleInstall(mod.id, selectedVersion)}
                  disabled={Boolean(busy) || mod.osSupported === false}
                  title={mod.osSupported === false ? `Not supported on ${mod.currentOs}` : undefined}
                >
                  {mod.installed && isSameAsInstalled ? <RefreshCw size={15} /> : <Download size={15} />}
                  {primaryLabel}
                </button>
              </div>

              <div className="module-actions-row">
                {mod.installed && mod.service && (
                  <button
                    className={`settings-button ${openSettingsById[mod.id] ? 'primary' : ''}`}
                    onClick={() => {
                      const nextOpen = !openSettingsById[mod.id];
                      setOpenSettingsById((prev) => ({ ...prev, [mod.id]: nextOpen }));
                      if (nextOpen) {
                        refreshSidecarStatus(mod.id);
                      }
                    }}
                    title={`Configure ${mod.name}`}
                  >
                    <SlidersHorizontal size={15} />
                    Settings
                    {serviceStatusById[mod.id]?.running && (
                      <span className="status-dot-inline" />
                    )}
                  </button>
                )}

                {mod.repo && (
                  <button
                    className="settings-button"
                    onClick={() => window.electronAPI?.openExternal?.(`https://github.com/${mod.repo}`)}
                    title={`Open github.com/${mod.repo}`}
                  >
                    <ExternalLink size={15} />
                    GitHub
                  </button>
                )}

                {mod.installed && (
                  <button
                    className="settings-button danger outline"
                    onClick={() => handleUninstall(mod.id)}
                    disabled={Boolean(busy)}
                  >
                    <Trash2 size={15} />
                    {busy === 'uninstalling' ? 'Removing...' : 'Uninstall'}
                  </button>
                )}
              </div>

              {mod.installed && mod.service && openSettingsById[mod.id] && (() => {
                const svcStatus = serviceStatusById[mod.id];
                const svcRunning = Boolean(svcStatus?.running);
                const svcOp = serviceOpById[mod.id];
                const svcPort = servicePortById[mod.id] ?? mod.service.defaultPort ?? 3737;
                const browseUrl = svcStatus?.browseUrl || `http://localhost:${svcPort}${mod.service.browsePath || '/'}`;
                const docsUrl = svcStatus?.docsUrl || `http://localhost:${svcPort}${mod.service.docsPath || '/docs'}`;

                return (
                  <div className="module-settings-panel">
                    <div className="module-settings-header">
                      <span className="module-settings-title">{mod.name} Service</span>
                      {svcRunning && (
                        <span className="widget-status-badge">
                          <span className="status-dot-inline" />
                          Running
                        </span>
                      )}
                    </div>

                    <div className="module-settings-port-row">
                      <label className="module-settings-label" htmlFor={`svc-port-${mod.id}`}>Port</label>
                      <input
                        id={`svc-port-${mod.id}`}
                        type="number"
                        min={1024}
                        max={65535}
                        className="settings-input module-port-input"
                        value={svcPort}
                        disabled={svcRunning || Boolean(svcOp)}
                        onChange={(e) =>
                          setServicePortById((prev) => ({
                            ...prev,
                            [mod.id]: Number(e.target.value) || (mod.service.defaultPort ?? 3737),
                          }))
                        }
                      />
                    </div>

                    <div className="widget-server-actions">
                      <button
                        className={`settings-button widget-power-btn ${svcRunning ? 'active' : ''} ${svcOp ? 'loading' : ''}`}
                        onClick={() => (svcRunning ? handleStopSidecarService(mod.id) : handleStartSidecarService(mod))}
                        disabled={Boolean(svcOp)}
                      >
                        <Power size={15} />
                        {svcOp === 'starting' && 'Starting...'}
                        {svcOp === 'stopping' && 'Stopping...'}
                        {!svcOp && (svcRunning ? 'Stop Service' : 'Start Service')}
                      </button>

                      {svcRunning && (
                        <button
                          className="settings-button widget-browse-btn"
                          onClick={() => window.electronAPI?.openExternal?.(browseUrl)}
                        >
                          <ExternalLink size={15} />
                          Open UI
                        </button>
                      )}
                    </div>

                    {svcRunning && (
                      <div className="widget-url-container" style={{ marginTop: 10 }}>
                        <input
                          type="text"
                          readOnly
                          value={docsUrl}
                          className="widget-url-input"
                          onClick={(e) => e.target.select()}
                        />
                        <button
                          className={`settings-button copy-button ${serviceCopiedId === mod.id ? 'copied' : ''}`}
                          onClick={() => {
                            navigator.clipboard.writeText(docsUrl);
                            setServiceCopiedId(mod.id);
                            setTimeout(() => setServiceCopiedId((prev) => (prev === mod.id ? null : prev)), 2000);
                          }}
                        >
                          {serviceCopiedId === mod.id ? <Check size={15} /> : <Copy size={15} />}
                          {serviceCopiedId === mod.id ? 'Copied!' : 'Copy Docs'}
                        </button>
                      </div>
                    )}
                  </div>
                );
              })()}
            </div>
          );
        })
      )}
    </>
  );
};

export default ModulesSettingsTab;
