; Installs Figaro for the current user, without administrator rights. `build.ps1` compiles this.
; What Figaro remembers lives in `~\.glzr\figaro`, which neither installing nor uninstalling touches.

[Setup]
AppId={{3BCBD670-462C-45B6-9802-095D53EE62D0}
AppName=Figaro
AppVersion={#Version}
AppVerName=Figaro {#Version}
AppPublisher=Iqmal Aizat
AppPublisherURL=https://github.com/iqmalje/figaro
AppSupportURL=https://github.com/iqmalje/figaro/issues
DefaultDirName={localappdata}\Programs\Figaro
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 11.
MinVersion=10.0.22000
LicenseFile=..\LICENSE
UninstallDisplayName=Figaro
UninstallDisplayIcon={app}\figaro.exe
OutputDir={#Output}
OutputBaseFilename=figaro-{#Version}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Figaro stays running in the background, so an update has to stop it.
CloseApplications=force
RestartApplications=no

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Figaro"; Filename: "{app}\figaro.exe"

[Run]
Filename: "{app}\figaro.exe"; Description: "Start Figaro"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Stops this copy and removes its sign-in shortcut. A copy kept elsewhere is left alone.
Filename: "powershell.exe"; Parameters: "-NoProfile -NonInteractive -Command ""$exe = '{code:Quoted|{app}\figaro.exe}'; Get-Process figaro -ErrorAction SilentlyContinue | Where-Object Path -eq $exe | Stop-Process -Force; $link = '{code:Quoted|{userstartup}\Figaro.lnk}'; if ((Test-Path -LiteralPath $link) -and (New-Object -ComObject WScript.Shell).CreateShortcut($link).TargetPath -eq $exe) {{ Remove-Item -LiteralPath $link }"""; Flags: runhidden waituntilterminated; RunOnceId: "StopFigaro"

[Code]
{ A path for a single-quoted PowerShell string, as user names may have an apostrophe. }
function Quoted(Path: String): String;
begin
  Result := ExpandConstant(Path);
  StringChangeEx(Result, '''', '''''', True);
end;
