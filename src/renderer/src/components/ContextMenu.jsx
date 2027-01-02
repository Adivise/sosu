import React from 'react';
import ReactDOM from 'react-dom';
import { Music, ExternalLink, Folder, Plus, ChevronRight, UserX, Info, PlayCircle } from 'lucide-react';
import { toOsuUrl } from '../utils/mediaUrl';

const ContextMenu = React.memo(({
  menuContainerEl,
  contextRef,
  contextMenuPos,
  song,
  playlistSubmenuVisible,
  playlistBtnRef,
  togglePlaylistSubmenu,
  handleOpenBeatmap,
  handleOpenFolder,
  handleAddArtistToFilter,
  handleOpenDetails,
  moduleActions = [],
  onInvokeModuleAction = null
}) => {
  if (!menuContainerEl) return null;

  const onAddArtistClick = (e) => {
    e.stopPropagation();
    if (!song?.artist) return;
    const ok = window.confirm(`Add "${song.artist}" to Hidden Artists?`);
    if (ok && typeof handleAddArtistToFilter === 'function') {
      // Pass the original event through so parent can close menus
      handleAddArtistToFilter(e);
    }
  };

  return ReactDOM.createPortal(
    <div
      ref={contextRef}
      className="context-menu"
      style={{ top: `${contextMenuPos.y}px`, left: `${contextMenuPos.x}px`, position: 'fixed' }}
    >
      <div className="context-menu-header">
        <div className="context-menu-thumb">
          {song.imageFile ? (
            <img src={toOsuUrl(song.imageFile, { thumb: true })} alt={song.title} />
          ) : (
            <div className="thumb-placeholder"><Music size={18} /></div>
          )}
        </div>
        <div className="context-menu-meta">
          <div className="context-menu-title">{song.title}</div>
          <div className="context-menu-subtitle">{song.artist || 'Unknown Artist'}</div>
        </div>
      </div>

      <div className="context-menu-sep" />

      <div className="context-menu-items">
        <button className="context-menu-item" onClick={handleOpenBeatmap} disabled={!song.beatmapSetId}>
          <ExternalLink size={14} className="menu-icon" /> Open Beatmap
        </button>

        <button className="context-menu-item" onClick={handleOpenFolder} disabled={!song.folderPath}>
          <Folder size={14} className="menu-icon" /> Open Folder
        </button>

        <div style={{ position: 'relative' }}>
          <button
            className={`context-menu-item has-submenu ${playlistSubmenuVisible ? 'open' : ''}`}
            ref={playlistBtnRef}
            onClick={(e) => { 
              e.stopPropagation(); 
              if (typeof togglePlaylistSubmenu === 'function') togglePlaylistSubmenu(e); 
            }}
            aria-haspopup="menu"
            aria-expanded={playlistSubmenuVisible}
            disabled={!playlistBtnRef || typeof togglePlaylistSubmenu !== 'function'}
          >
            <Plus size={14} className="menu-icon" /> Add to Playlist
            <span className="submenu-caret" aria-hidden="true"><ChevronRight size={14} /></span>
          </button>

          {/* Playlist submenu will render into its own portal attached to document.body */}
        </div>
        <div className="context-menu-sep" />

        <button
          className="context-menu-item"
          onClick={onAddArtistClick}
          disabled={!song.artist || typeof handleAddArtistToFilter !== 'function'}
        >
          <UserX size={14} className="menu-icon" /> Add to Artist Filter
        </button>

        {Array.isArray(moduleActions) && moduleActions.length > 0 && typeof onInvokeModuleAction === 'function' && (() => {
          const visibleActions = moduleActions.filter(
            (act) => !(act.requiresFolder && song?.source === 'osu-lazer')
          );
          if (visibleActions.length === 0) return null;
          return (
            <>
              <div className="context-menu-sep" />
              {visibleActions.map((act) => (
                <button
                  key={`${act.moduleId}:${act.id}`}
                  className="context-menu-item context-menu-item-preview"
                  onClick={(e) => {
                    e.stopPropagation();
                    onInvokeModuleAction(act, song);
                  }}
                >
                  <PlayCircle size={14} className="menu-icon" /> {act.label}
                </button>
              ))}
            </>
          );
        })()}

        <button
          className="context-menu-item"
          onClick={handleOpenDetails}
          disabled={typeof handleOpenDetails !== 'function'}
        >
          <Info size={14} className="menu-icon" /> Open More Details
        </button>
      </div>
    </div>,
    menuContainerEl
  );
});
ContextMenu.displayName = 'ContextMenu';

export default ContextMenu;
