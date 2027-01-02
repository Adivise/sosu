export const MODULES_CHANGED_EVENT = 'sosu-modules-changed';

export function notifyModulesChanged() {
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(MODULES_CHANGED_EVENT));
  }
}

/**
 * Returns all UI actions registered by currently installed modules
 * for a given host surface (e.g. "beatmap-context-menu").
 */
export function getSurfaceActions(modules, surface) {
  if (!Array.isArray(modules)) return [];
  const actions = [];
  for (const mod of modules) {
    if (!mod || !mod.installed) continue;
    if (!Array.isArray(mod.actions)) continue;
    for (const action of mod.actions) {
      if (action?.surface === surface) {
        actions.push({
          ...action,
          moduleId: mod.id,
          moduleName: mod.name,
          moduleWindow: mod.window || null,
        });
      }
    }
  }
  return actions;
}
