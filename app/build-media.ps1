# Build only the local file inspector and stream-copy tools. No network,
# playback, or transcoding support is needed for the saved video.
$ErrorActionPreference = 'Stop'
$target = Join-Path $PSScriptRoot 'target'
$out = Join-Path $target 'media'
$stamp = (Get-FileHash -LiteralPath $PSCommandPath).Hash
$manifest = Join-Path $out 'build.sha256'
$files = @('ffmpeg.exe', 'ffprobe.exe', 'COPYING.LGPLv2.1')
function Get-MediaStamp {
    $stamp
    foreach ($file in $files) {
        $path = Join-Path $out $file
        if (Test-Path -LiteralPath $path -PathType Leaf) { (Get-FileHash -LiteralPath $path).Hash }
    }
}
if ((Test-Path -LiteralPath $manifest) -and @(Get-MediaStamp).Count -eq 4 -and
    ((Get-Content -LiteralPath $manifest) -join ',') -eq ((Get-MediaStamp) -join ',')) {
    return
}

function Get-BuildArchive($url, $name, $hash) {
    & "$env:SystemRoot\System32\curl.exe" -fsSL --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 240 --retry 2 -o $name $url
    if ($LASTEXITCODE -or (Get-FileHash -LiteralPath $name).Hash -ne $hash) {
        throw "Could not verify $name"
    }
}

$git = (Get-Item -LiteralPath (git --exec-path)).Parent.Parent.Parent.FullName
$shell = Join-Path $git 'usr\bin\bash.exe'
$sevenZip = Join-Path $PSScriptRoot 'packaging\node_modules\7zip-bin\win\x64\7za.exe'
$work = Join-Path $target ("media-build-" + [guid]::NewGuid().ToString('N'))
$oldPath = $env:PATH
New-Item -ItemType Directory -Path $work | Out-Null
Push-Location -LiteralPath $work
try {
    Get-BuildArchive 'https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz' 'source.tar.xz' '1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433'
    Get-BuildArchive 'https://repo.msys2.org/msys/x86_64/make-4.4.1-3-x86_64.pkg.tar.zst' 'make.tar.zst' 'af0bdba17f06fe037f0194069adaa31a8fe45f1a11381501896aea1fae37bd5d'
    Get-BuildArchive 'https://github.com/skeeto/w64devkit/releases/download/v2.12.1/w64devkit-x64-2.12.1.7z.exe' 'toolkit.7z.exe' '4b83a2d99084cd47a63d7845cfcf6cb21423a2b941ef59f7b17d152d82e3333a'
    & "$env:SystemRoot\System32\tar.exe" -xf source.tar.xz
    if ($LASTEXITCODE) { throw 'Failed to extract FFmpeg.' }
    & "$env:SystemRoot\System32\tar.exe" -xf make.tar.zst usr/bin/make.exe
    if ($LASTEXITCODE) { throw 'Failed to extract Make.' }
    & $sevenZip x -y toolkit.7z.exe | Out-Null
    if ($LASTEXITCODE) { throw 'Failed to extract the media toolchain.' }
    $env:PATH = "$work\usr\bin;$git\usr\bin;$work\w64devkit\bin;$oldPath"
    Set-Location -LiteralPath (Join-Path $work 'ffmpeg-9.1')
    $options = @(
        '--disable-everything --disable-autodetect --disable-network --disable-debug --disable-doc'
        '--disable-asm --disable-avdevice --disable-ffplay --enable-small'
        '--enable-ffmpeg --enable-ffprobe --enable-protocol=file,pipe'
        '--enable-demuxer=matroska,mov,avi,mpegts,mpegps,flv,ogg,asf'
        '--enable-muxer=matroska,mp4,webm,avi,mpegts'
        '--enable-parser=aac,aac_latm,ac3,av1,dca,flac,h264,hevc,mpegaudio,mpeg4video,mpegvideo,opus,vorbis,vp8,vp9'
        '--enable-bsf=aac_adtstoasc,extract_extradata,h264_mp4toannexb,hevc_mp4toannexb'
        '--extra-ldflags=-static --extra-cflags=-Os --target-os=mingw32 --arch=x86_64 --enable-cross-compile'
    ) -join ' '
    & $shell --noprofile --norc -c "sh ./configure $options && make -j8 ffmpeg.exe ffprobe.exe"
    if ($LASTEXITCODE) { throw 'FFmpeg build failed.' }
    New-Item -ItemType Directory -Path $out -Force | Out-Null
    foreach ($file in $files) { Copy-Item -LiteralPath $file -Destination $out -Force }
    Get-MediaStamp | Set-Content -LiteralPath $manifest -Encoding ascii
} finally {
    $env:PATH = $oldPath
    Pop-Location
    $dir = Get-Item -LiteralPath $work
    if ($dir.Parent.FullName -eq (Get-Item -LiteralPath $target).FullName -and
        $dir.Name -match '^media-build-[a-f0-9]{32}$' -and !$dir.LinkType) {
        Remove-Item -LiteralPath $dir.FullName -Recurse -Force
    }
}
