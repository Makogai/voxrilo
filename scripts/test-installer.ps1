# Installs, updates and removes Voxrilo with dist/Voxrilo-Setup.exe. It changes
# the account it runs in, so it only runs on a build computer.
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'This would replace the Voxrilo installed here.' }
Add-Type -Namespace Win -Name Api -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string kind, string title);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
'@
$folder = "$env:LOCALAPPDATA\Programs\Voxrilo"
$program = "$folder\voxrilo.exe"
$entry = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Voxrilo.lnk"
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Voxrilo'

function Wait-Until($what, [scriptblock]$check) {
    for ($i = 0; $i -lt 150; $i++) {
        if (& $check) { return }
        Start-Sleep -Milliseconds 200
    }
    throw "Not within 30 seconds: $what"
}
function Get-Running { @(Get-Process voxrilo -ErrorAction SilentlyContinue | Where-Object Path -eq $program) }
function Install-Voxrilo {
    $setup = Start-Process dist\Voxrilo-Setup.exe -PassThru -Wait:$false
    if (-not $setup.WaitForExit(60000)) { throw 'The installer did not finish' }
    if ($setup.ExitCode -ne 0) { throw "The installer ended with $($setup.ExitCode)" }
    Wait-Until 'its window' { [Win.Api]::FindWindowW('VoxriloPanel', [NullString]::Value) -ne 0 }
    if ((Get-Running).Count -ne 1) { throw 'Not exactly one copy runs' }
}

Install-Voxrilo
$first = (Get-Running)[0].Id
foreach ($file in $program, "$folder\THIRD-PARTY-NOTICES.txt", $entry) {
    if (-not (Test-Path $file)) { throw "Missing: $file" }
}
$version = (Get-ItemProperty $key).DisplayVersion
if (-not (Select-String -Quiet -SimpleMatch "version = `"$version`"" Cargo.toml)) { throw "Wrong version $version" }
"Installed $version"

Install-Voxrilo
if ((Get-Running)[0].Id -eq $first) { throw 'The old copy still runs' }
'Updated while running'

Start-Process $program --uninstall
Wait-Until 'the question' { [Win.Api]::FindWindowW('#32770', 'Voxrilo') -ne 0 }
# 7 is the answer No: keep settings and models.
[void][Win.Api]::PostMessageW([Win.Api]::FindWindowW('#32770', 'Voxrilo'), 0x111, 7, 0)
Wait-Until 'everything removed' { -not ((Test-Path $folder) -or (Test-Path $entry) -or (Test-Path $key)) }
if ((Get-Running).Count) { throw 'It still runs' }
'Removed'
