# Checks that the files of a release belong together, as GitHub has them now, and stops with
# an error if they do not:
#
#   - every file is there, and no other
#   - SHA256SUMS has the sum of each
#   - the update feed has the version, and the address, size and sum of what it offers,
#     signed with the key that Farpane knows
#
#   installer\check-release.ps1 v1.0.1            only looks
#   installer\check-release.ps1 v1.0.1 -Publish   and publishes the draft if all is well
#
# The workflow "Release" publishes with it. The button on GitHub's page checks nothing, and
# installed copies refuse an update that does not fit the feed.
param(
    [Parameter(Mandatory)][string]$Tag,
    [switch]$Publish
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true

$repository = gh repo view --json "nameWithOwner,visibility" | ConvertFrom-Json
$release = gh release view $Tag --json "isDraft,url,assets" | ConvertFrom-Json
$version = $Tag -replace "^v"
$wrong = [Collections.Generic.List[string]]::new()
. "$PSScriptRoot/update-key.ps1"

$offered = @{
    "windows-x86_64" = "Farpane-$version-x64.exe"
    "linux-x86_64"   = "Farpane-$version-x86_64.AppImage"
}
$files = @($offered.Values) + "Farpane-$version-x64-portable.zip", "Farpane-$version-ffmpeg-source.zip",
"Farpane-$version-amd64.deb", "Farpane-$version-x86_64.rpm", "Farpane-$version-x86_64.flatpak"
# Only a public release has a feed that Farpane can ask.
$hasFeed = $repository.visibility -eq "PUBLIC"
$lists = @("SHA256SUMS") + @(if ($hasFeed) { "feed.json" })

$there = @{}
$release.assets | ForEach-Object { $there[$_.name] = $_ }
$files + $lists | Where-Object { !$there[$_] } | ForEach-Object { $wrong.Add("$_ is missing") }
$there.Keys | Where-Object { $_ -notin $files + $lists } | ForEach-Object { $wrong.Add("$_ does not belong there") }

$folder = New-Item -ItemType Directory (Join-Path ([IO.Path]::GetTempPath()) "farpane-$([guid]::NewGuid())")
try {
    # GitHub makes the sum of each file as it arrives. Without one, the file is read here.
    $sums = @{}
    foreach ($name in $files | Where-Object { $there[$_] }) {
        if ($there[$name].digest -match "^sha256:([0-9a-f]{64})$") { $sums[$name] = $Matches[1]; continue }
        gh release download $Tag --dir $folder --pattern $name
        $sums[$name] = (Get-FileHash "$folder/$name" -Algorithm SHA256).Hash.ToLower()
    }
    if ($there["SHA256SUMS"]) {
        gh release download $Tag --dir $folder --pattern "SHA256SUMS"
        $listed = @{}
        foreach ($line in Get-Content "$folder/SHA256SUMS") {
            if ($line -match "^([0-9a-f]{64})  (\S+)$") { $listed[$Matches[2]] = $Matches[1] }
            else { $wrong.Add("SHA256SUMS has a line that is no sum") }
        }
        $sums.Keys | Where-Object { $listed[$_] -ne $sums[$_] } |
            ForEach-Object { $wrong.Add("$_ is not the file that SHA256SUMS lists") }
        $listed.Keys | Where-Object { $_ -notin $files } |
            ForEach-Object { $wrong.Add("SHA256SUMS lists $_, which is no file of this release") }
    }
    if ($hasFeed -and $there["feed.json"]) {
        gh release download $Tag --dir $folder --pattern "feed.json"
        $feed = Get-Content -Raw "$folder/feed.json" | ConvertFrom-Json -AsHashtable
        if ($feed.version -ne $version) { $wrong.Add("the feed is for version $($feed.version)") }
        $feed.files.Keys | Where-Object { !$offered[$_] } | ForEach-Object { $wrong.Add("the feed offers $_") }
        foreach ($system in $offered.Keys) {
            $name = $offered[$system]
            $offer = $feed.files[$system]
            if (!$offer) { $wrong.Add("the feed has nothing for $system"); continue }
            $address = "https://github.com/$($repository.nameWithOwner)/releases/download/$Tag/$name"
            if ($offer.url -cne $address) { $wrong.Add("the feed has another address for $name") }
            if (!$there[$name]) { continue }
            if ($offer.size -ne $there[$name].size) { $wrong.Add("the feed has another size for $name") }
            if ($offer.sha256 -cne $sums[$name]) { $wrong.Add("the feed has another sum for $name") }
            if (!(Test-UpdateSignature $version $system $offer (Get-UpdateKey))) {
                $wrong.Add("the feed has no good signature for $name")
            }
        }
    }
}
finally { Remove-Item -Recurse -Force $folder }

if ($wrong) {
    throw "$Tag is not ready:`n  $($wrong -join "`n  ")`nRun the workflow `"Release`" for $Tag again."
}
"$Tag is complete: $($files.Count) files, and their sums$(if ($hasFeed) { " and the feed" }) are right."
if (!$Publish) { return }
if (!$release.isDraft) { "It is published already: $($release.url)"; return }
gh release edit $Tag --draft=false
"Published: $($release.url)"
