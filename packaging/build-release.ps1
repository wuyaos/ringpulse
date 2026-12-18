<#
.SYNOPSIS
    构建 RingPulse Windows 发布产物（单文件便携版 EXE + 可选 Inno Setup 用户级安装包 + SHA256SUMS.txt）
.PARAMETER SkipChecks
    跳过 cargo fmt / clippy / test 质量门禁（默认执行完整门禁）
.PARAMETER SkipInstaller
    仅产出单文件便携版 EXE，不调用 Inno Setup 生成安装包
.PARAMETER InstallLocal
    构建完成后自动将便携版安装至指定目录（默认 %LOCALAPPDATA%\Programs\RingPulse）并创建开始菜单快捷方式
.PARAMETER InstallDir
    配合 -InstallLocal 使用的自定义安装目录
#>
[CmdletBinding()]
param(
    [switch]$SkipChecks,
    [switch]$SkipInstaller,
    [switch]$InstallLocal,
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\RingPulse')
)

$ErrorActionPreference = 'Stop'
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $RepoRoot

function Invoke-Checked {
    param([string]$Label, [scriptblock]$Action)
    Write-Host "==> $Label" -ForegroundColor Cyan
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "Step failed ($LASTEXITCODE): $Label"
    }
}

# 1. 从 Cargo.toml 读取当前版本号
$cargoToml = Get-Content (Join-Path $RepoRoot 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?m)^version\s*=\s*"([^"]+)"') {
    throw 'Failed to parse version from Cargo.toml'
}
$Version = $Matches[1]
Write-Host "RingPulse release pipeline v$Version" -ForegroundColor Green

# 2. 质量门禁
if (-not $SkipChecks) {
    Invoke-Checked 'cargo fmt --check' { cargo fmt --check }
    Invoke-Checked 'cargo clippy --all-targets -- -D warnings' { cargo clippy --all-targets -- -D warnings }
    Invoke-Checked 'cargo test' { cargo test }
}

# 3. 编译 Release 二进制（需先停掉占用 target\release\ringpulse.exe 的旧进程）
$running = Get-Process -Name ringpulse -ErrorAction SilentlyContinue
if ($running) {
    Write-Host '==> Stopping running ringpulse.exe before release link' -ForegroundColor Yellow
    $running | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
}

Invoke-Checked 'cargo build --release' { cargo build --release }

$ReleaseExe = Join-Path $RepoRoot 'target\release\ringpulse.exe'
if (-not (Test-Path $ReleaseExe)) {
    throw "Release binary not found: $ReleaseExe"
}

# 4. 产出单文件便携版 EXE（先清理旧版本残留产物，避免 dist\ 中混杂过期版本）
$DistDir = Join-Path $RepoRoot 'dist'
New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
Get-ChildItem -Path $DistDir -Filter 'ringpulse-v*.exe' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue

$PortableName = "ringpulse-v$Version-win64-portable.exe"
$PortablePath = Join-Path $DistDir $PortableName
Copy-Item -Path $ReleaseExe -Destination $PortablePath -Force
$PortableSizeMB = [math]::Round((Get-Item $PortablePath).Length / 1MB, 2)
Write-Host "  [OK] Portable EXE: dist\$PortableName ($PortableSizeMB MB)" -ForegroundColor Green

# 5. 检测 Inno Setup 6 并生成用户级安装包（免管理员权限）
$SetupPath = $null
if (-not $SkipInstaller) {
    $isccCmd = Get-Command iscc -ErrorAction SilentlyContinue
    $candidates = @()
    if ($isccCmd) { $candidates += $isccCmd.Source }
    $candidates += @(
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "${env:ProgramFiles}\Inno Setup 6\ISCC.exe",
        "${env:LOCALAPPDATA}\Programs\Inno Setup 6\ISCC.exe"
    )
    $isccExe = $candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1

    if ($isccExe) {
        $issFile = Join-Path $RepoRoot 'packaging\ringpulse.iss'
        Invoke-Checked "Inno Setup ($isccExe)" { & $isccExe "/DMyAppVersion=$Version" $issFile }
        $candidateSetup = Join-Path $DistDir "ringpulse-v$Version-win64-setup.exe"
        if (Test-Path $candidateSetup) {
            $SetupPath = $candidateSetup
            $SetupSizeMB = [math]::Round((Get-Item $SetupPath).Length / 1MB, 2)
            Write-Host "  [OK] Installer EXE: dist\$(Split-Path $SetupPath -Leaf) ($SetupSizeMB MB)" -ForegroundColor Green
        }
    } else {
        Write-Host '  [INFO] Inno Setup 6 (ISCC.exe) not detected; skipped setup.exe.' -ForegroundColor Yellow
        Write-Host '         Install via: winget install JRSoftware.InnoSetup' -ForegroundColor DarkGray
    }
}

# 6. 生成 SHA256SUMS.txt
$Artifacts = @($PortablePath)
if ($SetupPath) { $Artifacts += $SetupPath }
$SumLines = foreach ($file in $Artifacts) {
    $hash = (Get-FileHash -Path $file -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $(Split-Path $file -Leaf)"
}
$SumFile = Join-Path $DistDir 'SHA256SUMS.txt'
[System.IO.File]::WriteAllLines($SumFile, $SumLines, (New-Object System.Text.UTF8Encoding($false)))
Write-Host '  [OK] Checksums: dist\SHA256SUMS.txt' -ForegroundColor Green

# 7. 可选：安装至指定目录（默认当前用户程序目录）并创建开始菜单快捷方式
if ($InstallLocal) {
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    $InstalledExe = Join-Path $InstallDir 'ringpulse.exe'
    Copy-Item -Path $ReleaseExe -Destination $InstalledExe -Force

    $StartMenuLnk = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\RingPulse.lnk'
    $WshShell = New-Object -ComObject WScript.Shell
    $Shortcut = $WshShell.CreateShortcut($StartMenuLnk)
    $Shortcut.TargetPath = $InstalledExe
    $Shortcut.WorkingDirectory = $InstallDir
    $Shortcut.Description = 'RingPulse AI Quota Monitor'
    $Shortcut.Save()
    Write-Host "  [OK] Installed locally to $InstalledExe" -ForegroundColor Green
}

Write-Host "`nRelease artifacts ready in: $DistDir" -ForegroundColor Green
Get-Content $SumFile | ForEach-Object { Write-Host "  $_" }
