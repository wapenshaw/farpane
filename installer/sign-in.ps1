# Makes the certificate usable for signtool, on GitHub's Windows machine. Its private key
# stays in Certum's cloud. SimplySign Desktop, once signed in with the account's email and a
# one-time code, puts the certificate among those of the user.
#
#   installer\sign-in.ps1 -Certificate <thumbprint>
#   installer\sign-in.ps1 -End
#
#   $env:CERTUM_EMAIL    the account's email
#   $env:CERTUM_OTP_URI  the whole otpauth://totp/... address in the account's QR code
#
# `/autologin` is in no document. SimplySign ends if the sign-in is refused.
param([string]$Certificate, [switch]$End)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$program = "$env:ProgramFiles\Certum\SimplySign Desktop\SimplySignDesktop.exe"
if ($End) {
    if (Test-Path $program) { & $program /close }
    return
}

$simplySign = "9.4.5.95"
$sum = "6309e8b46f1f4e786288e777aef515a2c30d885165b71a21191e9941badebd6b"
if ($Certificate -notmatch "^[0-9a-fA-F]{40}$") { throw "The thumbprint has to be 40 digits, without spaces." }
if (!$env:CERTUM_EMAIL) { throw "CERTUM_EMAIL is not set." }
$address = "$env:CERTUM_OTP_URI".Trim()
if ($address -notmatch "^otpauth://totp/.*[?&]secret=") { throw "CERTUM_OTP_URI has to be the whole otpauth://totp/... address." }

# RFC 6238.
function Get-Code([string]$address, [long]$counter) {
    $query = [System.Web.HttpUtility]::ParseQueryString(([Uri]$address).Query)
    $bits = -join ($query["secret"].TrimEnd("=").ToUpperInvariant().ToCharArray() | ForEach-Object {
            $value = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".IndexOf($_)
            if ($value -lt 0) { throw "The secret in CERTUM_OTP_URI is not base32." }
            [Convert]::ToString($value, 2).PadLeft(5, "0")
        })
    $key = [byte[]]@(for ($i = 0; $i + 8 -le $bits.Length; $i += 8) { [Convert]::ToByte($bits.Substring($i, 8), 2) })
    $message = [BitConverter]::GetBytes($counter)
    [Array]::Reverse($message)
    $hash = switch ($query["algorithm"] ?? "SHA1") {
        "SHA1" { [Security.Cryptography.HMACSHA1]::HashData($key, $message) }
        "SHA256" { [Security.Cryptography.HMACSHA256]::HashData($key, $message) }
        "SHA512" { [Security.Cryptography.HMACSHA512]::HashData($key, $message) }
        default { throw "CERTUM_OTP_URI has an unknown algorithm." }
    }
    $offset = $hash[-1] -band 15
    $number = [byte[]]$hash[$offset..($offset + 3)]
    $number[0] = $number[0] -band 127
    [Array]::Reverse($number)
    $digits = [int]($query["digits"] ?? 6)
    ([BitConverter]::ToInt32($number) % [long][Math]::Pow(10, $digits)).ToString().PadLeft($digits, "0")
}
function Get-Mine { Get-ChildItem Cert:\CurrentUser\My | Where-Object Thumbprint -eq $Certificate }

$msi = "$env:RUNNER_TEMP\SimplySignDesktop.msi"
Invoke-WebRequest "https://files.certum.eu/software/SimplySignDesktop/Windows/$simplySign/SimplySignDesktop-$simplySign-64-bit-en.msi" -OutFile $msi -MaximumRetryCount 3 -RetryIntervalSec 10
if ((Get-FileHash $msi).Hash -ne $sum) { throw "SimplySign Desktop is not the expected file." }
$install = Start-Process msiexec -ArgumentList "/i `"$msi`" /qn /norestart" -Wait -PassThru
if ($install.ExitCode -notin 0, 3010) { throw "Installing SimplySign Desktop ended with $($install.ExitCode)." }

# A code is taken only once, so a second try waits for the next one. There is no third, as a
# wrong secret must not lock the account.
$period = if ($address -match "[?&]period=(\d+)") { [int]$Matches[1] } else { 30 }
$used = -1
foreach ($try in 1, 2) {
    Get-Process SimplySignDesktop -ErrorAction Ignore | Stop-Process -Force
    do {
        Start-Sleep -Seconds 1
        $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
        $counter = [long][Math]::Floor($now / $period)
    } while ($counter -eq $used -or $now % $period -gt $period / 3)
    $used = $counter
    $app = Start-Process $program -ArgumentList "/autologin", $env:CERTUM_EMAIL.Trim(), (Get-Code $address $counter) -PassThru
    $deadline = (Get-Date).AddSeconds(90)
    do {
        Start-Sleep -Seconds 2
        $mine = Get-Mine
    } until ($mine -or $app.HasExited -or (Get-Date) -gt $deadline)
    if ($mine) { "The certificate is there, valid until $($mine.NotAfter.ToString('yyyy-MM-dd'))."; return }
    "Try ${try}: $($app.HasExited ? 'the sign-in was refused' : 'signed in, but the certificate did not appear')"
}
throw "Windows did not get the certificate."
