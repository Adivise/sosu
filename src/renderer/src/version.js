// This file is auto-generated - do not edit manually
// Version is synced from package.json during build
import { getVersion } from '@tauri-apps/api/app';

/* global __APP_VERSION__ */
export const VERSION = typeof __APP_VERSION__ !== 'undefined' ? __APP_VERSION__ : '3.0.0';

export async function getAppVersion() {
  try {
    return await getVersion();
  } catch {
    return VERSION;
  }
}
