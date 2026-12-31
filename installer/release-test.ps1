# Tries `release.ps1` and `check-release.ps1` with small stand-ins for the files and for
# GitHub. It sends nothing, takes a few seconds, and stops with an error at the first thing
# that went another way.
#
#   pwsh -NoProfile -File installer/release-test.ps1
#
# The draft is a folder here. After it is complete, each of its files is replaced in turn,
# and every time the check has to refuse the release.
$ErrorActionPreference = "Stop"
# Names that the two scripts do not have, as a function sees the variables of its caller.
$global:TryRoot = Join-Path ([IO.Path]::GetTempPath()) "farpane-release-$([guid]::NewGuid())"
$global:TryDraft = "$TryRoot/draft"
$global:TryOut = $false
$built = "$TryRoot/built"
New-Item -ItemType Directory $TryDraft, $built | Out-Null
$address = "https://github.com/someone/farpane/releases/download/v1.0.0"
$offered = @{ "windows-x86_64" = "Farpane-1.0.0-x64.exe"; "linux-x86_64" = "Farpane-1.0.0-x86_64.AppImage" }
$names = @($offered.Values) + "Farpane-1.0.0-x64-portable.zip", "Farpane-1.0.0-ffmpeg-source.zip",
"Farpane-1.0.0-amd64.deb", "Farpane-1.0.0-x86_64.rpm", "Farpane-1.0.0-x86_64.flatpak"

function global:gh {
    $words = @($args | ForEach-Object { $_ })
    switch ("$($words[0]) $($words[1])") {
        "repo view" { '{"nameWithOwner":"someone/farpane","visibility":"PUBLIC"}' }
        "release view" {
            $assets = @(Get-ChildItem $TryDraft | ForEach-Object {
                    @{ name = $_.Name; size = $_.Length; digest = "sha256:$((Get-FileHash $_).Hash.ToLower())" }
                })
            @{ isDraft = !$global:TryOut; url = "the draft"; body = "* locked the Mac ([abc](https://x))"; assets = $assets } |
                ConvertTo-Json -Depth 4
        }
        "release download" { Copy-Item "$TryDraft/$($words[6])" $words[4] }
        "release upload" { $words | Where-Object { $_ -like "$TryRoot*" } | ForEach-Object { Copy-Item $_ $TryDraft -Force } }
        "release edit" { $global:TryOut = $true }
        default { throw "gh $words is not known here" }
    }
}

# --- keys that nothing else knows ---
. "$PSScriptRoot/update-key.ps1"
function New-Key {
    $pem = (& (Get-OpenSsl) genpkey -algorithm ed25519) -join "`n"
    $file = "$TryRoot/pair"
    $pem | Set-Content $file
    & (Get-OpenSsl) pkey -in $file -pubout -outform DER -out "$file.public"
    $bytes = [IO.File]::ReadAllBytes("$file.public")
    @{ private = $pem; public = [Convert]::ToHexString($bytes[-32..-1]).ToLower() }
}
$key, $anotherKey = (New-Key), (New-Key)
$before = $env:FARPANE_UPDATE_KEY
$global:TryUpdateKey = $key.public
$env:FARPANE_UPDATE_KEY = $key.private

# --- what the workflow builds ---
function Set-Feed([string]$system, [hashtable]$other = @{}, [string]$version = "1.0.0") {
    $file = "$built/$($offered[$system])"
    $offer = @{ url = "$address/$($offered[$system])"; size = (Get-Item $file).Length; sha256 = (Get-FileHash $file).Hash.ToLower() }
    $other.Keys | ForEach-Object { $offer[$_] = $other[$_] }
    @{ version = $version; date = "2027-01-10"; notes = @(); files = @{ $system = $offer } } |
        ConvertTo-Json -Depth 4 | Set-Content "$built/feed-$system.json"
}
function Add-Files([string]$text = "one") {
    Get-ChildItem $built | Remove-Item
    $names | ForEach-Object { "$_ $text" | Set-Content "$built/$_" }
    $offered.Keys | ForEach-Object { Set-Feed $_ }
}

# --- the tries ---
function Test-Stops([string]$what, [string]$says, [scriptblock]$try) {
    try { & $try *>&1 | Out-Null }
    catch {
        if ("$_" -notlike "*$says*") { throw "${what}: it stopped, but said: $_" }
        "  refused: $what"
        return
    }
    throw "${what}: nothing stopped it."
}
$finish = { & "$PSScriptRoot/release.ps1" v1.0.0 -Folder $built }
$check = { & "$PSScriptRoot/check-release.ps1" v1.0.0 }
$publish = { & "$PSScriptRoot/check-release.ps1" v1.0.0 -Publish }

