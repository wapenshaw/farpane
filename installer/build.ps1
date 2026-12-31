# Builds Farpane, its installer and a zip that runs without one into target\installer.
#
#   installer\build.ps1                          unsigned, to try it out
#   installer\build.ps1 -Certificate <thumbprint>  signed, to give to others
#
# It needs Inno Setup 7, and the FFmpeg that `installer\windows\ffmpeg.sh` builds in
# Docker, into target\windows-ffmpeg. The command is at its top. Beside the installer
# it writes Farpane-<version>-ffmpeg-source.zip, the source of those DLLs, which goes
# wherever the installer or the other zip goes.
#
# Updates inside the app. The program asks a feed for newer versions only if this was
# set as it was built, and otherwise only opens the release page:
#
#   $env:FARPANE_UPDATE_FEED  the address of the feed, https://...
#
#   installer\build.ps1 -DownloadFrom <https://.../>
#
# also writes target\installer\feed-windows-x86_64.json: the feed for this version,
# where the installer is at <DownloadFrom>/<its name>, with its size and SHA-256. Fill
# in "notes", add the other system's entry from its own file, and put it at
# FARPANE_UPDATE_FEED. Nothing is uploaded. Farpane takes the
# feed only once `release.ps1` has signed what it offers.
#
# The workflow "Release" does it in two steps, and signs in to the certificate between them.
# So no crate's build script runs while files can be signed:
#
#   installer\build.ps1 -Compile    only compiles farpane.exe
#   installer\build.ps1 -Compiled   takes the one that is there, and does the rest
param(
    # Of a code signing certificate in the user's store.
    [string]$Certificate,
    [string]$TimeServer = "http://timestamp.digicert.com",
    # Holds FFmpeg's DLLs and their licenses, with their source in a folder `source`
    # beside it, as `installer\windows\ffmpeg.sh` writes them.
    [string]$Ffmpeg,
    # Inno Setup's compiler.
    [string]$Compiler,
    # Another version than Farpane's, to try an upgrade.
    [string]$Version,
    # Makes "Farpane Test", which installs beside a real Farpane.
    [switch]$Test,
    # The address of the folder that the installer will be downloaded from.
    [string]$DownloadFrom,
    [switch]$Compile,
    [switch]$Compiled
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot
$dlls = "avcodec-63.dll", "avutil-61.dll", "swresample-7.dll"

function Find-One([string]$what, [string[]]$places) {
    $found = $places | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if (!$found) { throw "$what was not found. Looked in: $($places -join ', ')" }
    $found
}

if (!$Ffmpeg) { $Ffmpeg = "$root\target\windows-ffmpeg\ffmpeg" }
if (!(Test-Path "$Ffmpeg\avcodec-63.dll")) {
    throw "FFmpeg was not found in $Ffmpeg. installer\windows\ffmpeg.sh builds it; the command is at its top."
}
$Ffmpeg = (Resolve-Path $Ffmpeg).Path
$source = Join-Path (Split-Path $Ffmpeg) "source"
$Compiler = Find-One "Inno Setup" @(
    $Compiler
    "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe"
    "$env:ProgramFiles\Inno Setup 7\ISCC.exe"
)
if ($DownloadFrom -and !$env:FARPANE_UPDATE_FEED) {
    throw "Set FARPANE_UPDATE_FEED, or the build does not update itself."
}
if ($Certificate) {
    $kits = "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\signtool.exe"
    $signtool = Get-Item $kits | Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
    if (!$signtool) { throw "signtool was not found. It comes with the Windows SDK." }
    $sign = "sign", "/sha1", $Certificate, "/fd", "sha256", "/tr", $TimeServer, "/td", "sha256"
}

# The source that goes out has to be that of these DLLs. SOURCES.txt lists the sum of
# each of them and of each archive.
if (!(Test-Path "$source\SOURCES.txt")) { throw "FFmpeg's source was not found in $source." }
$listed = @{}
foreach ($line in Get-Content "$source\SOURCES.txt") {
    if ($line -match "^([0-9a-f]{64})  (\S+)$") { $listed[$Matches[2]] = $Matches[1] }
}
$summed = @($dlls | ForEach-Object { "$Ffmpeg\$_" })
$summed += @($listed.Keys | Where-Object { $_ -notin $dlls } | ForEach-Object { "$source\$_" })
foreach ($file in $summed) {
    $sum = (Get-FileHash $file -Algorithm SHA256).Hash
    if ($listed[(Split-Path $file -Leaf)] -ne $sum) { throw "$file is not the one that SOURCES.txt lists." }
}
# And it has to be of the scripts as they are now.
foreach ($pair in @("ffmpeg.sh", "windows\ffmpeg.sh"), @("linux-ffmpeg.sh", "linux\ffmpeg.sh")) {
    $then = (Get-Content -Raw "$source\$($pair[0])") -replace "`r"
    $now = (Get-Content -Raw "$PSScriptRoot\$($pair[1])") -replace "`r"
    if ($then -cne $now) { throw "FFmpeg was built by another installer\$($pair[1]). Build it again." }
}

# Only FFmpeg's LGPL build may go with Farpane as it is.
foreach ($dll in $dlls) {
    $text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes("$Ffmpeg\$dll"))
    if ($text -match "--enable-(gpl|nonfree)") { throw "$dll is not FFmpeg's LGPL build." }
}

