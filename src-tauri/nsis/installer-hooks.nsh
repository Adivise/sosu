!macro NSIS_HOOK_POSTINSTALL
  CreateDirectory "$INSTDIR\data"
  SetShellVarContext current
  CreateShortcut "$DESKTOP\sosu!.lnk" "$INSTDIR\${MAINBINARYNAME}.exe" "" "$INSTDIR\${MAINBINARYNAME}.exe" 0
  CreateShortcut "$DESKTOP\sosu! Overlays.lnk" "$INSTDIR\${MAINBINARYNAME}.exe" "--overlay-only" "$INSTDIR\${MAINBINARYNAME}.exe" 0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  SetShellVarContext current
  Delete "$DESKTOP\sosu!.lnk"
  Delete "$DESKTOP\sosu! Overlays.lnk"
!macroend

!macro NSIS_HOOK_PREFINISHPAGE
  !undef MUI_FINISHPAGE_SHOWREADME
!macroend
