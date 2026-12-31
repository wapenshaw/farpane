# The signature of an update, which every copy of Farpane checks before it takes one. It says
# that a file belongs to one version and one system. `release.ps1` signs, and
# `check-release.ps1` looks. Both use OpenSSL, as PowerShell has no Ed25519 of its own.
#
# The public key is in crates/farpane/src/update/key.txt, and is built into Farpane. The
# private one is in FARPANE_UPDATE_KEY, as PEM. Whoever loses it can never again update the
# copies that are out.

# Git for Windows brings OpenSSL too.
function Get-OpenSsl {
    $found = Get-Command openssl -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($found) { return $found.Source }
    $git = "$env:ProgramFiles/Git/mingw64/bin/openssl.exe", "$env:ProgramFiles/Git/usr/bin/openssl.exe"
    $found = $git | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (!$found) { throw "OpenSSL is not there, which signs updates." }
    $found
}

# What is signed. `signed` in crates/farpane/src/update.rs writes the same.
function Get-UpdateText([string]$version, [string]$system, $offer) {
    "Farpane update`n$version`n$system`n$($offer.size)`n$($offer.sha256)`n"
}

# Runs `$do` with a folder that only this user can read, and removes the folder.
function Use-SecretFolder([scriptblock]$do) {
    $folder = [IO.Directory]::CreateTempSubdirectory("farpane-key-").FullName
    try { & $do $folder }
    finally { Remove-Item -Recurse -Force $folder }
}

function New-UpdateSignature([string]$version, [string]$system, $offer) {
    if (!$env:FARPANE_UPDATE_KEY) { throw "FARPANE_UPDATE_KEY is not set, so the update cannot be signed." }
    $openssl = Get-OpenSsl
    Use-SecretFolder {
        param($folder)
        [IO.File]::WriteAllText("$folder/key", $env:FARPANE_UPDATE_KEY.Trim() + "`n")
        [IO.File]::WriteAllText("$folder/text", (Get-UpdateText $version $system $offer))
        & $openssl pkeyutl -sign -rawin -inkey "$folder/key" -in "$folder/text" -out "$folder/signature" | Out-Null
        [Convert]::ToHexString([IO.File]::ReadAllBytes("$folder/signature")).ToLower()
    }
}

# Whether `$offer` is signed for this version and system with the key that Farpane has.
# `$key` is that key, 64 hex digits.
function Test-UpdateSignature([string]$version, [string]$system, $offer, [string]$key) {
    if ($offer.signature -cnotmatch "^[0-9a-f]{128}$") { return $false }
    $openssl = Get-OpenSsl
    Use-SecretFolder {
        param($folder)
        # The bytes before the key say that it is one for Ed25519.
        [IO.File]::WriteAllBytes("$folder/key", [Convert]::FromHexString("302a300506032b6570032100$key"))
        [IO.File]::WriteAllText("$folder/text", (Get-UpdateText $version $system $offer))
        [IO.File]::WriteAllBytes("$folder/signature", [Convert]::FromHexString($offer.signature))
        $PSNativeCommandUseErrorActionPreference = $false
        & $openssl pkeyutl -verify -rawin -pubin -keyform DER -inkey "$folder/key" -in "$folder/text" -sigfile "$folder/signature" 2>&1 | Out-Null
        $LASTEXITCODE -eq 0
    }
}

# The key that is built into Farpane. A rehearsal has its own.
function Get-UpdateKey {
    if ($global:TryUpdateKey) { return $global:TryUpdateKey }
    (Get-Content -Raw "$PSScriptRoot/../crates/farpane/src/update/key.txt").Trim()
}
