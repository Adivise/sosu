import React, { useState, useRef } from 'react';
import { Music, ListMusic, Plus, Settings2Icon, FileMusicIcon, Clock, Heart, TrendingUp, ChevronLeft, ChevronRight, Upload } from 'lucide-react';
import { VERSION } from '../version';
import './Sidebar.css';

const Sidebar = ({ onSelectFolder, currentView, onViewChange, playlists, onCreatePlaylist, onImportPlaylistRequest, onSelectPlaylist, selectedPlaylistId, onOpenSettings }) => {
  const [isCollapsed, setIsCollapsed] = useState(() => {
    const saved = localStorage.getItem('sidebarCollapsed');
    return saved === 'true';
  });
  // 0 = both visible; 1 = nav collapsed only; 2 = nav+playlists collapsed
  const [cycleState, setCycleState] = useState(() => {
    const saved = parseInt(localStorage.getItem('sidebarToggleState') || '0', 10);
    return isNaN(saved) ? 0 : saved % 3;
  });
  // cycle states:
  // 0 = both visible
  // 1 = playlists hidden (only nav)
  // 2 = nav hidden, playlists visible (only playlist)
  const navCollapsed = cycleState === 2;
  const playlistsCollapsed = cycleState === 1;

  const sidebarRef = useRef(null);

  const toggleCollapse = () => {
    const newState = !isCollapsed;
    setIsCollapsed(newState);
    localStorage.setItem('sidebarCollapsed', String(newState));
  };

  return (
    <div className={`sidebar ${isCollapsed ? 'collapsed' : ''}`}>
      <div className="sidebar-header">
        {!isCollapsed && (
          <>
            <Music className="sidebar-logo" size={32} />
            <div className="sidebar-title-container">
              <h1 className="sidebar-title">SOSU</h1>
              <span className="version-badge">v{VERSION}</span>
            </div>
          </>
        )}
        <button className="sidebar-toggle" onClick={toggleCollapse} title={isCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}>
          {isCollapsed ? <ChevronRight size={20} /> : <ChevronLeft size={20} />}
        </button>
      </div>
        {!isCollapsed && (
          <div
            className={`cycle-divider ${cycleState === 2 ? 'collapsed' : ''}`}
            onClick={() => {
              const next = (cycleState + 1) % 3;
              setCycleState(next);
              localStorage.setItem('sidebarToggleState', String(next));
            }}
            title={
              cycleState === 0
                ? 'Hide playlists'
                : cycleState === 1
                ? 'Hide navigation, show playlists'
                : 'Restore both sections'
            }
          />
        )}
      <div ref={sidebarRef} className="sidebar-scroll">
        <nav
          className="sidebar-nav"
          style={{ display: navCollapsed ? 'none' : 'flex' }}
        >
          <button 
            className={`nav-item ${currentView === 'songs' ? 'active' : ''}`}
            onClick={() => onViewChange('songs')}
            title={isCollapsed ? 'Library' : ''}
          >
            <FileMusicIcon size={20} />
            {!isCollapsed && <span>Library</span>}
          </button>
          <button 
            className={`nav-item ${currentView === 'favorites' ? 'active' : ''}`}
            onClick={() => onViewChange('favorites')}
            title={isCollapsed ? 'Favorites' : ''}
          >
            <Heart size={20} />
            {!isCollapsed && <span>Favorites</span>}
          </button>
          <button 
            className={`nav-item ${currentView === 'most-played' ? 'active' : ''}`}
            onClick={() => onViewChange('most-played')}
            title={isCollapsed ? 'Most Played' : ''}
          >
            <TrendingUp size={20} />
            {!isCollapsed && <span>Most Played</span>}
          </button>
          <button 
            className={`nav-item ${currentView === 'recently-played' ? 'active' : ''}`}
            onClick={() => onViewChange('recently-played')}
            title={isCollapsed ? 'Recently Played' : ''}
          >
            <Clock size={20} />
            {!isCollapsed && <span>Recently Played</span>}
          </button>
        </nav>

        {!isCollapsed && !playlistsCollapsed && (
          <div className="playlists-section">
            <div className="playlists-category-header">
              <ListMusic size={16} />
              <span>Your Playlists</span>
            </div>
            <button className="create-playlist-button" onClick={onCreatePlaylist}>
              <Plus size={18} />
              <span>Create Playlist</span>
            </button>
            <button className="create-playlist-button" onClick={onImportPlaylistRequest}>
              <Upload size={18} />
              <span>Import Playlist</span>
            </button>
            <div className="playlists-list">
              {playlists.map(playlist => (
                <button
                  key={playlist.id}
                  className={`playlist-item ${selectedPlaylistId === playlist.id ? 'active' : ''}`}
                  onClick={() => onSelectPlaylist(playlist.id)}
                  title={playlist.name}
                >
                  <ListMusic size={16} />
                  <span className="playlist-name">{playlist.name}</span>
                  <span className="playlist-count">({playlist.songs.length})</span>
                </button>
              ))}
            </div>
          </div>
        )}
      </div>

      <div className="sidebar-section">
        <button className="folder-button" onClick={onOpenSettings || onSelectFolder} title={isCollapsed ? 'Settings' : ''}>
          <Settings2Icon size={18} />
          {!isCollapsed && <span>Settings</span>}
        </button>
      </div>
    </div>
  );
};

function areSidebarPropsEqual(prev, next) {
  const keys = Object.keys(next);
  if (keys.length !== Object.keys(prev).length) return false;
  for (let i = 0; i < keys.length; i++) {
    const k = keys[i];
    if (typeof next[k] === 'function' && typeof prev[k] === 'function') continue;
    if (prev[k] !== next[k]) return false;
  }
  return true;
}

export default React.memo(Sidebar, areSidebarPropsEqual);

