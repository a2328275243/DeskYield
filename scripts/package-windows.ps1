[CmdletBinding()]
param([string]$TargetDir=$env:CARGO_TARGET_DIR)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if(-not $TargetDir){$TargetDir=Join-Path $root 'src-tauri\target'}
$version=(Get-Content -LiteralPath (Join-Path $root 'package.json') -Raw | ConvertFrom-Json).version
if($version -notmatch '^\d+\.\d+\.\d+(-[a-z0-9.]+)?$'){throw 'Invalid release version'}
$exe=Get-Item -LiteralPath (Join-Path $TargetDir 'release\deskyield.exe')
$install=Get-Item -LiteralPath (Join-Path $TargetDir "release\bundle\nsis\DeskYield_$($version)_x64-setup.exe")
if($exe.VersionInfo.ProductVersion -ne $version){throw 'Executable version mismatch.'}
if($install.LastWriteTimeUtc -lt $exe.LastWriteTimeUtc.AddSeconds(-1)){throw 'Rebuild the installer against the current executable.'}
$output=Join-Path $root "artifacts/v$version"
$folderName="DeskYield-$version-windows-x64"
$portable=Join-Path $output $folderName
New-Item -Path $portable -ItemType Directory -Force|Out-Null
$portableExe=Join-Path $portable 'DeskYield.exe'
Copy-Item -LiteralPath $exe.FullName -Destination $portableExe -Force
Copy-Item -LiteralPath $install.FullName -Destination $output -Force
$guides=@('LICENSE','README.md','README.zh-CN.md','SECURITY.md','CONTRIBUTING.md',
    'docs/attribution.md','docs/verification.md','docs/compatibility.md','docs/plugins.md',
    'docs/assets/preview-en.png','docs/assets/preview-zh.png','examples/plugin.json','public/mark.png')
foreach($relative in $guides) {
    $destination=Join-Path $portable $relative
    New-Item -Path (Split-Path $destination -Parent) -ItemType Directory -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $root $relative) -Destination $destination -Force
}
@'
@echo off
start "" "%~dp0DeskYield.exe" --portable --tray
'@ | Set-Content -LiteralPath (Join-Path $portable 'DeskYield-Tray.cmd') -Encoding Ascii
@'
@echo off
start "" "%~dp0DeskYield.exe" --portable --show
'@ | Set-Content -LiteralPath (Join-Path $portable 'DeskYield-Portable.cmd') -Encoding Ascii
@'
DeskYield for Windows 11 x64

DeskYield-Portable.cmd    Open the UI with databases next to the executable.
DeskYield-Tray.cmd        Start directly in the tray with the same database.
DeskYield.exe             Use the system application data folder.

Close or quit an existing instance before switching storage locations.
Use a standard account. Protected processes can refuse control.
Review the holding area before moving the data folder.
This release candidate is unsigned. Check SHA256SUMS.txt before running.
Hover over the tray icon for aggregate CPU and memory use. Click to reopen.

使用说明
解压到可写目录。双击 DeskYield-Portable.cmd 打开便携版。
双击 DeskYield-Tray.cmd 直接进入托盘。点击托盘图标可打开完整界面。
双击 DeskYield.exe 会使用系统应用数据目录。
同一时间只运行一个实例。切换数据目录前请先退出原实例。
请用普通权限运行。受保护的进程可能拒绝调整。仅主动开启创建事件采集时才请求提升采集器权限。
移动数据目录前，请先处理回收区中的文件。
本候选版没有数字签名。运行前请先核对下载页的 SHA256SUMS.txt。
悬停托盘图标可查看 CPU 和内存总量，单击可重新打开总览。
'@ | Set-Content -LiteralPath (Join-Path $portable 'START-HERE.txt') -Encoding utf8BOM
# Explicit allowlist. Never bundle local databases, caches or user-created files.
$files=@('DeskYield.exe','DeskYield-Portable.cmd','DeskYield-Tray.cmd','START-HERE.txt') + $guides
$zip=Join-Path $output "$folderName.zip"
$temporary=Join-Path $output ("$folderName-"+[guid]::NewGuid().ToString('N')+'.tmp')
$builder=[IO.Compression.ZipFile]::Open($temporary,[IO.Compression.ZipArchiveMode]::Create)
try{
    foreach($relative in $files) {
        $source=Join-Path $portable $relative
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($builder,$source,$relative,[IO.Compression.CompressionLevel]::Optimal)|Out-Null
    }
}finally{$builder.Dispose()}
[IO.File]::Move($temporary,$zip,$true)
$archive=[IO.Compression.ZipFile]::OpenRead($zip)
try{
    if($archive.Entries.Count -ne $files.Count){throw 'Unexpected archive entries.'}
    foreach($f in $files){
        $stream=$archive.GetEntry($f).Open()
        try{
            $hash=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream))
            if($hash -ne (Get-FileHash -LiteralPath (Join-Path $portable $f) -Algorithm SHA256).Hash){throw "Mismatched archive file $f"}
        }finally{$stream.Dispose()}
    }
}finally{$archive.Dispose()}
$results=@($zip,(Join-Path $output $install.Name)) | ForEach-Object {
    $hash=(Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash.ToLowerInvariant()
    $rel=[IO.Path]::GetRelativePath($output,$_).Replace('\','/')
    "$hash  $rel"
}
$results|Set-Content -LiteralPath (Join-Path $output 'SHA256SUMS.txt') -Encoding ascii
$results
