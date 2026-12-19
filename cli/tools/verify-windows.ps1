# Check that Windows itself accepts the signature of a program, that it is ours and that it has a
# timestamp. `verify-windows.sh` is the same check without Windows.
#
#     verify-windows.ps1 PROGRAM
param([Parameter(Mandatory)][string]$Program)
$ErrorActionPreference = 'Stop'

$signature = Get-AuthenticodeSignature -LiteralPath $Program
if ($signature.Status -ne 'Valid') {
    throw "${Program}: $($signature.Status): $($signature.StatusMessage)"
}
$subject = $signature.SignerCertificate.Subject
if ($subject -notlike 'CN=Marc-Antoine Courteau, O=Marc-Antoine Courteau, *, C=CA') {
    throw "${Program}: it is signed by '$subject'"
}
# Without one the signature ends with its certificate, three days after it was made.
if (-not $signature.TimeStamperCertificate) {
    throw "${Program}: it has no timestamp"
}
Write-Output "${Program}: Windows accepts the signature"
