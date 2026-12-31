import React, { useEffect, useState } from 'react';
import { Play, Pause, SkipBack, SkipForward, X, Music } from 'lucide-react';
import { toOsuUrl } from '../utils/mediaUrl';

const DEFAULT_STATE = {
  title: 'No song playing',
  artist: 'Select a track in sosu',
  imageFile: null,
  isPlaying: false,
  currentTime: 0,
  duration: 0,
  accentColor: '#ff66ab',
};

const normalizeState = (payload) => ({
  title: payload?.title || DEFAULT_STATE.title,
  artist: payload?.artist ?? '',
  imageFile: payload?.imageFile || null,
  isPlaying: Boolean(payload?.isPlaying),
  currentTime: Number(payload?.currentTime) || 0,
  duration: Number(payload?.duration) || 0,
  accentColor: payload?.accentColor || DEFAULT_STATE.accentColor,
});

const MiniPlayer = () => {
  const [state, setState] = useState(DEFAULT_STATE);
  const [imgError, setImgError] = useState(false);

  useEffect(() => {
    const api = window.electronAPI;
    if (!api) return;

    let mounted = true;
    const applyPayload = (payload) => {
      if (!mounted || !payload || typeof payload !== 'object') return;
      setState(normalizeState(payload));
    };

    api.getMiniPlayerState?.().then(applyPayload).catch(() => {});
    api.onMiniPlayerState?.(applyPayload);

    return () => {
      mounted = false;
      api.removeMiniPlayerStateListener?.();
    };
  }, []);

  const coverUrl = state.imageFile ? toOsuUrl(state.imageFile, { thumb: true }) : null;

  useEffect(() => {
    setImgError(false);
  }, [coverUrl]);

  const send = (action) => window.electronAPI?.miniPlayerControl?.(action);
  const close = () => window.electronAPI?.closeMiniPlayer?.();
  const stopDrag = (e) => e.stopPropagation();

  const pct = state.duration > 0 ? Math.min(100, Math.max(0, (state.currentTime / state.duration) * 100)) : 0;
  const accent = state.accentColor || '#ff66ab';

  return (
    <div
      style={{
        width: '100%',
        height: '100%',
        display: 'flex',
        flexDirection: 'column',
        background: 'linear-gradient(135deg, #18181f 0%, #101015 100%)',
        border: '1px solid rgba(255,255,255,0.12)',
        overflow: 'hidden',
      }}
    >
      <div
        data-tauri-drag-region
        style={{
          flex: 1,
          display: 'flex',
          alignItems: 'center',
          gap: 10,
          padding: '10px 12px',
          cursor: 'grab',
        }}
      >
        <div
          data-tauri-drag-region
          style={{
            width: 58,
            height: 58,
            borderRadius: 8,
            overflow: 'hidden',
            background: '#262630',
            flexShrink: 0,
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
          }}
        >
          {coverUrl && !imgError ? (
            <img
              key={coverUrl}
              src={coverUrl}
              alt=""
              draggable={false}
              onError={() => setImgError(true)}
              style={{ width: '100%', height: '100%', objectFit: 'cover', pointerEvents: 'none' }}
            />
          ) : (
            <Music size={24} color="rgba(255,255,255,0.45)" style={{ pointerEvents: 'none' }} />
          )}
        </div>

        <div style={{ flex: 1, minWidth: 0 }} data-tauri-drag-region>
          <div
            data-tauri-drag-region
            style={{
              fontSize: 13,
              fontWeight: 600,
              whiteSpace: 'nowrap',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
            }}
            title={state.title}
          >
            {state.title || 'No song playing'}
          </div>
          <div
            data-tauri-drag-region
            style={{
              fontSize: 11,
              color: 'rgba(255,255,255,0.65)',
              whiteSpace: 'nowrap',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              marginBottom: 6,
            }}
            title={state.artist}
          >
            {state.artist || ''}
          </div>
          <div onMouseDown={stopDrag} style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            <button onClick={() => send('previous')} title="Previous" style={btnStyle}>
              <SkipBack size={14} />
            </button>
            <button
              onClick={() => send('play-pause')}
              title={state.isPlaying ? 'Pause' : 'Play'}
              style={{ ...btnStyle, background: accent, color: '#111', width: 28, height: 28 }}
            >
              {state.isPlaying ? <Pause size={14} /> : <Play size={14} />}
            </button>
            <button onClick={() => send('next')} title="Next" style={btnStyle}>
              <SkipForward size={14} />
            </button>
          </div>
        </div>

        <div onMouseDown={stopDrag} style={{ display: 'flex', flexDirection: 'column', gap: 4, alignSelf: 'flex-start' }}>
          <button onClick={close} title="Close Mini Player" style={iconBtnStyle}>
            <X size={13} />
          </button>
        </div>
      </div>

      <div style={{ height: 4, width: '100%', background: 'rgba(255,255,255,0.1)' }}>
        <div style={{ height: '100%', width: `${pct}%`, background: accent, transition: 'width 0.25s linear' }} />
      </div>
    </div>
  );
};

const btnStyle = {
  border: 'none',
  borderRadius: '50%',
  width: 24,
  height: 24,
  display: 'inline-flex',
  alignItems: 'center',
  justifyContent: 'center',
  background: 'rgba(255,255,255,0.1)',
  color: '#fff',
  cursor: 'pointer',
};

const iconBtnStyle = {
  border: 'none',
  borderRadius: 4,
  width: 20,
  height: 20,
  display: 'inline-flex',
  alignItems: 'center',
  justifyContent: 'center',
  background: 'transparent',
  color: 'rgba(255,255,255,0.6)',
  cursor: 'pointer',
};

export default MiniPlayer;
