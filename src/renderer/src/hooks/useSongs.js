import { useState, useCallback, useRef, useEffect } from 'react';
import useLocalStorageState from './useLocalStorageState';

export default function useSongs({ scanAllMaps, onRestorePendingSong } = {}) {
  const [songs, setSongs] = useState([]);
  const [songDurations, setSongDurations] = useState({});
  const [osuFolderPath, setOsuFolderPath] = useState(null);
  const [loading, setLoading] = useState(false);
  const [loadingProgress, setLoadingProgress] = useState({ current: 0, total: 0 });

  // Persisted playback counts and recently played list
  const [playCounts, setPlayCounts] = useLocalStorageState('playCounts', {});
  const [recentlyPlayed, setRecentlyPlayed] = useLocalStorageState('recentlyPlayed', []);

  // Refs for tracking counting cooldowns within session
  const playCountTrackedRef = useRef(new Set());
  const lastPlayTsRef = useRef({});
  const watcherBusyRef = useRef(false);

  // Watch osu! Songs folder for real-time beatmap additions/removals
  useEffect(() => {
    if (!osuFolderPath || !window.electronAPI?.watchOsuFolder) return;

    window.electronAPI.watchOsuFolder(osuFolderPath).catch(() => {});

    if (window.electronAPI.onSongsFolderChanged) {
      window.electronAPI.removeSongsFolderChangedListener?.();
      window.electronAPI.onSongsFolderChanged(async (payload) => {
        const changedPath = payload?.folderPath || osuFolderPath;
        if (changedPath !== osuFolderPath || watcherBusyRef.current) return;
        watcherBusyRef.current = true;
        try {
          const result = await window.electronAPI.scanOsuFolder(osuFolderPath, false, scanAllMaps);
          if (result?.success && result.songs) {
            setSongs(result.songs);
            const durations = {};
            result.songs.forEach(song => { if (song.duration) durations[song.id] = song.duration; });
            setSongDurations(durations);
          }
        } catch (e) {
          console.error('[useSongs] auto-rescan after folder change failed', e);
        } finally {
          watcherBusyRef.current = false;
        }
      });
    }

    return () => {
      window.electronAPI?.removeSongsFolderChangedListener?.();
    };
  }, [osuFolderPath, scanAllMaps]);

  const clearScanProgressListener = useCallback(() => {
    if (window.electronAPI?.removeScanProgressListener) {
      try { window.electronAPI.removeScanProgressListener(); } catch (e) {}
    }
  }, []);

  // Notify playback progress to update play counts & recently played
  const notifyPlayback = useCallback(({ currentSong, isPlaying: _isPlaying, currentTime, duration }) => {
    if (!currentSong || !currentSong.id || !duration || duration <= 0) {
      // reset tracking when no song or duration unknown
      if (!currentSong || currentTime < 5) {
        playCountTrackedRef.current.delete(currentSong?.id);
      }
      return;
    }

    const songId = currentSong.id;
    const now = Date.now();
    const cooldownMs = 30 * 1000;

    const incrementPlay = () => {
      const last = lastPlayTsRef.current[songId] || 0;
      if (now - last < cooldownMs) return;

      lastPlayTsRef.current[songId] = now;
      playCountTrackedRef.current.add(songId);

      // Update play counts persistently
      setPlayCounts(prev => {
        const newCounts = { ...prev };
        newCounts[songId] = (newCounts[songId] || 0) + 1;
        return newCounts;
      });

      // Update recently played (keep last 50)
      setRecentlyPlayed(prev => {
        const next = [{ ...currentSong, playedAt: now }, ...prev.filter(p => p.id !== songId)].slice(0, 50);
        return next;
      });

      // Dispatch event
      try { window.dispatchEvent(new CustomEvent('sosu:song-played', { detail: { songId, timestamp: now } })); } catch (e) {}
    };

    const threshold = duration >= 60 ? duration * 0.9 : duration * 0.5;

    if (currentTime >= threshold && !playCountTrackedRef.current.has(songId)) {
      incrementPlay();
      return;
    }

    if (duration > 0 && currentTime >= Math.max(duration - 0.5, 0) && !playCountTrackedRef.current.has(songId)) {
      incrementPlay();
      return;
    }

    if (currentTime < 5) {
      playCountTrackedRef.current.delete(songId);
    }
  }, [setPlayCounts, setRecentlyPlayed]);

  const _attachProgressListener = useCallback(() => {
    clearScanProgressListener();
    if (window.electronAPI?.onScanProgress) {
      window.electronAPI.onScanProgress((progress) => {
        setLoadingProgress(progress);
      });
    }
  }, [clearScanProgressListener]);

  const restorePendingSong = useCallback((songsList) => {
    if (!window._pendingSongRestore || typeof onRestorePendingSong !== 'function') return;
    const pending = window._pendingSongRestore;
    if (!pending?.song || !Array.isArray(songsList) || songsList.length === 0) {
      delete window._pendingSongRestore;
      return;
    }

    const target = pending.song;
    const restoredSong =
      songsList.find((s) => target.id && s.id === target.id) ||
      songsList.find(
        (s) =>
          target.folderPath &&
          target.audioFile &&
          s.folderPath === target.folderPath &&
          s.audioFile === target.audioFile
      ) ||
      songsList.find(
        (s) =>
          target.title &&
          s.title === target.title &&
          (!target.artist || s.artist === target.artist)
      );

    delete window._pendingSongRestore;
    if (restoredSong) {
      try {
        onRestorePendingSong(
          { ...restoredSong, mode: target.mode ?? restoredSong.mode ?? 0 },
          pending.playbackState || {}
        );
      } catch (e) {
        console.warn('[useSongs] failed to restore pending song', e);
      }
    }
  }, [onRestorePendingSong]);

  const loadSongs = useCallback(async (folderPath, forceScan = false, showLoading = false) => {
    if (!window.electronAPI || !folderPath) return;

    const cacheKey = folderPath;
    let hasValidCache = false;
    let cachedSongs = null;

    if (!forceScan) {
      try {
        const backendCache = await window.electronAPI.getSongsCache();
        if (backendCache && backendCache[cacheKey] && backendCache[cacheKey].songs && backendCache[cacheKey].songs.length > 0) {
          hasValidCache = true;
          cachedSongs = backendCache[cacheKey].songs;
          setSongs(cachedSongs);
          setSongDurations(backendCache[cacheKey].durations || {});
          setOsuFolderPath(folderPath);
          restorePendingSong(cachedSongs);
        }
      } catch (e) {
        // ignore
      }

      if (hasValidCache) {
        setOsuFolderPath(folderPath);
        if (showLoading) {
          setLoading(true);
          try {
            const result = await window.electronAPI.scanOsuFolder(folderPath, false, scanAllMaps);
            if (result?.success && result.songs) {
              setSongs(result.songs);
              const durations = {};
              result.songs.forEach(song => { if (song.duration) durations[song.id] = song.duration; });
              setSongDurations(durations);
              restorePendingSong(result.songs);
            }
          } catch (e) {
            console.error('[useSongs] incremental scan failed', e);
          } finally {
            setLoading(false);
          }
        } else {
          setTimeout(async () => {
            try {
              const result = await window.electronAPI.scanOsuFolder(folderPath, false, scanAllMaps);
              if (result?.success && result.songs) {
                setSongs(result.songs);
                const durations = {};
                result.songs.forEach(song => { if (song.duration) durations[song.id] = song.duration; });
                setSongDurations(durations);
                restorePendingSong(result.songs);
              }
            } catch (e) {
              console.error('[useSongs] background scan failed', e);
            }
          }, 100);
        }
        return;
      }
    }

    if (showLoading && !loading) setLoading(true);
    if (!loading) setLoading(true);
    setLoadingProgress({ current: 0, total: 0 });

    _attachProgressListener();

    let result = null;
    try {
      result = await window.electronAPI.scanOsuFolder(folderPath, false, scanAllMaps);
      if (result?.success && result.songs) {
        setSongs(result.songs);
        setOsuFolderPath(folderPath);
        try { localStorage.setItem('osuFolderPath', folderPath); } catch (e) {}

        const durations = {};
        result.songs.forEach(song => { if (song.duration) durations[song.id] = song.duration; });
        setSongDurations(durations);

        restorePendingSong(result.songs);

        if (!result.fromCache && window.electronAPI?.saveSongsCache) {
          window.electronAPI
            .saveSongsCache({ [cacheKey]: { songs: result.songs, durations } })
            .catch(err => console.error('Error saving songs cache:', err));
        }
      }
    } catch (err) {
      console.error('[useSongs] scan failed', err);
    } finally {
      setLoading(false);
      setLoadingProgress({ current: 0, total: 0 });
      clearScanProgressListener();
    }

    // Return scan result for caller inspection
    return result;
  }, [scanAllMaps, _attachProgressListener, loading, clearScanProgressListener, onRestorePendingSong]);

  const selectFolder = useCallback(async () => {
    if (!window.electronAPI) {
      alert('Electron API not available. Please run this app in Electron.');
      return null;
    }

    setLoading(true);
    try {
      const folderPath = await window.electronAPI.selectOsuFolder();
      if (!folderPath) {
        setLoading(false);
        return null;
      }
      // if same folder, no need to rescan
      if (folderPath === osuFolderPath) {
        setLoading(false);
        return folderPath;
      }

      await loadSongs(folderPath);
      return folderPath;
    } finally {
      setLoading(false);
    }
  }, [osuFolderPath, loadSongs]);

  const clearSongsCache = useCallback(async (overrideScanAllMaps = null) => {
    if (!osuFolderPath) return;
    const scanFlag = overrideScanAllMaps === null ? scanAllMaps : overrideScanAllMaps;

    setLoading(true);
    setSongs([]);
    setSongDurations({});
    setLoadingProgress({ current: 0, total: 0 });

    clearScanProgressListener();
    _attachProgressListener();

    try {
      if (window.electronAPI?.saveSongsCache) {
        await window.electronAPI.saveSongsCache({});
      }
      await new Promise(res => setTimeout(res, 200));
      const result = await window.electronAPI.scanOsuFolder(osuFolderPath, true, scanFlag);
      if (result?.success) {
        setSongs(result.songs);
      } else {
        console.error('[useSongs] Rescan failed:', result?.error);
      }
    } catch (err) {
      console.error('[useSongs] Error while clearing/rescanning:', err);
    } finally {
      setLoading(false);
    }
  }, [osuFolderPath, scanAllMaps, clearScanProgressListener, _attachProgressListener]);

  const removeFolder = useCallback(() => {
    setOsuFolderPath(null);
    setSongs([]);
    setSongDurations({});
    try { localStorage.removeItem('osuFolderPath'); } catch (e) {}
  }, []);

  const clearPlayCounts = useCallback(() => setPlayCounts({}), [setPlayCounts]);
  const clearRecentlyPlayed = useCallback(() => setRecentlyPlayed([]), [setRecentlyPlayed]);

  return {
    songs,
    setSongs,
    songDurations,
    setSongDurations,
    osuFolderPath,
    setOsuFolderPath,
    loading,
    loadingProgress,
    loadSongs,
    clearSongsCache,
    selectFolder,
    removeFolder,
    // playback related
    playCounts,
    setPlayCounts,
    recentlyPlayed,
    setRecentlyPlayed,
    notifyPlayback,
    clearPlayCounts,
    clearRecentlyPlayed
  };
}
