param([string]$Task='build',[string]$OutputName='ZH-Xitu-Native.exe')
if($OutputName -notmatch '^[\w.-]+\.exe$'){throw 'Expected an exe file name'}
$ErrorActionPreference='Stop'
Set-Location $PSScriptRoot
if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR=Join-Path $env:LOCALAPPDATA 'zh-native-build' }
if ((rustc -vV) -match 'host: x86_64-pc-windows-gnu$') {
 $bin=Join-Path (rustc --print sysroot) 'lib\rustlib\x86_64-pc-windows-gnu\bin'
 $env:PATH="$bin;$env:PATH"
 $tool=Join-Path $env:CARGO_TARGET_DIR 'llvm-dlltool.exe'
 New-Item -ItemType Directory $env:CARGO_TARGET_DIR -Force | Out-Null
 if (!(Test-Path $tool)) {Copy-Item "$bin\llvm-ar.exe" $tool}
 $env:CARGO_ENCODED_RUSTFLAGS=@('-C','linker-flavor=ld.lld','-C',"linker=$bin\rust-lld.exe",'-C',"dlltool=$tool") -join [char]31
}
$opts=@('--release')
if ($Task -ne 'init') {$opts+='--locked'} else {$Task='build'}
cargo $Task @opts
if($LASTEXITCODE){exit $LASTEXITCODE}
if ($Task -eq 'build') { Copy-Item "$env:CARGO_TARGET_DIR\release\zh-xitu-native.exe" "$PSScriptRoot\$OutputName" -Force }

if ($Task -eq 'build') {
 $rcedit=Join-Path $PSScriptRoot '..\ZH洗图工具\build-tools\node_modules\rcedit\bin\rcedit-x64.exe'
 if(Test-Path -LiteralPath $rcedit){
  & $rcedit "$PSScriptRoot\$OutputName" --set-icon "$PSScriptRoot\icon.ico" --set-version-string ProductName 'ZH Xitu Native' --set-version-string FileDescription 'ZH Xitu Native 2.0 Beta' --set-file-version 2.0.0.5 --set-product-version 2.0.0.5
  if ($LASTEXITCODE) {throw 'Version metadata failed'}
 }
}
