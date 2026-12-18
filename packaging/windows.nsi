Unicode true
RequestExecutionLevel user
Name "Session Scheduler"
OutFile "../target/SessionSchedulerSetup.exe"
InstallDir "$LOCALAPPDATA\Programs\Session Scheduler"
SetCompressor zlib
Page instfiles

!include FileFunc.nsh
!include LogicLib.nsh
Var Legacy

!macro CheckPath path
  System::Call 'kernel32::GetFileAttributesW(w "${path}") i.r0'
  IntOp $0 $0 & 0x400
  IntCmp $0 0 +2
  Goto unsafe
!macroend

!macro CheckStopped path
  !insertmacro CheckPath "$Legacy\${path}"
  ; Reject read-only files before deleting any component.
  System::Call 'kernel32::GetFileAttributesW(w "$Legacy\${path}") i.r0'
  IntOp $0 $0 & 1
  IntCmp $0 0 +2
  Goto unsafe
  System::Call 'kernel32::CreateFileW(w "$Legacy\${path}", i 0x10000, i 0, p 0, i 3, i 0, p 0) p.r0'
  StrCmp $0 -1 unsafe
  System::Call 'kernel32::CloseHandle(p r0)'
!macroend

!macro LegacyState operation
  !insertmacro ${operation} "state\registry\sessions.sqlite"
  !insertmacro ${operation} "state\registry\sessions.sqlite-wal"
  !insertmacro ${operation} "state\registry\sessions.sqlite-shm"
  !insertmacro ${operation} "state\registry\sessions.sqlite-journal"
  !insertmacro ${operation} "state\event-subscriptions.json"
  !insertmacro ${operation} "state\pending-events.json"
  !insertmacro ${operation} "state\trusted-workspaces.json"
!macroend

!macro CheckState path
  ${If} ${FileExists} "$Legacy\${path}"
    !insertmacro CheckStopped "${path}"
  ${EndIf}
!macroend

!macro RemoveState path
  Delete "$Legacy\${path}"
!macroend

Section
  SetShellVarContext current
  ; Silent mode is exclusively for tests. No fallback to the user profile.
  IfSilent trial
  StrCmp $INSTDIR "$LOCALAPPDATA\Programs\Session Scheduler" 0 unsafe
  StrCpy $Legacy "$LOCALAPPDATA\SessionSchedulerLocal"
  Goto inspect

  trial:
  ${GetParent} "$INSTDIR" $1
  ${GetParent} "$1" $2
  StrCmp $2 "$TEMP" 0 unsafe
  StrCmp $INSTDIR "$1\app" 0 unsafe
  !insertmacro CheckPath "$1"
  StrCpy $Legacy "$1\SessionSchedulerLocal"

  inspect:
  IfFileExists "$INSTDIR\*.*" 0 checkDesktop
  !insertmacro CheckPath "$INSTDIR"
  checkDesktop:
  IfFileExists "$INSTDIR\scheduler-desktop.exe" install
  IfFileExists "$Legacy\*.*" 0 install
  !insertmacro CheckPath "$Legacy"
  !insertmacro CheckStopped "session-scheduler.exe"
  !insertmacro CheckStopped "Start-SessionScheduler.ps1"
  !insertmacro CheckStopped "Get-DesktopMcpHeaders.ps1"
  !insertmacro CheckPath "$Legacy\tunnel-client-v0.0.21"
  !insertmacro CheckStopped "tunnel-client-v0.0.21\tunnel-client.exe"
  !insertmacro CheckPath "$Legacy\state"
  IfFileExists "$Legacy\state\registry\*.*" 0 checkStateFiles
  !insertmacro CheckPath "$Legacy\state\registry"

  checkStateFiles:
  !insertmacro LegacyState CheckState
  IfSilent clean
  MessageBox MB_YESNO|MB_DEFBUTTON2 "Remove the previous Scheduler and its registry and subscriptions permanently, without backup? This deletes tunnel-client.exe. To reuse Secure Tunnel, install and configure a separate client outside SessionSchedulerLocal before continuing. Close Scheduler and Secure Tunnel first." IDYES clean
  Abort

  clean:
  ClearErrors
  Delete "$Legacy\session-scheduler.exe"
  IfErrors unsafe
  Delete "$Legacy\tunnel-client-v0.0.21\tunnel-client.exe"
  IfErrors unsafe
  !insertmacro LegacyState RemoveState
  Delete "$Legacy\Get-DesktopMcpHeaders.ps1"
  Delete "$Legacy\Start-SessionScheduler.ps1"
  IfErrors unsafe
  RMDir "$Legacy\state\registry"
  RMDir "$Legacy\state"
  RMDir "$Legacy\tunnel-client-v0.0.21"
  RMDir "$Legacy"

  install:
  SetOutPath "$INSTDIR"
  File /r "../target/package/*"
  IfSilent done
  CreateShortCut "$SMPROGRAMS\Session Scheduler.lnk" "$INSTDIR\scheduler-desktop.exe"
  Exec '"$INSTDIR\scheduler-desktop.exe"'
  Goto done
  unsafe:
  IfSilent +2
  MessageBox MB_OK "Cannot replace this installation safely. Close Scheduler and Secure Tunnel and verify the installation directory."
  SetErrorLevel 2
  Abort
  done:
SectionEnd
