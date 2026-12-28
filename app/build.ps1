param([string]$MpvPath)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $sevenZip = Join-Path $PSScriptRoot 'packaging/node_modules/7zip-bin/win/x64/7za.exe'
    if (!(Test-Path -LiteralPath $sevenZip)) { throw 'Run npm ci --ignore-scripts --prefix packaging first.' }
    # The installer is the only distribution. Package directly from Cargo's
    # output and the verified media cache, without a second portable tree.
    cargo rustc --locked --release -- -C strip=symbols
    if ($LASTEXITCODE) { throw 'Rust build failed.' }
    if (!$MpvPath) {
        $MpvPath = Join-Path $PSScriptRoot 'target/mpv.exe'
        $mpvHash = '4339290369818126ff221b40c32b59ea768678418ca66e9cfce9ff4c478b3571'
        if (!(Test-Path -LiteralPath $MpvPath) -or (Get-FileHash -LiteralPath $MpvPath).Hash -ne $mpvHash) {
            # The daily GitHub releases expire. Both hosts carry this exact weekly build.
            $name = 'mpv-x86_64-20261108-git-55d3feb45c.7z'
            $archiveHash = '465faafbf90527421ccc304870f02e59f3f47d3361a6f526ef95f40f8f2c2459'
            $archive = Join-Path $PSScriptRoot 'target/mpv.7z'
            $verified = $false
            foreach ($url in @(
                "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261108/$name",
                "https://downloads.sourceforge.net/project/mpv-player-windows/64bit/$name"
            )) {
                curl.exe --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 180 --retry 2 --output $archive $url
                if (!$LASTEXITCODE -and (Get-FileHash -LiteralPath $archive).Hash -eq $archiveHash) {
                    $verified = $true
                    break
                }
            }
            if (!$verified) { throw 'mpv download failed verification.' }
            & $sevenZip e $archive -otarget -y mpv.exe | Out-Null
            if ($LASTEXITCODE -or (Get-FileHash -LiteralPath $MpvPath).Hash -ne $mpvHash) { throw 'Could not verify mpv.exe.' }
        }
    }
    & "$PSScriptRoot/build-engine.ps1"
    & "$PSScriptRoot/build-media.ps1"
    node --experimental-require-module ./installer.cjs (Resolve-Path -LiteralPath $MpvPath).Path
    if ($LASTEXITCODE) { throw 'Installer build failed.' }
} finally {
    Pop-Location
}
