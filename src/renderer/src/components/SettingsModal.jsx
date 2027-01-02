import { useState } from 'react';
import { X, Settings, Palette, Monitor, Blocks, Filter, Database, RotateCcw, PackageCheck, Compass } from 'lucide-react';
import './SettingsModal.css';
import GeneralSettingsTab from './settings/GeneralSettingsTab';
import AppearanceSettingsTab from './settings/AppearanceSettingsTab';
import IntegrationsSettingsTab from './settings/IntegrationsSettingsTab';
import ModulesSettingsTab from './settings/ModulesSettingsTab';
import FiltersSettingsTab from './settings/FiltersSettingsTab';
import DataSettingsTab from './settings/DataSettingsTab';
import ResetSettingsTab from './settings/ResetSettingsTab';

const SettingsModal = ({ isOpen, onClose, discordRpcEnabled, onSetDiscordRpcEnabled, albumArtBlur, onSetAlbumArtBlur, blurIntensity, onSetBlurIntensity, accentColor, onSetAccentColor, onClearCache, minDurationValue, setMinDurationValue, itemsPerPage, setItemsPerPage, crossfadeDuration, setCrossfadeDuration, onExportData, onImportData, onImportOsuCollections, onResetSettings, onResetFull, hiddenArtists, setHiddenArtists, nameFilter, setNameFilter, nameFilterMode, setNameFilterMode, getAllArtists, filterStats, scanAllMaps, setScanAllMaps, dedupeTitlesEnabled, setDedupeTitlesEnabled, showSongBadges, onSetShowSongBadges, totalScanned, stableCount = 0, lazerCount = 0, vuEnabled, onSetVuEnabled, onSaveProfile, onLoadProfile, onDeleteProfile, onListProfiles, onExportProfile, closeToTray, onSetCloseToTray, askBeforeClose, onSetAskBeforeClose }) => {
  const [activeTab, setActiveTab] = useState('general');
  const [modulesSubTab, setModulesSubTab] = useState('installed');

  if (!isOpen) return null;

  return (
    <div className="modal-overlay" onClick={onClose}>
      <div className="modal-content settings-modal settings-modal-wide" onClick={e => e.stopPropagation()}>
        <div className="modal-header">
          <h2 className="modal-title">Settings</h2>
          <button className="modal-close" onClick={onClose}>
            <X size={20} />
          </button>
        </div>

        <div className="settings-body">
          {/* Sidebar Category Navigation */}
          <nav className="settings-tabs" aria-label="Settings categories">
          <button
            className={`settings-tab ${activeTab === 'general' ? 'active' : ''}`}
            onClick={() => setActiveTab('general')}
          >
            <Settings size={16} />
            General
          </button>
          <button 
            className={`settings-tab ${activeTab === 'appearance' ? 'active' : ''}`}
            onClick={() => setActiveTab('appearance')}
          >
            <Palette size={16} />
            Appearance
          </button>
          <button 
            className={`settings-tab ${activeTab === 'integrations' ? 'active' : ''}`}
            onClick={() => setActiveTab('integrations')}
          >
            <Monitor size={16} />
            Integrations
          </button>
          <button 
            className={`settings-tab ${activeTab === 'modules' ? 'active' : ''}`}
            onClick={() => setActiveTab('modules')}
          >
            <Blocks size={16} />
            Modules
          </button>
          {activeTab === 'modules' && (
            <div className="settings-submenu" role="group" aria-label="Modules sections">
              <button
                className={`settings-subtab ${modulesSubTab === 'installed' ? 'active' : ''}`}
                onClick={() => setModulesSubTab('installed')}
              >
                <PackageCheck size={14} />
                Installed
              </button>
              <button
                className={`settings-subtab ${modulesSubTab === 'browse' ? 'active' : ''}`}
                onClick={() => setModulesSubTab('browse')}
              >
                <Compass size={14} />
                Browse Modules
              </button>
            </div>
          )}
          <button
            className={`settings-tab ${activeTab === 'filters' ? 'active' : ''}`}
            onClick={() => setActiveTab('filters')}
          >
            <Filter size={16} />
            Filters
          </button>
          <button 
            className={`settings-tab ${activeTab === 'data' ? 'active' : ''}`}
            onClick={() => setActiveTab('data')}
          >
            <Database size={16} />
            Data
          </button>
          <button 
            className={`settings-tab ${activeTab === 'reset' ? 'active' : ''}`}
            onClick={() => setActiveTab('reset')}
          >
            <RotateCcw size={16} />
            Reset
          </button>
          </nav>

          <div className="settings-content">
          {/* GENERAL TAB */}
          {activeTab === 'general' && (
            <GeneralSettingsTab
              onClearCache={onClearCache}
              onClose={onClose}
              scanAllMaps={scanAllMaps}
              setScanAllMaps={setScanAllMaps}
              itemsPerPage={itemsPerPage}
              setItemsPerPage={setItemsPerPage}
              crossfadeDuration={crossfadeDuration}
              setCrossfadeDuration={setCrossfadeDuration}
              closeToTray={closeToTray}
              onSetCloseToTray={onSetCloseToTray}
              askBeforeClose={askBeforeClose}
              onSetAskBeforeClose={onSetAskBeforeClose}
              totalScanned={totalScanned}
              stableCount={stableCount}
              lazerCount={lazerCount}
            />
          )}

          {/* APPEARANCE TAB */}
          {activeTab === 'appearance' && (
            <AppearanceSettingsTab
              albumArtBlur={albumArtBlur}
              onSetAlbumArtBlur={onSetAlbumArtBlur}
              blurIntensity={blurIntensity}
              onSetBlurIntensity={onSetBlurIntensity}
              accentColor={accentColor}
              onSetAccentColor={onSetAccentColor}
              vuEnabled={vuEnabled}
              onSetVuEnabled={onSetVuEnabled}
              showSongBadges={showSongBadges}
              onSetShowSongBadges={onSetShowSongBadges}
            />
          )}

          {/* INTEGRATIONS TAB */}
          {activeTab === 'integrations' && (
            <IntegrationsSettingsTab
              discordRpcEnabled={discordRpcEnabled}
              onSetDiscordRpcEnabled={onSetDiscordRpcEnabled}
            />
          )}

          {/* MODULES TAB */}
          {activeTab === 'modules' && (
            <ModulesSettingsTab
              activeSubTab={modulesSubTab}
              onChangeSubTab={setModulesSubTab}
            />
          )}

          {/* FILTERS TAB */}
          {activeTab === 'filters' && (
            <FiltersSettingsTab
              minDurationValue={minDurationValue}
              setMinDurationValue={setMinDurationValue}
              dedupeTitlesEnabled={dedupeTitlesEnabled}
              setDedupeTitlesEnabled={setDedupeTitlesEnabled}
              hiddenArtists={hiddenArtists}
              setHiddenArtists={setHiddenArtists}
              nameFilter={nameFilter}
              setNameFilter={setNameFilter}
              nameFilterMode={nameFilterMode}
              setNameFilterMode={setNameFilterMode}
              getAllArtists={getAllArtists}
              filterStats={filterStats}
            />
          )}

          {/* DATA TAB */}
          {activeTab === 'data' && (
            <DataSettingsTab
              onSaveProfile={onSaveProfile}
              onLoadProfile={onLoadProfile}
              onDeleteProfile={onDeleteProfile}
              onListProfiles={onListProfiles}
              onExportProfile={onExportProfile}
              onExportData={onExportData}
              onImportData={onImportData}
              onImportOsuCollections={onImportOsuCollections}
              onClose={onClose}
            />
          )}

          {/* RESET TAB */}
          {activeTab === 'reset' && (
            <ResetSettingsTab
              onResetSettings={onResetSettings}
              onResetFull={onResetFull}
              onClearCache={onClearCache}
              onClose={onClose}
            />
          )}
          </div>
        </div>
      </div>
    </div>
  );
};

export default SettingsModal;
