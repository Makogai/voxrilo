; One step without questions: unpacks Voxrilo to a temporary folder and lets it
; install itself for this account, as the button in its settings does.
; Needs VERSION, FILES (a folder) and OUTPUT.
Unicode true
SetCompressor /SOLID lzma
SetCompressorDictSize 64
RequestExecutionLevel user
SilentInstall silent
ManifestDPIAware true
Name "Voxrilo"
Icon "voxrilo.ico"
OutFile "${OUTPUT}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Voxrilo"
VIAddVersionKey "FileDescription" "Voxrilo Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Makogai"

Section
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "${FILES}\Voxrilo.exe"
  File "${FILES}\THIRD-PARTY-NOTICES.txt"
  IfErrors failed
  ExecWait '"$PLUGINSDIR\Voxrilo.exe" --install' $0
  ; The folder can only be removed when nothing uses it.
  SetOutPath "$TEMP"
  SetErrorLevel $0
  Return
failed:
  MessageBox MB_ICONSTOP "Voxrilo could not be unpacked. Is there enough free space?"
  SetErrorLevel 2
SectionEnd
