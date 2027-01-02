import React from 'react';

const IntegrationsSettingsTab = ({
  discordRpcEnabled,
  onSetDiscordRpcEnabled,
}) => {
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
    </>
  );
};

export default IntegrationsSettingsTab;
