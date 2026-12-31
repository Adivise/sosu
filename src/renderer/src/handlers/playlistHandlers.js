export const createPlaylist = ({ name, playlists, setPlaylists }) => {
  const newPlaylist = {
    id: Date.now().toString(),
    name,
    songs: [],
    createdAt: new Date().toISOString()
  };
  setPlaylists([...playlists, newPlaylist]);

  // persist the newly created playlist
  try {
    if (window.electronAPI?.savePlaylist) {
      window.electronAPI.savePlaylist(newPlaylist);
    }
  } catch (e) {
    console.warn('failed to save playlist after create', e);
  }
};

export const addSongToPlaylist = ({ playlistId, song, setPlaylists }) => {
  const pid = String(playlistId);
  setPlaylists((prev) => {
    let updatedPlaylist = null;
    const next = prev.map((playlist) => {
      if (String(playlist.id) === pid) {
        if (!playlist.songs.find((s) => String(s.id) === String(song.id))) {
          updatedPlaylist = { ...playlist, songs: [...playlist.songs, song] };
          return updatedPlaylist;
        }
      }
      return playlist;
    });

    try {
      window.dispatchEvent(
        new CustomEvent('sosu:playlist-updated', { detail: { playlistId: pid, song, playlists: next } })
      );
    } catch (e) {
      console.error('dispatch playlist-updated failed', e);
    }

    // persist if we modified a playlist
    if (updatedPlaylist) {
      try {
        window.electronAPI?.savePlaylist(updatedPlaylist);
      } catch (e) {
        console.warn('failed to save playlist after addSong', e);
      }
    }

    return next;
  });

  try {
    window.__sosu_addSongToPlaylist = (targetPlaylistId, targetSong) => {
      addSongToPlaylist({ playlistId: targetPlaylistId, song: targetSong, setPlaylists });
    };
  } catch (e) {}
};

export const removeSongFromPlaylist = ({ playlistId, songId, playlists, setPlaylists }) => {
  const updated = playlists.map((playlist) => {
    if (playlist.id === playlistId) {
      const newPl = { ...playlist, songs: playlist.songs.filter((s) => s.id !== songId) };
      try {
        window.electronAPI?.savePlaylist(newPl);
      } catch (e) {
        console.warn('failed to save playlist after removeSong', e);
      }
      return newPl;
    }
    return playlist;
  });
  setPlaylists(updated);
};

export const requestDeletePlaylist = ({ playlistId, playlists, setConfirmDelete }) => {
  const target = playlists.find((p) => p.id === playlistId);
  setConfirmDelete({ id: playlistId, name: target?.name || '' });
};

export const confirmDeletePlaylist = ({
  playlistId,
  playlists,
  setPlaylists,
  setSelectedPlaylistId,
  setCurrentView,
  setConfirmDelete,
  lastPlaylistDeletedAtRef
}) => {
  setPlaylists(playlists.filter((p) => p.id !== playlistId));
  try {
    lastPlaylistDeletedAtRef.current = Date.now();
  } catch (e) {}

  try {
    setTimeout(() => {
      try {
        if (document && document.activeElement) {
          document.activeElement.blur();
        }
      } catch (e) {}
    }, 0);
  } catch (e) {}

  if (setSelectedPlaylistId && setCurrentView) {
    setSelectedPlaylistId((currentId) => {
      if (currentId === playlistId) {
        setCurrentView('songs');
        return null;
      }
      return currentId;
    });
  }

  // remove the playlist file as well
  try {
    window.electronAPI?.deletePlaylist(playlistId);
  } catch (e) {
    console.warn('failed to delete playlist file', e);
  }

  setConfirmDelete(null);
};

export const cancelDeletePlaylist = ({ setConfirmDelete }) => {
  setConfirmDelete(null);
};

export const renamePlaylist = ({ playlistId, newName, playlists, setPlaylists }) => {
  if (!newName || !newName.trim()) return;
  const updated = playlists.map((playlist) => {
    if (playlist.id === playlistId) {
      const newPl = { ...playlist, name: newName.trim() };
      try {
        window.electronAPI?.savePlaylist(newPl);
      } catch (e) {
        console.warn('failed to save playlist after rename', e);
      }
      return newPl;
    }
    return playlist;
  });
  setPlaylists(updated);
};

export const ensurePlaylistGlobalHelper = ({ addSongToPlaylist, setPlaylists }) => {
  try {
    window.__sosu_addSongToPlaylist = (playlistId, song) => {
      addSongToPlaylist({ playlistId, song, setPlaylists });
    };
  } catch (e) {}
};

// -----------------------------------------------------------------------------
// Export / Import helpers
// -----------------------------------------------------------------------------

export const ensureSafePlaylistId = (id, playlists) => {
  const candidate = String(id ?? '');
  if (/^[A-Za-z0-9_-]{1,128}$/.test(candidate)
      && !playlists.some((playlist) => String(playlist.id) === candidate)) {
    return candidate;
  }

  let newId;
  do {
    newId = `${Date.now()}_${Math.random().toString(36).slice(2, 10)}`;
  } while (playlists.some((playlist) => String(playlist.id) === newId));
  return newId;
};

export const exportPlaylist = (playlist) => {
  if (!playlist) return;
  try {
    const dataStr = JSON.stringify(playlist, null, 2);
    const blob = new Blob([dataStr], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    const safeName = playlist.name ? playlist.name.replace(/[^a-z0-9_-]/gi, '_') : 'playlist';
    link.download = `${safeName}-${new Date().toISOString().split('T')[0]}.json`;
    document.body.appendChild(link);
    link.click();
    document.body.removeChild(link);
    URL.revokeObjectURL(url);
  } catch (err) {
    console.error('exportPlaylist failed', err);
    alert('Failed to export playlist');
  }
};

// event should come from a file input <input type="file" multiple>
export const importPlaylists = async ({ event, playlists, setPlaylists }) => {
  const files = event.target?.files;
  if (!files || files.length === 0) return;

  let updated = [...playlists];
  for (let i = 0; i < files.length; i++) {
    const file = files[i];
    try {
      const text = await file.text();
      const data = JSON.parse(text);
      let candidates = [];

      if (Array.isArray(data)) {
        candidates = data;
      } else if (data && Array.isArray(data.playlists)) {
        candidates = data.playlists;
      } else if (data && Array.isArray(data.songs)) {
        candidates = [data];
      }

      for (const pl of candidates) {
        if (!pl || !pl.songs || !Array.isArray(pl.songs)) continue;
        let newPl = { ...pl };
        newPl.id = ensureSafePlaylistId(newPl.id, updated);
        updated.push(newPl);
        try {
          if (window.electronAPI?.savePlaylist) {
            await window.electronAPI.savePlaylist(newPl);
          }
        } catch (_) {}
      }
    } catch (err) {
      console.error('failed to import playlist file', file.name, err);
    }
  }

  setPlaylists(updated);
  alert('Playlist(s) imported successfully');
  event.target.value = '';
};
