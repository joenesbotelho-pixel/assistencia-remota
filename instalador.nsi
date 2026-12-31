; Instalador da Assistência Remota: só para o usuário atual, sem pedir administrador.
Unicode true
!include MUI2.nsh
!include FileFunc.nsh
!include WinVer.nsh
!include x64.nsh
!include Sections.nsh
!define NOME "Assistência Remota"
!define EXE "AssistenciaRemota.exe"
!define CHAVE "Software\Microsoft\Windows\CurrentVersion\Uninstall\AssistenciaRemota"

Var Atualizar
Var Espera

Name "${NOME}"
OutFile "${SAIDA}"
InstallDir "$LOCALAPPDATA\Programs\AssistenciaRemota"
InstallDirRegKey HKCU "${CHAVE}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true
BrandingText "${NOME} ${VERSAO}"
VIProductVersion "${VERSAO}.0"
VIAddVersionKey "ProductName" "${NOME}"
VIAddVersionKey "FileDescription" "Instalador da ${NOME}"
VIAddVersionKey "FileVersion" "${VERSAO}"
VIAddVersionKey "LegalCopyright" "GPL-3.0"

!define MUI_ICON "assets\icone.ico"
!define MUI_UNICON "assets\icone.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_COMPONENTSPAGE_NODESC
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "PortugueseBR"

; O Windows não deixa abrir para escrita um programa em uso.
!macro FECHADO ID
  ${Do}
    ${IfNot} ${FileExists} "$INSTDIR\${EXE}"
      ${ExitDo}
    ${EndIf}
    ClearErrors
    FileOpen $0 "$INSTDIR\${EXE}" a
    ${IfNot} ${Errors}
      FileClose $0
      ${ExitDo}
    ${EndIf}
    ; Numa atualização, o app acabou de receber a ordem de fechar.
    ${If} $Atualizar == 1
    ${AndIf} $Espera < 30
      IntOp $Espera $Espera + 1
      Sleep 500
      ${Continue}
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "A ${NOME} está aberta. Feche-a e tente de novo." /SD IDCANCEL IDRETRY repete${ID}
    SetErrorLevel 2
    Quit
    repete${ID}:
  ${Loop}
!macroend

Section "${NOME}" principal
  SectionIn RO
  !insertmacro FECHADO instala
  SetOutPath "$INSTDIR"
  File /r "target\pacote\*"
  WriteUninstaller "$INSTDIR\Desinstalar.exe"
  CreateShortcut "$SMPROGRAMS\${NOME}.lnk" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${CHAVE}" "DisplayName" "${NOME}"
  WriteRegStr HKCU "${CHAVE}" "DisplayVersion" "${VERSAO}"
  WriteRegStr HKCU "${CHAVE}" "Publisher" "Joenes Botelho"
  WriteRegStr HKCU "${CHAVE}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${CHAVE}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${CHAVE}" "UninstallString" '"$INSTDIR\Desinstalar.exe"'
  WriteRegStr HKCU "${CHAVE}" "QuietUninstallString" '"$INSTDIR\Desinstalar.exe" /S'
  WriteRegDWORD HKCU "${CHAVE}" "NoModify" 1
  WriteRegDWORD HKCU "${CHAVE}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${CHAVE}" "EstimatedSize" $0
SectionEnd

Section "Atalho na área de trabalho" area
  CreateShortcut "$DESKTOP\${NOME}.lnk" "$INSTDIR\${EXE}"
SectionEnd

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "A ${NOME} precisa do Windows 10 ou 11 de 64 bits." /SD IDOK
    Abort
  ${EndIf}
  StrCpy $Espera 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/ATUALIZAR" $1
  ${IfNot} ${Errors}
    StrCpy $Atualizar 1
    ; Quem apagou o atalho não o quer de volta.
    ${IfNot} ${FileExists} "$DESKTOP\${NOME}.lnk"
      !insertmacro UnselectSection ${area}
    ${EndIf}
  ${EndIf}
FunctionEnd

Function .onInstSuccess
  ${If} $Atualizar == 1
    Exec '"$INSTDIR\${EXE}"'
  ${EndIf}
FunctionEnd

Section "Uninstall"
  StrCpy $Atualizar 0
  !insertmacro FECHADO remove
  RMDir /r "$INSTDIR\licencas"
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\avcodec-*.dll"
  Delete "$INSTDIR\avutil-*.dll"
  Delete "$INSTDIR\swresample-*.dll"
  Delete "$INSTDIR\Desinstalar.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NOME}.lnk"
  Delete "$DESKTOP\${NOME}.lnk"
  DeleteRegKey HKCU "${CHAVE}"
SectionEnd
