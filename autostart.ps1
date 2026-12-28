# Starts Glint at sign-in, with a shortcut in the Startup folder.
$shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut("$([Environment]::GetFolderPath('Startup'))\Glint.lnk")
$shortcut.TargetPath = "$HOME\.glzr\glint\glint.exe"
$shortcut.WorkingDirectory = "$HOME\.glzr\glint"
$shortcut.Save()
Get-ChildItem ([Environment]::GetFolderPath('Startup')) -Filter *.lnk | Select-Object Name, Length
