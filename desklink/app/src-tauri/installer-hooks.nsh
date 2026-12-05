; Zaki Link NSIS hooks (Tauri `installerHooks`).
;
; The optional secure-desktop helper is a SYSTEM service in Program Files\Zaki Link Helper plus
; machine-wide state in ProgramData\ZakiLink. The per-user uninstaller does not own them, so before it
; removes the app it asks the INSTALLED helper (admin-only location) to remove them. That only works
; when this uninstaller is already elevated: otherwise the helper refuses (nothing is changed) and the
; person gets a clear message telling them to remove the service from the app's Settings first.
; Never run while the installer is only updating the app.
;
; The same hook also removes the "start with Windows" Run-key value (autostart.rs).

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ; "start with Windows" (Settings, off by default) is one value in this user's Run key: remove it with the app
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "ZakiLink"
    ${If} ${FileExists} "$PROGRAMFILES64\Zaki Link Helper\zakilink-helper.exe"
      nsExec::ExecToLog '"$PROGRAMFILES64\Zaki Link Helper\zakilink-helper.exe" --uninstall-service'
      Pop $0
      ${If} $0 != 0
        MessageBox MB_OK|MB_ICONEXCLAMATION "لم تُزَل خدمة الشاشة الآمنة لأنها تحتاج صلاحيات مدير، فستبقى الخدمة وملفاتها على الجهاز.$\r$\n$\r$\nأزلها من إعدادات Zaki Link (قسم التحكم بشاشة القفل وUAC ← إزالة الخدمة) قبل إلغاء التثبيت، أو شغّل الأمر التالي من موجّه أوامر بصلاحيات مدير:$\r$\n$\"$PROGRAMFILES64\Zaki Link Helper\zakilink-helper.exe$\" --uninstall-service" /SD IDOK
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend
