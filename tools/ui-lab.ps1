# Run in the source directory. Use a disposable stage, never the active VPN.
[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$Stage)
$ErrorActionPreference='Stop'
$Stage=(Resolve-Path -LiteralPath $Stage).Path
if (!(Test-Path -LiteralPath "$Stage\sing-box.exe") -or !(Test-Path -LiteralPath "$Stage\libcronet.dll")) {
    throw 'Put the verified sing-box.exe and libcronet.dll in the staging directory.'
}
if (!$env:LETO_TLS) { throw 'Set LETO_TLS to the test-tls.sh output directory.' }
$target=(cargo metadata --locked --format-version 1 --no-deps | ConvertFrom-Json).target_directory
if ($LASTEXITCODE) {exit $LASTEXITCODE}
cargo build --locked --example ui_smoke
if ($LASTEXITCODE) {exit $LASTEXITCODE}
$events = cargo test --locked --features ui-lab --bin leto --no-run --message-format=json
if ($LASTEXITCODE) {exit $LASTEXITCODE}
$test=($events | ForEach-Object {$_ | ConvertFrom-Json} | Where-Object {$_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'leto' -and $_.profile.test -and $_.executable} | Select-Object -Last 1).executable
if (!$test) { throw 'Missing test executable.' }
$exe=Join-Path $Stage "Leto-Tests-$PID.exe"
if (Test-Path -LiteralPath $exe) { throw "Stage file already exists: $exe" }
Copy-Item -LiteralPath $test -Destination $exe
try {
    & "$target\debug\examples\ui_smoke.exe" $exe --lab
    $code=$LASTEXITCODE
    if($code -eq 0){
        & "$target\debug\examples\ui_smoke.exe" $exe --lab --login
        $code=$LASTEXITCODE
    }
} finally {
    Remove-Item -LiteralPath $exe -Force
}
exit $code
