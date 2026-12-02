; Hooks for the NSIS installer that Tauri builds (bundle.windows.nsis.installerHooks).
;
; The desktop app registers the WingDriveDaemon scheduled task, which starts the daemon when the
; user logs in. The task lives in Task Scheduler, outside the install folder, so the uninstaller
; has to remove it. An update runs the uninstaller with /UPDATE and keeps the task: the new
; version installs to the same folder and the task still points at the right daemon.

!macro WINGDRIVE_REMOVE_DAEMON_TASK NAME
  nsExec::Exec '"$SYSDIR\schtasks.exe" /End /TN "${NAME}"'
  Pop $0
  nsExec::Exec '"$SYSDIR\schtasks.exe" /Delete /TN "${NAME}" /F'
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    !insertmacro WINGDRIVE_REMOVE_DAEMON_TASK "WingDriveDaemon"
    ; Name of the task before the rename.
    !insertmacro WINGDRIVE_REMOVE_DAEMON_TASK "SpacedriveDaemon"
  ${EndIf}
!macroend
