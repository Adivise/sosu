export const createCloseRequestHandler = ({
  askBeforeClose,
  closeToTray,
  setShowCloseConfirmDialog,
  electronAPI,
  onBeforeQuit
}) => {
  return async () => {
    if (askBeforeClose) {
      setShowCloseConfirmDialog(true);
      return;
    }

    if (!electronAPI) return;
    if (closeToTray) {
      electronAPI.appMinimizeToTray();
    } else {
      try { await onBeforeQuit?.(); } catch (_) {}
      electronAPI.appQuit();
    }
  };
};

export const handleCloseConfirmMinimize = ({
  dontAskAgain,
  setAskBeforeClose,
  setCloseToTray,
  setShowCloseConfirmDialog,
  electronAPI
}) => {
  if (dontAskAgain) {
    setAskBeforeClose(false);
    setCloseToTray(true);
  }
  setShowCloseConfirmDialog(false);
  if (electronAPI) {
    electronAPI.appMinimizeToTray();
  }
};

export const handleCloseConfirmQuit = async ({
  dontAskAgain,
  setAskBeforeClose,
  setCloseToTray,
  setShowCloseConfirmDialog,
  electronAPI,
  onBeforeQuit
}) => {
  if (dontAskAgain) {
    setAskBeforeClose(false);
    setCloseToTray(false);
  }
  setShowCloseConfirmDialog(false);
  if (electronAPI) {
    try { await onBeforeQuit?.(); } catch (_) {}
    electronAPI.appQuit();
  }
};

export const handleCloseConfirmCancel = ({ setShowCloseConfirmDialog }) => {
  setShowCloseConfirmDialog(false);
};
