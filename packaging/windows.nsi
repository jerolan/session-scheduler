Unicode true
RequestExecutionLevel user
Name "Session Scheduler"
OutFile "${INSTALLER}"
InstallDir "$LOCALAPPDATA\Programs\SessionSchedulerConnections"
SetCompressor zlib
Page instfiles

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
  Exec '"$INSTDIR\scheduler-desktop.exe"'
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
