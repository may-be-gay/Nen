$ErrorActionPreference = "Stop"
$path = $env:NEN_UPDATE_INSTALLER
$commit = $env:NEN_UPDATE_COMMIT
$run = $env:NEN_UPDATE_RUN
$previous = $env:NEN_UPDATE_PREVIOUS_RUN
if ($commit -cnotmatch '^[0-9a-f]{40}$' -or $run -notmatch '^[1-9][0-9]{0,18}$' -or
    $previous -notmatch '^(0|[1-9][0-9]{0,18})$') {
    throw "Invalid release identity."
}
$file = Get-Item -LiteralPath $path
if ($file.Length -ne [long]$env:NEN_UPDATE_SIZE -or
    (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $env:NEN_UPDATE_DIGEST) {
    throw "Update checksum or size mismatch."
}
# The latest release has a fixed URL. Check the embedded stamp as well as
# the GitHub digest, including when GitHub is in the middle of replacing it.
$info = $file.VersionInfo
if ($info.ProductName -cne "Nen" -or
    $info.ProductVersion -cne "Build $($commit.Substring(0, 7))" -or
    $info.Comments -cne "Nen Rust $commit $run" -or
    [long]$run -le [long]$previous) {
    throw "Wrong desktop update."
}
