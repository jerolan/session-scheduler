Unicode true
RequestExecutionLevel user
Name "Session Scheduler"
OutFile "../target/SessionSchedulerSetup.exe"
InstallDir "$LOCALAPPDATA\Programs\Session Scheduler"
SetCompressor zlib
Page instfiles

Section
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  ; Recognize only the explicitly owned first-install layout.
  IfFileExists "$INSTDIR\legacy-scheduler.ini" 0 install
  ReadINIStr $0 "$INSTDIR\legacy-scheduler.ini" "owner" "id"
  StrCmp $0 "session-scheduler-v0" 0 unsafe
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r0'
  IntOp $0 $0 & 0x400
  IntCmp $0 0 clean unsafe unsafe
  clean:
  ClearErrors
  Delete "$INSTDIR\session-scheduler.exe"
  Delete "$INSTDIR\legacy-registry.sqlite"
  Delete "$INSTDIR\legacy-subscriptions.json"
  IfErrors unsafe
  Delete "$INSTDIR\legacy-scheduler.ini"
  install:
  File /r "../target/package/*"
  IfSilent done
  CreateShortCut "$SMPROGRAMS\Session Scheduler.lnk" "$INSTDIR\scheduler-desktop.exe"
  Exec '"$INSTDIR\scheduler-desktop.exe"'
  Goto done
  unsafe:
  SetErrorLevel 2
  Abort
  done:
SectionEnd
