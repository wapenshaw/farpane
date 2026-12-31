# Puts a release together out of the files that the workflow "Release" built, in one folder:
# joins the two parts of the update feed, signs what it offers, makes SHA256SUMS, and uploads everything to the
# draft. It publishes nothing. `check-release.ps1` does, after a look at what GitHub has.
#
#   installer/release.ps1 v1.0.1 -Folder <folder>
#
# FARPANE_UPDATE_KEY has the key that updates are signed with (update-key.ps1).
#
# The workflow runs it, on Linux. `release-test.ps1` tries it with stand-ins.
param(
    [Parameter(Mandatory)][string]$Tag,
    [Parameter(Mandatory)][string]$Folder
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
$version = $Tag -replace "^v"
. "$PSScriptRoot/update-key.ps1"
$Folder = (Resolve-Path $Folder).Path

$repository = gh repo view --json "nameWithOwner,visibility" | ConvertFrom-Json
$draft = gh release view $Tag --json "isDraft,url,body" | ConvertFrom-Json
# The files of a release that is out never change, as the feed has their sums.
if (!$draft.isDraft) { throw "$Tag is published already." }

# Only a public release has a feed that Farpane can ask.
if ($repository.visibility -eq "PUBLIC") {
    $feed = [ordered]@{ version = $version; date = ""; notes = @(); files = [ordered]@{} }
    foreach ($system in "windows-x86_64", "linux-x86_64") {
        $part = "$Folder/feed-$system.json"
        if (!(Test-Path $part)) { throw "There is no $part." }
        $built = Get-Content -Raw $part | ConvertFrom-Json -AsHashtable
        if ($built.version -ne $version) { throw "The files for $system are version $($built.version)." }
        $offer = $built.files[$system]
        $file = "$Folder/$(Split-Path $offer.url -Leaf)"
        $address = "https://github.com/$($repository.nameWithOwner)/releases/download/$Tag/$(Split-Path $file -Leaf)"
        if ($offer.url -cne $address -or !(Test-Path $file) -or $offer.size -ne (Get-Item $file).Length -or
            $offer.sha256 -cne (Get-FileHash $file).Hash.ToLower()) {
            throw "The feed for $system is not of the file that is here."
        }
        $offer.signature = New-UpdateSignature $version $system $offer
        if (!(Test-UpdateSignature $version $system $offer (Get-UpdateKey))) {
            throw "FARPANE_UPDATE_KEY is not the key that Farpane knows. No copy would take this update."
        }
        $feed.files[$system] = $offer
        $feed.date = $built.date
        Remove-Item $part
    }
    # The lines of the changelog, without their links. Farpane shows the first five.
    $feed.notes = @($draft.body -split "`r?`n" | Where-Object { $_ -match "^\* " } | ForEach-Object {
            $_ -replace "^\* (\*\*[^*]+:\*\* )?" -replace " \(\[[^\]]+\]\([^)]*\)\).*$"
        })
    $feed | ConvertTo-Json -Depth 4 | Set-Content "$Folder/feed.json"
}
# With the line ends that `sha256sum -c` takes.
$sums = Get-ChildItem $Folder -Exclude "feed.json", "SHA256SUMS" | Sort-Object Name | ForEach-Object {
    "$((Get-FileHash $_).Hash.ToLower())  $($_.Name)`n"
}
[IO.File]::WriteAllText("$Folder/SHA256SUMS", -join $sums)
Get-Content "$Folder/SHA256SUMS"

gh release upload $Tag (Get-ChildItem $Folder).FullName --clobber
"The draft: $($draft.url)"
