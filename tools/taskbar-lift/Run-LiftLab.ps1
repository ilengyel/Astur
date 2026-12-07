# Locates the taskbar click targets with UIA (they move between runs), then
# runs lift-lab with them. Builds lift-lab first. See README.md.
#
#   .\Run-LiftLab.ps1 -Mode none -Drive StartButton,EmptyTaskbar -AppWin 400,400
#   .\Run-LiftLab.ps1 -Mode none -Seconds 120  # passive: you click
param(
    [ValidateSet('none', 'esc', 'self', 'tray-self', 'wint', 'late-esc', 'tray-esc', 'click-self')]
    [string]$Mode = 'none',
    [ValidateSet('StartButton', 'EmptyTaskbar', 'AppButton', 'Esc', 'EscOnTaskbar', 'GroupPreview', 'RightClick', 'TrayOverflow', 'Clock')]
    [string[]]$Drive = @(),
    [int]$Repeat = 1,
    [int]$SampleMs = 5000,
    [int]$PopupMs = 3000,
    [int]$Seconds = 60,
    [int]$FixDelayMs = 150,
    [int]$LingerMs = 0,
    # Physical (PMv2) point inside an ordinary app window on the primary monitor.
    [int[]]$AppWin,
    # Re-assert the strip the moment the lift drops (not just every 250 ms).
    [switch]$Fast
)
$ErrorActionPreference = 'Stop'
if ($Drive -and $AppWin.Count -ne 2) {
    throw 'Driven runs need -AppWin x,y inside an ordinary app window. The lab clicks that point to reset the taskbar.'
}
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$targetDir = Join-Path $root 'target\lift-lab'
Push-Location (Join-Path $PSScriptRoot 'lift-lab')
try {
    cargo +stable-x86_64-pc-windows-gnu build -q --locked --release --target x86_64-pc-windows-gnu --target-dir $targetDir
    if ($LASTEXITCODE) { throw 'lift-lab build failed' }
} finally { Pop-Location }
$exe = Join-Path $targetDir 'x86_64-pc-windows-gnu\release\lift-lab.exe'
$lab = @('--mode', $Mode, '--sample-ms', $SampleMs, '--seconds', $Seconds,
    '--fix-delay-ms', $FixDelayMs, '--linger-ms', $LingerMs, '--repeat', $Repeat, '--popup-ms', $PopupMs)
if ($Drive) {
    $appPoint = $AppWin -join ','
    # A lifted taskbar hides its UIA tree. Only driven runs click to reset it.
    & $exe --reset --seconds 0 --appwin $appPoint
    if ($LASTEXITCODE) { throw 'lift-lab could not reset the taskbar' }
    $required = @('Start')
    if ($Drive -contains 'EmptyTaskbar' -or $Drive -contains 'RightClick') { $required += 'Empty' }
    if ($Drive -contains 'AppButton') { $required += 'App' }
    if ($Drive -contains 'GroupPreview') { $required += 'Group' }
    if ($Drive -contains 'TrayOverflow') { $required += 'Overflow' }
    if ($Drive -contains 'Clock') { $required += 'Clock' }
    foreach ($attempt in 1..5) {
        $t = & (Join-Path $PSScriptRoot 'Test-StartLift.ps1') -LocateOnly 6>$null
        $missing = @($required | Where-Object { $null -eq $t.$_ })
        if (-not $missing) { break }
        Start-Sleep -Seconds 1
    }
    if ($missing) { throw "Could not locate taskbar targets: $($missing -join ', ')" }
    foreach ($key in $required) { $lab += @("--$($key.ToLowerInvariant())", ($t.$key -join ',')) }
    $lab += @('--drive', ($Drive -join ','), '--appwin', $appPoint)
}
if ($Fast) { $lab += '--fast' }
Write-Host "lift-lab $($lab -join ' ')"
& $exe @lab
if ($LASTEXITCODE) { throw "lift-lab exited with code $LASTEXITCODE" }
