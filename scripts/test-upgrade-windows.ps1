# Tests a new Orbit Setup over the last public release, as somebody who has Orbit gets it: a silent
# update while it runs, with the settings kept, then uninstall, reinstall, and the portable copy.
#
# It installs Orbit for the account it runs in and uses the real data folder, so it's for a test PC
# or GitHub's machines. It refuses to run if Orbit has ever been used there.
#
#   pwsh scripts/test-upgrade-windows.ps1 dist\Orbit-1.10.2-Setup.exe dist\Orbit-1.10.2-Portable.exe

param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Portable)

$ErrorActionPreference = 'Stop'
$Setup = (Resolve-Path $Setup).Path
$Portable = (Resolve-Path $Portable).Path
$version = (Get-Item $Setup).VersionInfo.ProductVersion
$data = Join-Path $env:LOCALAPPDATA 'Orbit'
$folder = Join-Path $env:LOCALAPPDATA 'Programs\Orbit'
$exe = Join-Path $folder 'orbit.exe'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{2124CE11-6877-42C6-B33E-D4C37E050DE4}'
$work = Join-Path ([IO.Path]::GetTempPath()) "orbit-upgrade-test-$PID"
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
$script:fails = 0
if ((Test-Path $data) -or (Test-Path $folder) -or (Test-Path $key)) { throw 'Orbit has been used in this account, so the test stops here.' }

function Check([string]$what, [bool]$ok) {
    if ($ok) { "  ok   $what" } else { "  FAIL $what"; $script:fails++ }
}
# Never waits for ever: Setup may leave Orbit running.
function Run([string]$program, [string[]]$arguments) {
    $process = Start-Process $program -ArgumentList $arguments -PassThru
    $null = $process.Handle
    if (-not $process.WaitForExit(120000)) { $process.Kill(); throw "$(Split-Path -Leaf $program) $arguments didn't finish." }
    $process.ExitCode
}
function Until([scriptblock]$true_) {
    foreach ($i in 1..60) { if (& $true_) { return $true }; Start-Sleep -Milliseconds 500 }
    $false
}
function Running([string]$path) { @(Get-Process | Where-Object { $_.Path -eq $path }) }
function Installed { if (Test-Path $exe) { (Get-Item $exe).VersionInfo.ProductVersion } }
function Rows { (Get-Content (Join-Path $data 'settings.json') -Raw | ConvertFrom-Json).launcher.max_visible_rows }

try {
    New-Item -ItemType Directory $work | Out-Null
    $latest = (Invoke-WebRequest 'https://github.com/Beroris/orbit/releases/latest' -Method Head).BaseResponse.RequestMessage.RequestUri.Segments[-1]
    $last = $latest.TrimStart('v')
    $old = Join-Path $work "Orbit-$last-Setup.exe"
    Invoke-WebRequest "https://github.com/Beroris/orbit/releases/download/$latest/Orbit-$last-Setup.exe" -OutFile $old

    "1. Orbit $last, with settings, running"
    New-Item -ItemType Directory $data | Out-Null
    Set-Content (Join-Path $data 'settings.json') '{"onboarded":true,"launcher":{"max_visible_rows":5}}'
    Check 'installed' ((Run $old $quiet) -eq 0 -and (Installed) -eq $last)
    Start-Process $exe -WorkingDirectory $folder
    Start-Sleep 5
    Check 'running' ((Running $exe).Count -ge 1)

    "2. Silent update to $version"
    $before = @(Running $exe).Id
    Check 'exit code 0' ((Run $Setup $quiet) -eq 0)
    Check 'the new version is installed' ((Installed) -eq $version)
    Check 'Settings -> Apps says so' ((Get-ItemProperty $key).DisplayVersion -eq $version)
    Check 'started again by Setup' (Until { @(Running $exe | Where-Object { $_.Id -notin $before }).Count -ge 1 })
    Start-Sleep 5
    Check 'still running' ((Running $exe).Count -ge 1)
    Check 'settings kept' ((Rows) -eq 5)

    '3. Silent uninstall'
    Check 'exit code 0' ((Run $exe @('--uninstall', '--silent')) -eq 0)
    Check 'program gone' (Until { -not (Test-Path $exe) })
    Check 'gone from Settings -> Apps' (-not (Test-Path $key))
    Check 'settings kept' ((Rows) -eq 5)

    '4. Reinstall'
    Check 'installed again' ((Run $Setup $quiet) -eq 0 -and (Installed) -eq $version)
    Check 'uninstalled again' ((Run $exe @('--uninstall', '--silent')) -eq 0 -and (Until { -not (Test-Path $exe) }))

    '5. Portable, from an empty folder'
    $alone = Join-Path $work 'portable'
    New-Item -ItemType Directory $alone | Out-Null
    $copy = Join-Path $alone (Split-Path -Leaf $Portable)
    Copy-Item $Portable $copy
    Start-Process $copy
    Start-Sleep 6
    Check 'running' ((Running $copy).Count -ge 1)
    Check 'keeps its settings beside itself' (Test-Path (Join-Path $alone 'Orbit settings'))
    Check 'closes when asked' ((Run $copy @('--quit')) -eq 0 -and (Until { (Running $copy).Count -eq 0 }))
    Check 'no crash was noted' (-not (Test-Path (Join-Path $data 'crash.log')) -and -not (Test-Path (Join-Path $alone 'Orbit settings\crash.log')))
} finally {
    Get-Process | Where-Object { $_.Path -and ($_.Path -eq $exe -or $_.Path.StartsWith($work, 'OrdinalIgnoreCase')) } | Stop-Process -Force
    Start-Sleep 1
    Remove-Item $work, $data -Recurse -Force -ErrorAction SilentlyContinue
}
"$script:fails failed"
if ($script:fails) { exit 1 }
