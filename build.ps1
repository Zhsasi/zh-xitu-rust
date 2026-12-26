$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$name = 'ZH' + (-join [char[]]@(0x6D17, 0x56FE, 0x5DE5, 0x5177))   # ZH洗图工具

# 从 Cargo.toml 自动解析版本号，确保 exe 文件名与 Windows 版本元数据统一
$cargoToml = Get-Content (Join-Path $PSScriptRoot 'Cargo.toml') -Raw -Encoding UTF8
if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
  $appVer = $Matches[1].Trim()
} else {
  throw 'Failed to parse version from Cargo.toml'
}
$winVer = if ($appVer -match '^\d+\.\d+\.\d+$') { "$appVer.0" } else { $appVer }
$exeFileName = "${name}_v${appVer}.exe"
$outExe = Join-Path $PSScriptRoot $exeFileName

# 1) MinGW ld.exe 不支持中文路径作为输出目录，使用纯 ASCII target 目录
$targetDir = 'E:\BC001\BC001\.cargo-target\zh-xitu'
$env:CARGO_TARGET_DIR = $targetDir

# 2) 使用 rustup 自带的 rust-lld + llvm-dlltool（纯 LLVM 链接，绕过 GNU ld.exe 的 raw-dylib 兼容问题）
$sysroot = (rustc --print sysroot).Trim()
$rustBin = Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-gnu\bin'
$rustLld = Join-Path $rustBin 'rust-lld.exe'
$env:PATH = "$rustBin;$env:PATH"
$llvmAr = Join-Path $rustBin 'llvm-ar.exe'
$llvmDlltool = Join-Path (Split-Path $targetDir -Parent) 'llvm-dlltool.exe'
if (Test-Path $llvmAr) {
  New-Item -ItemType Directory -Path (Split-Path $llvmDlltool -Parent) -Force | Out-Null
  if (-not (Test-Path $llvmDlltool)) {
    Copy-Item $llvmAr $llvmDlltool -Force
  }
  $env:RUSTFLAGS = "-C linker-flavor=ld.lld -C linker=$rustLld -C dlltool=$llvmDlltool"
}

Write-Host "Building Rust release executable (v$appVer -> $exeFileName)..."
cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$builtExe = Join-Path $targetDir 'release\zh-xitu-rust.exe'
Copy-Item $builtExe $outExe -Force

# 3) 写入图标与 Windows 版本信息（复用现有 rcedit-x64.exe）
$rcedit = Join-Path (Split-Path $PSScriptRoot -Parent) 'ZH洗图工具\build-tools\node_modules\rcedit\bin\rcedit-x64.exe'
if (Test-Path $rcedit) {
  & $rcedit $outExe `
    --set-icon (Join-Path $PSScriptRoot 'icon.ico') `
    --set-file-version $winVer `
    --set-product-version $winVer `
    --set-version-string 'ProductName' $name `
    --set-version-string 'FileDescription' $name `
    --set-version-string 'InternalName' $name `
    --set-version-string 'OriginalFilename' $exeFileName `
    --set-version-string 'CompanyName' 'ZH'
  if ($LASTEXITCODE -ne 0) { throw 'rcedit failed' }
  Write-Host "Icon and version metadata applied ($winVer)."
} else {
  Write-Warning "rcedit not found at $rcedit; skipping icon embedding."
}

$sizeMB = [Math]::Round((Get-Item $outExe).Length / 1MB, 2)
Write-Host "Built: $outExe ($sizeMB MB)"
