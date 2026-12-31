# Makes the package for the Microsoft Store, target\installer\Farpane-<version>-x64.msix, out
# of the files that `build.ps1` left in target\installer\files. So run that first. For a
# release, the workflow "Release" runs both.
#
#   installer\store.ps1
#   installer\store.ps1 -Try    a development build, as "Farpane Try"
#
# The package is not signed. The Store signs it, and until then Windows installs it from
# nowhere, so it does not belong on the release page.
#
# store\identity.json has the three values of Partner Center, under Product management,
# Product identity. The Store refuses a package with others. They are not secret.
#
# With `-Try` nothing is packed. The files are in target\installer\store, and Windows takes
# them from there while its Developer Mode is on. docs/BUILDING.md says how to try them and
# how to take them away again. Such a program ends at once if it does not find that it is in
# a package, so it never gets at the Macs of a real Farpane.
#
# It needs the Windows SDK.
param([switch]$Try)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot

$meta = cargo metadata --manifest-path "$root\Cargo.toml" --format-version 1 --no-deps --locked | ConvertFrom-Json
$version = ($meta.packages | Where-Object name -eq "farpane").version
$output = "$($meta.target_directory)\installer"
$files = "$output\files"
if (!(Test-Path "$files\farpane.exe")) { throw "There is nothing in $files. Run installer\build.ps1 first." }

if ($Try) {
    $identity = @{ name = "Farpane.Try"; publisher = "CN=Farpane Try"; publisherDisplayName = "Farpane Try" }
    $title = "Farpane Try"
    $program = "$($meta.target_directory)\debug\farpane.exe"
}
else {
    $identity = Get-Content -Raw "$PSScriptRoot\store\identity.json" | ConvertFrom-Json
    $title = "Farpane"
    $program = "$files\farpane.exe"
}
$built = (Get-Item $program).VersionInfo.ProductVersion
if ($built -ne $version) { throw "$program is version $built, and Farpane is $version. Build it again." }
# An older one would use the folder and the passwords of an installed Farpane.
$bytes = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($program))
if (!$bytes.Contains("Farpane from the Store")) { throw "$program does not know the Store yet. Build it again." }

# The Store wants four numbers, and keeps the last one for itself.
$packaged = "$version.0"

$tools = Get-Item "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64" |
    Where-Object { (Test-Path "$_\makeappx.exe") -and (Test-Path "$_\makepri.exe") } |
    Sort-Object { [version]$_.Parent.Name } | Select-Object -Last 1
if (!$tools) { throw "makeappx and makepri were not found. They come with the Windows SDK." }

$folder = "$output\store"
if (Test-Path $folder) { Remove-Item -Recurse -Force $folder }
Copy-Item -Recurse $files $folder
Copy-Item $program "$folder\farpane.exe"

# The pictures, from those in the icon. Without "unplated" ones Windows puts the icon on a
# plate in the taskbar.
Add-Type -AssemblyName System.Drawing.Common
New-Item -ItemType Directory "$folder\Assets" | Out-Null
$icon = "$root\crates\farpane\icons\farpane.ico"
function Save-Picture([int]$size, [string[]]$names) {
    # The smallest one in the icon that is large enough.
    $from = 16, 20, 24, 32, 48, 64, 128, 256 | Where-Object { $_ -ge $size } | Select-Object -First 1
    # This class does not find the largest one, which is beside the README too.
    $whole = if ($from -eq 256) { [Drawing.Bitmap]::new("$root\docs\images\icon.png") }
    else { [Drawing.Icon]::new($icon, $from, $from).ToBitmap() }
    if ($whole.Width -ne $from) { throw "The icon has no picture of $from pixels." }
    $picture = [Drawing.Bitmap]::new($size, $size)
    $draw = [Drawing.Graphics]::FromImage($picture)
    $draw.InterpolationMode = "HighQualityBicubic"
    $draw.PixelOffsetMode = "HighQuality"
    $draw.DrawImage($whole, 0, 0, $size, $size)
    foreach ($name in $names) { $picture.Save("$folder\Assets\$name.png", [Drawing.Imaging.ImageFormat]::Png) }
    $draw, $picture, $whole | ForEach-Object { $_.Dispose() }
}
Save-Picture 50 "StoreLogo.scale-100"
Save-Picture 100 "StoreLogo.scale-200"
Save-Picture 150 "Square150x150Logo.scale-100"
Save-Picture 225 "Square150x150Logo.scale-150"
Save-Picture 44 "Square44x44Logo.scale-100"
Save-Picture 88 "Square44x44Logo.scale-200"
foreach ($size in 16, 20, 24, 32, 48, 64, 256) {
    $name = "Square44x44Logo.targetsize-$size"
    Save-Picture $size $name, "${name}_altform-unplated", "${name}_altform-lightunplated"
}

$text = Get-Content -Raw "$PSScriptRoot\store\AppxManifest.xml"
$values = @{
    NAME = $identity.name; PUBLISHER = $identity.publisher; PUBLISHER_NAME = $identity.publisherDisplayName
    VERSION = $packaged; TITLE = $title
}
foreach ($value in $values.GetEnumerator()) {
    $text = $text.Replace("{{$($value.Key)}}", [Security.SecurityElement]::Escape($value.Value))
}
Set-Content "$folder\AppxManifest.xml" $text -NoNewline

# The list by which Windows picks a picture for a size and a look. It goes into this one
# package, and not into others for each size.
$config = "$output\store-pictures.xml"
& "$tools\makepri.exe" createconfig /cf $config /dq en-US /o | Out-Null
$list = [xml](Get-Content -Raw $config)
$packaging = $list.resources.SelectSingleNode("packaging")
if ($packaging) { $list.resources.RemoveChild($packaging) | Out-Null }
$list.Save($config)
& "$tools\makepri.exe" new /pr $folder /cf $config /mn "$folder\AppxManifest.xml" /of "$folder\resources.pri" /o | Out-Null
Remove-Item $config

if ($Try) {
    "$folder\AppxManifest.xml"
    return
}
$package = "$output\Farpane-$version-x64.msix"
& "$tools\makeappx.exe" pack /o /d $folder /p $package | Out-Null
"$package  $([math]::Round((Get-Item $package).Length / 1MB)) MB"
