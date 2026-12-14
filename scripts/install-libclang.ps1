# Keep clang-cl off PATH so aws-lc-sys selects the MSVC compiler.
param([string]$Destination = "$env:SystemDrive\libclang")

$ErrorActionPreference = 'Stop'
$version = '23.1.7'
$package = "clang+llvm-$version-x86_64-pc-windows-msvc"
$archiveHash = '3e54d03209f260e806a303304766ce1c8451b931f846fbfb94938416c632eac0'
$dllHash = 'daf94a42cc9c0ef52d98235243db4c1f41744b4bac5785ff289d8e6df3ad3d84'
$target = Join-Path $Destination 'libclang.dll'
if ((Test-Path -LiteralPath $target -PathType Leaf) -and
    (Get-FileHash -Algorithm SHA256 -LiteralPath $target).Hash -eq $dllHash) {
    return
}

$temp = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString()))
Push-Location $temp.FullName
try {
    curl.exe -fsSL --retry 5 --retry-all-errors -o llvm.tar.xz "https://github.com/llvm/llvm-project/releases/download/llvmorg-$version/$package.tar.xz"
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -Algorithm SHA256 llvm.tar.xz).Hash -ne $archiveHash) {
        throw "LLVM $version download failed or hash mismatch"
    }
    tar.exe -xf llvm.tar.xz --strip-components 2 "$package/bin/libclang.dll"
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -Algorithm SHA256 libclang.dll).Hash -ne $dllHash) {
        throw "Could not verify libclang.dll for LLVM $version"
    }
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    Copy-Item -LiteralPath libclang.dll -Destination $target -Force
} finally {
    Pop-Location
    Remove-Item -LiteralPath $temp.FullName -Recurse -Force
}
