Unicode true
RequestExecutionLevel user
Name "Session Scheduler"
OutFile "${INSTALLER}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "Session Scheduler"
VIAddVersionKey "LegalCopyright" "Session Scheduler"
InstallDir "$LOCALAPPDATA\Programs\SessionSchedulerConnections"
SetCompressor zlib
!ifdef UPDATE_FIXTURE
AutoCloseWindow true
!endif
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

!define PRODUCT_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\SessionSchedulerConnections"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

!include FileFunc.nsh

!macro RequirePlainDirectory path
  System::Call 'kernel32::GetFileAttributesW(w "${path}") i.r0'
  IntOp $0 $0 & 0x410 ; directory bit set, reparse-point bit clear
  IntCmp $0 0x10 +2
  Goto unsafe
!macroend

Section
  SetShellVarContext current
  IfSilent trial
  StrCmp $INSTDIR "$LOCALAPPDATA\Programs\SessionSchedulerConnections" 0 unsafe
  !insertmacro RequirePlainDirectory "$LOCALAPPDATA"
  CreateDirectory "$LOCALAPPDATA\Programs"
  !insertmacro RequirePlainDirectory "$LOCALAPPDATA\Programs"
  !insertmacro RequirePlainDirectory "$SMPROGRAMS"
  StrCpy $4 "$SMPROGRAMS\Session Scheduler"
  Goto claim

  trial:
  ; Silent runs can only write inside a precreated, isolated test directory.
  ${GetParent} "$INSTDIR" $1
  ${GetParent} "$1" $2
  StrCmp $2 "$TEMP" 0 unsafe
  StrCmp $INSTDIR "$1\app" 0 unsafe
  ${GetFileName} "$1" $3
  StrCpy $3 $3 18
  StrCmp $3 "scheduler-install-" 0 unsafe
  !insertmacro RequirePlainDirectory "$2"
  !insertmacro RequirePlainDirectory "$1"
  StrCpy $4 "$1\Start Menu"

  claim:
  ; CreateDirectoryW fails on existing entries, including empty directories and junctions.
  System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR", p 0) i.r0'
  StrCmp $0 0 unsafe
  System::Call 'kernel32::CreateDirectoryW(w "$4", p 0) i.r0'
  StrCmp $0 0 occupied_menu

  ClearErrors
  SetOutPath "$INSTDIR"
  SetOverwrite off
  File /r "${STAGE}\*"
  IfErrors failed
  SetOutPath "$INSTDIR"
  CreateShortCut "$4\Session Scheduler.lnk" "$INSTDIR\scheduler-desktop.exe"
  IfErrors failed
  IfSilent done
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  IfErrors failed
  WriteRegStr HKCU "${PRODUCT_KEY}" "DisplayName" "Session Scheduler"
  WriteRegStr HKCU "${PRODUCT_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${PRODUCT_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  IfErrors failed
  ExecWait '"$INSTDIR\scheduler-desktop.exe" --install-login' $0
  IfErrors failed
  StrCmp $0 0 +2
  MessageBox MB_OK "No se pudo activar el inicio automático. Vuelve a intentarlo en Ajustes."
  !ifndef UPDATE_FIXTURE
  Exec '"$INSTDIR\scheduler-desktop.exe"'
  !endif
  Goto done

  occupied_menu:
  RMDir "$INSTDIR" ; just claimed and still empty
  unsafe:
  IfSilent +2
  MessageBox MB_OK "Cannot install safely. The installation or Start menu location is unavailable or already occupied."
  SetErrorLevel 2
  Abort

  failed:
  IfSilent +2
  MessageBox MB_OK "Session Scheduler setup did not complete."
  SetErrorLevel 3
  Abort
  done:
SectionEnd

!macro CheckPayloadDirectory name
  IfFileExists "$INSTDIR\${name}" 0 checked_${name}
  !insertmacro RequirePlainDirectory "$INSTDIR\${name}"
  checked_${name}:
!macroend

Section "Uninstall"
  SetShellVarContext current
  StrCmp $INSTDIR "$LOCALAPPDATA\Programs\SessionSchedulerConnections" 0 unsafe
  !insertmacro RequirePlainDirectory "$LOCALAPPDATA"
  !insertmacro RequirePlainDirectory "$LOCALAPPDATA\Programs"
  !insertmacro RequirePlainDirectory "$INSTDIR"
  !insertmacro RequirePlainDirectory "$SMPROGRAMS"
  !insertmacro CheckPayloadDirectory transport
  !insertmacro CheckPayloadDirectory adapter
  !insertmacro CheckPayloadDirectory claude
  ; Delete only the installed payload. Keep the separate Connections profile.
  ClearErrors
  Delete "$INSTDIR\scheduler-desktop.exe"
  IfErrors busy
  DeleteRegValue HKCU "${RUN_KEY}" "com.jerolan.SessionScheduler"
  ClearErrors
  ReadRegStr $0 HKCU "${RUN_KEY}" "com.jerolan.SessionScheduler"
  IfErrors removed
  Goto unsafe
  removed:
  ClearErrors
  Delete "$INSTDIR\session-scheduler.exe"
  Delete "$INSTDIR\node.exe"
  Delete "$INSTDIR\codex-acp.cmd"
  RMDir /r "$INSTDIR\transport"
  RMDir /r "$INSTDIR\adapter"
  RMDir /r "$INSTDIR\claude"
  IfErrors busy
  IfFileExists "$SMPROGRAMS\Session Scheduler\Session Scheduler.lnk" 0 finish
  !insertmacro RequirePlainDirectory "$SMPROGRAMS\Session Scheduler"
  Delete "$SMPROGRAMS\Session Scheduler\Session Scheduler.lnk"
  RMDir "$SMPROGRAMS\Session Scheduler"
  finish:
  DeleteRegKey HKCU "${PRODUCT_KEY}"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Goto done
  busy:
  IfSilent +2
  MessageBox MB_OK "Elige Salir en la bandeja, espera a que termine Session Scheduler y vuelve a intentarlo."
  SetErrorLevel 3
  Abort
  unsafe:
  SetErrorLevel 2
  Abort
  done:
SectionEnd