try {
    "release.ps1, with files that do not fit"
    foreach ($system in $offered.Keys) {
        foreach ($case in @(
                @("sum", @{ sha256 = "0" * 64 }),
                @("size", @{ size = 1 }),
                @("address", @{ url = "https://example.test/$($offered[$system])" }))) {
            Add-Files; Set-Feed $system $case[1]
            Test-Stops "another $($case[0]) in the feed for $system" "is not of the file that is here" $finish
        }
        Add-Files; Set-Feed $system @{} "0.0.9"
        Test-Stops "another version in the feed for $system" "are version 0.0.9" $finish
        Add-Files; Remove-Item "$built/feed-$system.json"
        Test-Stops "no feed for $system" "There is no" $finish
        Add-Files; "another" | Set-Content "$built/$($offered[$system])"
        Test-Stops "another $($offered[$system])" "is not of the file that is here" $finish
    }
    foreach ($case in @(@("another key", $anotherKey.private, "is not the key that Farpane knows"), @("no key", $null, "is not set"))) {
        Add-Files; $env:FARPANE_UPDATE_KEY = $case[1]
        Test-Stops "$($case[0]) to sign with" $case[2] $finish
    }
    $env:FARPANE_UPDATE_KEY = $key.private
    if (Get-ChildItem $TryDraft) { throw "Something was sent, although it stopped." }

    "a release that is complete"
    Add-Files; & $finish *>&1 | Out-Null
    & $check
    if ((Get-ChildItem $TryDraft).Count -ne 9) { throw "The draft has other files: $((Get-ChildItem $TryDraft).Name)" }
    $feed = Get-Content -Raw "$TryDraft/feed.json" | ConvertFrom-Json
    if ("$($feed.notes)" -ne "locked the Mac") { throw "The feed has other notes: $($feed.notes)" }

    "check-release.ps1, after one file was replaced, removed or added"
    Copy-Item -Recurse $TryDraft "$TryRoot/good"
    foreach ($file in Get-ChildItem "$TryRoot/good") {
        $says = switch ($file.Name) { "feed.json" { "the feed" } "SHA256SUMS" { "SHA256SUMS" } default { "is not the file that SHA256SUMS lists" } }
        if ($file.Name -eq "feed.json") { (Get-Content -Raw $file) -replace '"size": \d+', '"size": 1' | Set-Content "$TryDraft/feed.json" }
        else { "another" | Set-Content "$TryDraft/$($file.Name)" }
        Test-Stops "another $($file.Name)" $says $publish
        Remove-Item "$TryDraft/$($file.Name)"
        Test-Stops "no $($file.Name)" "$($file.Name) is missing" $publish
        Copy-Item $file $TryDraft
    }
    $good = Get-Content -Raw "$TryRoot/good/feed.json"
    $ofWindows, $ofLinux = ($good | ConvertFrom-Json).files | ForEach-Object { $_."windows-x86_64".signature, $_."linux-x86_64".signature }
    foreach ($case in @(
            @("no signature", ($good -replace '"signature"', '"before"')),
            @("a changed signature", ($good -replace $ofWindows, ("0" * 128))),
            @("the signature of the other system", ($good -replace $ofWindows, $ofLinux)))) {
        $case[1] | Set-Content "$TryDraft/feed.json"
        Test-Stops "a feed with $($case[0])" "no good signature" $publish
    }
    $good | Set-Content "$TryDraft/feed.json"
    if ($env:TRY_KEEP) { Copy-Item -Recurse $TryDraft $env:TRY_KEEP; $key.public | Set-Content "$env:TRY_KEEP/key" }
    "more" | Set-Content "$TryDraft/Farpane-Test-1.0.0-x64.exe"
    Test-Stops "a file too many" "does not belong there" $publish
    Remove-Item "$TryDraft/Farpane-Test-1.0.0-x64.exe"
    if ($global:TryOut) { throw "It was published although it was refused." }

    "all files built again, for a draft that was complete"
    Add-Files "two"; & $finish *>&1 | Out-Null
    & $publish
    if (!$global:TryOut) { throw "It was not published." }
    Add-Files
    Test-Stops "a release that is out" "is published already" $finish
    "All went as it should."
}
finally {
    # In a shell that stays open, a real release would use it.
    Remove-Item Function:gh -ErrorAction SilentlyContinue
    $global:TryUpdateKey = $null
    $env:FARPANE_UPDATE_KEY = $before
    Remove-Item -Recurse -Force $TryRoot
}