Push-Location $root
$before = $env:FARPANE_COMMIT
try {
    # For the log and the diagnostics file. A build of changes that are in no commit says so.
    $env:FARPANE_COMMIT = git describe --always --abbrev=7 --exclude=* --dirty=+changes
    if (!$Compiled) { cargo build --release --locked --package farpane }
    if ($Compile) { return }
    $target = (cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json).target_directory
    $built = (Get-Item "$target\release\farpane.exe").VersionInfo.ProductVersion
    if (!$Version) { $Version = $built }
    # A program that is older than the feed says would be offered the same update for ever.
    if ($DownloadFrom -and $Version -ne $built) {
        throw "The program is version $built. A feed cannot offer it as $Version."
    }
}
finally {
    # A later build by hand in this window would name this commit.
    $env:FARPANE_COMMIT = $before
    Pop-Location
}

$output = "$target\installer"
$files = "$output\files"
if (Test-Path $files) { Remove-Item -Recurse -Force $files }
New-Item -ItemType Directory -Force "$files\ffmpeg" | Out-Null
Copy-Item "$target\release\farpane.exe", "$root\THIRD_PARTY_NOTICES.md" $files
Copy-Item "$root\LICENSE" "$files\LICENSE.txt"
# The DLLs, how they were configured, and the licenses of what is in them. The GCC
# Runtime Library Exception, which is in one of those, adds to the GPL.
Copy-Item "$Ffmpeg\*", "$PSScriptRoot\GPL-3.0.txt" "$files\ffmpeg"
$sourceZip = "$output\Farpane-$Version-ffmpeg-source.zip"
Compress-Archive -Path "$source\*" -DestinationPath $sourceZip -Force

# The notices of the renderer and the font, and every Rust crate that is linked in.
$licenses = "$files\licenses"
New-Item -ItemType Directory -Force $licenses | Out-Null
Copy-Item "$root\vendor\gpui_renderer_d3d11\LICENSE-APACHE" "$licenses\GPUI-renderer-LICENSE-APACHE.txt"
Copy-Item "$root\crates\farpane\fonts\OFL.txt" "$licenses\Geist-OFL.txt"
& "$PSScriptRoot\licenses.ps1" -Output "$licenses\CRATES.txt"

$options = "/Qp", "/DVersion=$Version", "/DFiles=$files", "/DOutput=$output"
if ($Test) { $options += "/DTest" }
if ($Certificate) {
    & $signtool $sign "$files\farpane.exe"
    # Inno puts the file's name for $f and a quote for $q.
    $options += "/DSign", "/Sfarpane=`$q$signtool`$q $($sign -join ' ') `$f"
}
& $Compiler $options "$PSScriptRoot\farpane.iss"
$name = if ($Test) { "Farpane-Test" } else { "Farpane" }
$made = Get-Item "$output\$name-$Version-x64.exe"
if (!$Certificate) { Write-Warning "It is not signed, so Windows will warn whoever opens it." }
else {
    foreach ($file in $made.FullName, "$files\farpane.exe") {
        $signature = Get-AuthenticodeSignature $file
        if ($signature.Status -ne "Valid") { throw "$file is not signed well: $($signature.StatusMessage)" }
        if ($signature.SignerCertificate.Thumbprint -ne $Certificate) { throw "$file has another signature." }
        # Without a time stamp the signature ends with the certificate.
        if (!$signature.TimeStamperCertificate) { throw "$file has no time stamp." }
    }
    "Signed by $($signature.SignerCertificate.Subject)"
}

# The same files to unpack anywhere. With portable.txt such a copy keeps its files in a
# folder `data` beside the program. The folder in the zip has no version in its name, so
# that a newer one goes over an older one and finds them.
$folder = "$output\$name"
if (Test-Path $folder) { Remove-Item -Recurse -Force $folder }
Copy-Item -Recurse $files $folder
Copy-Item "$PSScriptRoot\portable.txt" $folder
if ($Test) { Copy-Item "$PSScriptRoot\test-edition.txt" $folder }
$portable = "$output\$name-$Version-x64-portable.zip"
Compress-Archive -Path $folder -DestinationPath $portable -Force
Remove-Item -Recurse -Force $folder

# The size and the sum are of the file as it is downloaded, so after any code signing.
if ($DownloadFrom) {
    $feed = [ordered]@{
        version = $Version
        date    = Get-Date -Format "yyyy-MM-dd"
        notes   = @()
        files   = @{
            "windows-x86_64" = [ordered]@{
                url    = "$($DownloadFrom.TrimEnd('/'))/$($made.Name)"
                size   = $made.Length
                sha256 = (Get-FileHash $made.FullName -Algorithm SHA256).Hash.ToLower()
            }
        }
    }
    $feed | ConvertTo-Json -Depth 4 | Set-Content "$output\feed-windows-x86_64.json"
    "$output\feed-windows-x86_64.json"
}
"$($made.FullName)  $([math]::Round($made.Length / 1MB)) MB"
"$portable  $([math]::Round((Get-Item $portable).Length / 1MB)) MB"
"$sourceZip  $([math]::Round((Get-Item $sourceZip).Length / 1MB)) MB"
