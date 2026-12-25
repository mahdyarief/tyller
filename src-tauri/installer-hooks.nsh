; "Open in Tyller" shell verbs for folders, folder backgrounds, and drives.
; HKCU matches installer currentUser scope. %V = clicked path.
; NoWorkingDirectory keeps Explorer from overriding %V (System32 on Drive).

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Classes\Directory\shell\OpenInTyller" "" "Open in Tyller"
  WriteRegStr HKCU "Software\Classes\Directory\shell\OpenInTyller" "Icon" '"$INSTDIR\tyller.exe",0'
  WriteRegStr HKCU "Software\Classes\Directory\shell\OpenInTyller" "NoWorkingDirectory" ""
  WriteRegStr HKCU "Software\Classes\Directory\shell\OpenInTyller\command" "" '"$INSTDIR\tyller.exe" "%V"'

  WriteRegStr HKCU "Software\Classes\Directory\Background\shell\OpenInTyller" "" "Open in Tyller"
  WriteRegStr HKCU "Software\Classes\Directory\Background\shell\OpenInTyller" "Icon" '"$INSTDIR\tyller.exe",0'
  WriteRegStr HKCU "Software\Classes\Directory\Background\shell\OpenInTyller" "NoWorkingDirectory" ""
  WriteRegStr HKCU "Software\Classes\Directory\Background\shell\OpenInTyller\command" "" '"$INSTDIR\tyller.exe" "%V"'

  WriteRegStr HKCU "Software\Classes\Drive\shell\OpenInTyller" "" "Open in Tyller"
  WriteRegStr HKCU "Software\Classes\Drive\shell\OpenInTyller" "Icon" '"$INSTDIR\tyller.exe",0'
  WriteRegStr HKCU "Software\Classes\Drive\shell\OpenInTyller" "NoWorkingDirectory" ""
  WriteRegStr HKCU "Software\Classes\Drive\shell\OpenInTyller\command" "" '"$INSTDIR\tyller.exe" "%V"'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Classes\Directory\shell\OpenInTyller"
  DeleteRegKey HKCU "Software\Classes\Directory\Background\shell\OpenInTyller"
  DeleteRegKey HKCU "Software\Classes\Drive\shell\OpenInTyller"
!macroend
