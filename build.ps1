<#
  Builds Snip Pro as one self-contained exe (no .NET install needed on the target PC).

    .\build.ps1                         # -> dist\SnipPro.exe
    .\build.ps1 -CertThumbprint ABC123  # also signs it with a code-signing cert from your cert store
    .\build.ps1 -PfxPath cert.pfx       # signs with a .pfx (prompts for its password)

  Signing removes the "Windows protected your PC" warning once the certificate has reputation.
#>
param(
    [string]$CertThumbprint,
    [string]$PfxPath,
    [string]$TimestampUrl = "http://timestamp.digicert.com"
)
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

dotnet publish SnipPro.csproj -c Release -r win-x64 --self-contained true `
    -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true `
    -p:EnableCompressionInSingleFile=true -p:DebugType=None -o dist
if ($LASTEXITCODE -ne 0) { throw "Build failed" }

$exe = Join-Path $PSScriptRoot "dist\SnipPro.exe"

if ($CertThumbprint -or $PfxPath) {
    $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $signtool) { throw "signtool.exe not found. Install the Windows SDK to sign." }

    if ($CertThumbprint) {
        & $signtool.FullName sign /fd SHA256 /tr $TimestampUrl /td SHA256 /sha1 $CertThumbprint $exe
    } else {
        $pw = Read-Host "Password for $PfxPath" -AsSecureString
        $plain = [Runtime.InteropServices.Marshal]::PtrToStringAuto([Runtime.InteropServices.Marshal]::SecureStringToBSTR($pw))
        & $signtool.FullName sign /fd SHA256 /tr $TimestampUrl /td SHA256 /f $PfxPath /p $plain $exe
    }
    if ($LASTEXITCODE -ne 0) { throw "Signing failed" }
}

$size = [math]::Round((Get-Item $exe).Length / 1MB, 1)
Write-Host "Built $exe ($size MB)"
