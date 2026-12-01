# DoDoGo Release 打包脚本（Windows）
# 产出：release/dodogo-v<version>-windows-x64.zip（含 SHA256 校验）
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$version = (Get-Content "$root\Cargo.toml" | Select-String '^version\s*=\s*"([^"]+)"').Matches.Groups[1].Value

# 桌面客户端是独立 crate，版本号跟随主包（窗口标题与 exe 版本资源都取自它）
$desktopToml = "$root\desktop\Cargo.toml"
$desktopText = [System.IO.File]::ReadAllText($desktopToml)
$patched = [regex]::Replace($desktopText, '(?m)^version\s*=\s*"[^"]+"', "version = `"$version`"", 1)
if ($patched -ne $desktopText) {
  [System.IO.File]::WriteAllText($desktopToml, $patched, (New-Object System.Text.UTF8Encoding($false)))
  Write-Host "  桌面客户端版本号同步为 $version"
}

Write-Host "==> 1/5 构建前端静态资源"
Push-Location "$root\web"
if (!(Test-Path node_modules)) { npm install }
node build.mjs
Pop-Location

Write-Host "==> 2/5 构建 release 二进制（服务端 + 桌面客户端）"
Push-Location $root
cargo build --release
cargo build --release -p dodogo-desktop
Pop-Location

Write-Host "==> 3/5 组装发布包"
# 先装进暂存目录，压缩包只含程序与配置；本地 release\DoDoGo 只覆盖程序文件，
# 绝不删除 data/（那是用户真正的数据库与附件）。
$dist = "$root\release\DoDoGo"
$stage = "$root\release\.stage"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item "$root\target\release\dodogo.exe" "$stage\dodogo.exe" -Force
Copy-Item "$root\target\release\dodogo-desktop.exe" "$stage\dodogo-desktop.exe" -Force
Copy-Item "$root\config\config.example.toml" "$stage\config.example.toml" -Force
Copy-Item "$root\config\config.toml" "$stage\config.toml" -Force
Copy-Item "$root\scripts\install-windows.ps1" "$stage\install-windows.ps1" -Force
Copy-Item "$root\scripts\install-linux.sh" "$stage\install-linux.sh" -Force
Copy-Item "$root\README.md" "$stage\README.md" -Force

Write-Host "==> 4/5 压缩与校验"
$zip = "$root\release\dodogo-v$version-windows-x64.zip"
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path "$stage\*" -DestinationPath $zip -Force
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash
@"
# DoDoGo v$version Release

- 平台：Windows x64
- 服务端：dodogo.exe（单文件，已内嵌前端静态资源与模板）
- 桌面客户端：dodogo-desktop.exe（WebView 壳，自动拉起服务并打开窗口）
- 压缩包：dodogo-v$version-windows-x64.zip
- 大小：$([math]::Round((Get-Item $zip).Length / 1MB, 2)) MB
- SHA256：$hash

## 运行方式

- **桌面客户端**：双击 `dodogo-desktop.exe`。关闭窗口不会退出，程序驻留在系统托盘（任务栏通知区域）；
  右键托盘图标可「打开 DoDoGo」或「退出」，退出时会一并结束后端服务。
- **网页版**：`dodogo.exe --config config.toml`，然后浏览器访问 http://127.0.0.1:8080

## 管理员账号注册

首次启动后，在登录页点击"注册"（或访问 /setup 初始化向导），注册的**第一个账号自动成为系统管理员**，
拥有管理后台全部权限（用户管理 / 系统设置 / 审计日志 / 备份恢复）。
后续账号为普通用户；管理员可在管理后台 → 用户管理中为他人分配系统管理员角色。

## 安装为服务（可选）

以管理员运行 `install-windows.ps1`（需 NSSM）注册为 Windows 服务。

## Linux

在 Linux x64 上执行 `scripts/build.sh`（构建）与 `scripts/install-linux.sh`（systemd 安装）。
"@ | Set-Content "$root\release\RELEASE-v$version.md" -Encoding UTF8

Write-Host "==> 5/5 完成"
New-Item -ItemType Directory -Force -Path $dist | Out-Null
Copy-Item "$stage\*" $dist -Force
Remove-Item -Recurse -Force $stage
Write-Host "  本地运行目录已更新：$dist（data/ 保持原样）"
Write-Host "  包：$zip"
Write-Host "  校验：$hash"
Write-Host "  说明：$root\release\RELEASE-v$version.md"
