# Build the pinned client without the web UI or a background UDP receiver.
$ErrorActionPreference = 'Stop'
$archive = Join-Path $PSScriptRoot 'target/rqbit-src.tar.gz'
$sha = '5BF15132FA6F7395EA94C7428D53070AAF72F2ADB9B5387C27ECD496830ABFB3'
if (!(Test-Path -LiteralPath $archive) -or (Get-FileHash $archive).Hash -ne $sha) {
    curl.exe --fail --location --output $archive 'https://codeload.github.com/ikatson/rqbit/tar.gz/refs/tags/v9.1.0'
    if ($LASTEXITCODE -or (Get-FileHash $archive).Hash -ne $sha) { throw 'rqbit source verification failed.' }
}
$root = Join-Path $PSScriptRoot 'target/rqbit-9.1.0'
# Skip documentation symlinks, which require special permissions on Windows.
tar.exe -xf $archive -C "$PSScriptRoot/target" --exclude=AGENTS.md --exclude=GEMINI.md --exclude=README.md --exclude=crates/rqbit/LICENSE
if ($LASTEXITCODE) { throw 'Could not extract rqbit.' }
# Apply the outbound tracker change and select native Windows TLS.
git -C $root apply --no-index --whitespace=nowarn "$PSScriptRoot/rqbit-outbound.patch"
if ($LASTEXITCODE -or !(Select-String -LiteralPath "$root/crates/tracker_comms/src/tracker_comms_udp.rs" -SimpleMatch 'include!("nen_client.rs")')) {
    throw 'Could not apply the outbound tracker patch.'
}
Copy-Item -LiteralPath "$PSScriptRoot/tracker-client.rs" -Destination "$root/crates/tracker_comms/src/nen_client.rs"
Copy-Item -LiteralPath "$PSScriptRoot/src/network/adapter.rs" -Destination "$root/crates/tracker_comms/src/nen_adapter.rs"
cargo build --manifest-path "$root/Cargo.toml" --locked --profile release-github --no-default-features --features default-tls -p rqbit --target-dir "$PSScriptRoot/target/engine"
if ($LASTEXITCODE) { throw 'Could not build the outbound rqbit client.' }
Copy-Item -LiteralPath "$PSScriptRoot/target/engine/release-github/rqbit.exe" -Destination "$PSScriptRoot/target/rqbit.exe"
