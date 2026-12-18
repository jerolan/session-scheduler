Unicode true
RequestExecutionLevel user
Name "Session Scheduler"
OutFile "${INSTALLER}"
InstallDir "$LOCALAPPDATA\Programs\Session Scheduler"
SetCompressor zlib
Page instfiles

!include FileFunc.nsh
!include LogicLib.nsh


!macro CheckPath path
  System::Call 'kernel32::GetFileAttributesW(w "${path}") i.r0'
  IntOp $0 $0 & 0x400
  IntCmp $0 0 +2
  Goto unsafe
!macroend

Section
  SetShellVarContext current
  ; Silent mode is exclusively for tests. No fallback to the user profile.
  IfSilent trial
  StrCmp $INSTDIR "$LOCALAPPDATA\Programs\Session Scheduler" 0 unsafe
  Goto inspect

  trial:
  ${GetParent} "$INSTDIR" $1
  ${GetParent} "$1" $2
  StrCmp $2 "$TEMP" 0 unsafe
  StrCmp $INSTDIR "$1\app" 0 unsafe
  !insertmacro CheckPath "$1"

  inspect:
  ; Install side by side. Never inspect, stop or remove SessionSchedulerLocal.
  IfFileExists "$INSTDIR\*.*" 0 install
  !insertmacro CheckPath "$INSTDIR"

  install:
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\*"
  IfSilent done
  CreateShortCut "$SMPROGRAMS\Session Scheduler.lnk" "$INSTDIR\scheduler-desktop.exe"
  Exec '"$INSTDIR\scheduler-desktop.exe"'
  Goto done
  unsafe:
  IfSilent +2
  MessageBox MB_OK "Cannot install safely. Verify the installation directory."
  SetErrorLevel 2
  Abort
  done:
SectionEnd
