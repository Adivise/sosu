import { convertFileSrc } from '@tauri-apps/api/core';

export function toOsuUrl(filePath, options = {}) {
  if (!filePath) return '';
  if (/^https?:\/\//i.test(filePath)) return filePath;
  const base = (typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window)
    ? convertFileSrc(filePath, 'osu')
    : `osu://${encodeURIComponent(filePath)}`;
  if (options && options.thumb) {
    return `${base}?thumb=1`;
  }
  return base;
}
