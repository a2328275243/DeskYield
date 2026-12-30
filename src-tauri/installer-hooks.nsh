; The stock NSIS template remembers the install folder after normal removal.
; Remove our own location only when it names this installation. Preserve other
; values, app data, held items and all state during an in-place upgrade.
!macro NSIS_HOOK_POSTUNINSTALL
  Push $0
  ${If} $UpdateMode <> 1
    ReadRegStr $0 SHCTX "${MANUPRODUCTKEY}" ""
    ${If} $0 == $INSTDIR
      DeleteRegValue SHCTX "${MANUPRODUCTKEY}" ""
      DeleteRegKey /ifempty SHCTX "${MANUPRODUCTKEY}"
      DeleteRegKey /ifempty SHCTX "${MANUKEY}"
    ${EndIf}
  ${EndIf}
  Pop $0
!macroend
