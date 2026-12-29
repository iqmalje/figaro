; Installs Glint for the current user, without administrator rights. `build.ps1` compiles this.
; What Glint remembers lives in `~\.glzr\glint`, which neither installing nor uninstalling touches.

[Setup]
AppId={{6E0B1C52-7D0A-4C1E-9B7B-5F1C6B2F9A41}
AppName=Glint
AppVersion={#Version}
AppVerName=Glint {#Version}
AppPublisher=Iqmal Aizat
AppPublisherURL=https://github.com/iqmalje/glint
AppSupportURL=https://github.com/iqmalje/glint/issues
DefaultDirName={localappdata}\Programs\Glint
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 11.
MinVersion=10.0.22000
LicenseFile=..\LICENSE
UninstallDisplayName=Glint
UninstallDisplayIcon={app}\glint.exe
OutputDir={#Output}
OutputBaseFilename=glint-{#Version}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Glint stays running in the background, so an update has to stop it.
CloseApplications=force
RestartApplications=no

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Glint"; Filename: "{app}\glint.exe"

[Run]
Filename: "{app}\glint.exe"; Description: "Start Glint"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Stops this copy and removes its sign-in shortcut. A copy kept elsewhere is left alone.
Filename: "powershell.exe"; Parameters: "-NoProfile -NonInteractive -Command ""$exe = '{code:Quoted|{app}\glint.exe}'; Get-Process glint -ErrorAction SilentlyContinue | Where-Object Path -eq $exe | Stop-Process -Force; $link = '{code:Quoted|{userstartup}\Glint.lnk}'; if ((Test-Path -LiteralPath $link) -and (New-Object -ComObject WScript.Shell).CreateShortcut($link).TargetPath -eq $exe) {{ Remove-Item -LiteralPath $link }"""; Flags: runhidden waituntilterminated; RunOnceId: "StopGlint"

[Code]
{ A path for a single-quoted PowerShell string, as user names may have an apostrophe. }
function Quoted(Path: String): String;
begin
  Result := ExpandConstant(Path);
  StringChangeEx(Result, '''', '''''', True);
end;
