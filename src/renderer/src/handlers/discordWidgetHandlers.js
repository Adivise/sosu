export const buildDiscordPayload = ({ currentSong, isPlaying, currentTime, duration }) => {
  if (!currentSong) return null;
  return {
    title: currentSong.title || 'Unknown Song',
    artist: currentSong.artist || 'Unknown Artist',
    album: currentSong.album || '',
    creator: currentSong.creator || null,
    bpm: currentSong.bpm || null,
    currentTime: typeof currentTime === 'number' ? currentTime : 0,
    duration: currentSong.duration ?? duration,
    paused: !isPlaying,
    imageFile: currentSong.imageFile || null,
    beatmapSetId: currentSong.beatmapSetId || null,
    beatmapId: currentSong.beatmapId || null
  };
};

export const dispatchDiscord = ({
  electronAPI,
  payload,
  immediate,
  throttleMs,
  lastSentRef,
  pendingTimerRef,
  pendingPayloadRef
}) => {
  if (!electronAPI || !electronAPI.setDiscordRichPresence) return;
  const now = Date.now();

  if (immediate || now - lastSentRef.current >= throttleMs) {
    if (payload) {
      electronAPI.setDiscordRichPresence(true, payload);
    } else {
      electronAPI.setDiscordRichPresence(false);
    }
    lastSentRef.current = now;
    if (pendingTimerRef.current) {
      clearTimeout(pendingTimerRef.current);
      pendingTimerRef.current = null;
    }
    pendingPayloadRef.current = null;
    return;
  }

  pendingPayloadRef.current = payload;
  const wait = throttleMs - (now - lastSentRef.current);
  if (pendingTimerRef.current) clearTimeout(pendingTimerRef.current);
  pendingTimerRef.current = setTimeout(() => {
    const p = pendingPayloadRef.current;
    if (!electronAPI || !electronAPI.setDiscordRichPresence) return;
    if (p) electronAPI.setDiscordRichPresence(true, p);
    else electronAPI.setDiscordRichPresence(false);
    lastSentRef.current = Date.now();
    pendingPayloadRef.current = null;
    pendingTimerRef.current = null;
  }, wait);
};

export const clearDispatchTimers = ({ pendingDiscordTimerRef }) => {
  if (pendingDiscordTimerRef.current) {
    clearTimeout(pendingDiscordTimerRef.current);
    pendingDiscordTimerRef.current = null;
  }
};
