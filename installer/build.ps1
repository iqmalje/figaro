# Builds Figaro and its installer into `target\installer`. Needs Inno Setup 6.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") |
  Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 is missing: winget install JRSoftware.InnoSetup' }

Push-Location $root
try {
  $package = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json)
  $version = $package.packages[0].version
  $output = "$root\target\installer"

  # This replaces the flags in `.cargo\config.toml`, and keeps this PC's user name out of the program.
  $env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$env:USERPROFILE=~"
  cargo build --release --locked --target x86_64-pc-windows-msvc
  if ($LASTEXITCODE) { throw 'the build failed' }

  $exe = "$($package.target_directory)\x86_64-pc-windows-msvc\release\figaro.exe"
  & $iscc /Qp "/DVersion=$version" "/DExe=$exe" "/DOutput=$output" "$PSScriptRoot\figaro.iss"
  if ($LASTEXITCODE) { throw 'the installer failed' }

  $setup = Get-Item "$output\figaro-$version-setup.exe"
  # `sha256sum` can't read Windows line endings.
  [IO.File]::WriteAllText("$setup.sha256", "$((Get-FileHash $setup).Hash.ToLower())  $($setup.Name)`n")
  $setup.FullName
} finally {
  $env:RUSTFLAGS = $null
  Pop-Location
}
