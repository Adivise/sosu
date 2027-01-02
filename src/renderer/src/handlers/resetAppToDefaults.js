const DEFAULTS = {
  volume: 1,
  autoplay: false,
  shuffle: false,
  repeat: false,
  minDurationValue: 60,
  itemsPerPage: 50,
  crossfadeDuration: 8,
  albumArtBlur: true,
  blurIntensity: 60,
  accentColor: '#1db954',
  showSongBadges: false,
  hiddenArtists: ['Unknown Artist'],
  nameFilter: '',
  nameFilterMode: 'contains',
  scanAllMaps: false,
  dedupeTitlesEnabled: false,
  vuEnabled: true,
  closeToTray: true,
  askBeforeClose: true
};

const clearLocalStorageKeys = (keys) => {
  keys.forEach((k) => {
    try { localStorage.removeItem(k); } catch (e) {}
  });
};

export const resetSettingsToDefaults = async (deps) => {
  const {
    DEFAULT_EQ_BANDS,
    setVolume,
    setAutoplay,
    setShuffle,
    setRepeat,
    setDiscordRpcEnabled,
    setEqBands,
    setAlbumArtBlur,
    setBlurIntensity,
    setAccentColor,
    setVuEnabled,
    setShowSongBadges,
    setMinDurationValue,
    setItemsPerPage,
    setCrossfadeDuration,
    setHiddenArtists,
    setNameFilter,
    setNameFilterMode,
    setScanAllMaps,
    setDedupeTitlesEnabled,
    setCloseToTray,
    setAskBeforeClose
  } = deps || {};

  try {
    const keysToClear = [
      'volume',
      'autoplay',
      'shuffle',
      'repeat',
      'eqBands',
      'albumArtBlur',
      'blurIntensity',
      'accentColor',
      'showSongBadges',
      'itemsPerPage',
      'crossfadeDuration',
      'sortBy',
      'sortDuration',
      'searchHistory',
      'hiddenArtists',
      'nameFilter',
      'nameFilterMode',
      'scanAllMaps',
      'dedupeTitlesEnabled',
      'vuEnabled',
      'closeToTray',
      'askBeforeClose',
      'hardwareAcceleration',
      'minDurationValue'
    ];
    clearLocalStorageKeys(keysToClear);

    setVolume?.(DEFAULTS.volume);
    setAutoplay?.(DEFAULTS.autoplay);
    setShuffle?.(DEFAULTS.shuffle);
    setRepeat?.(DEFAULTS.repeat);
    setDiscordRpcEnabled?.(false);
    setEqBands?.(DEFAULT_EQ_BANDS);
    setAlbumArtBlur?.(DEFAULTS.albumArtBlur);
    setBlurIntensity?.(DEFAULTS.blurIntensity);
    setAccentColor?.(DEFAULTS.accentColor);
    setShowSongBadges?.(DEFAULTS.showSongBadges);
    setVuEnabled?.(DEFAULTS.vuEnabled);
    setMinDurationValue?.(DEFAULTS.minDurationValue);
    setItemsPerPage?.(DEFAULTS.itemsPerPage);
    setCrossfadeDuration?.(DEFAULTS.crossfadeDuration);
    setHiddenArtists?.(DEFAULTS.hiddenArtists);
    setNameFilter?.(DEFAULTS.nameFilter);
    setNameFilterMode?.(DEFAULTS.nameFilterMode);
    setScanAllMaps?.(DEFAULTS.scanAllMaps);
    setDedupeTitlesEnabled?.(DEFAULTS.dedupeTitlesEnabled);
    setCloseToTray?.(DEFAULTS.closeToTray);
    setAskBeforeClose?.(DEFAULTS.askBeforeClose);
  } catch (err) {
    console.error('[Reset] Failed to reset settings to defaults:', err);
  }
};

export const resetFullToDefaults = async (deps) => {
  const { electronAPI, saveTimerRef, pendingSaveRef } = deps || {};

  if (!electronAPI?.appFullReset) {
    throw new Error('Full reset is unavailable.');
  }

  window.__sosuFullResetting = true;
  if (saveTimerRef?.current) {
    clearTimeout(saveTimerRef.current);
    saveTimerRef.current = null;
  }
  if (pendingSaveRef) {
    pendingSaveRef.current = null;
  }

  try {
    const result = await electronAPI.appFullReset();
    if (result?.success === false) {
      throw new Error(result.error || 'Full reset failed.');
    }
    try { localStorage.clear(); } catch (e) {}
    try { sessionStorage.clear(); } catch (e) {}
    window.location.reload();
  } catch (err) {
    window.__sosuFullResetting = false;
    throw err;
  }
};
