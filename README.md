# RingPulse

[![CI](https://github.com/wuyaos/ringpulse/actions/workflows/ci.yml/badge.svg)](https://github.com/wuyaos/ringpulse/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/wuyaos/ringpulse?color=0078D4)](https://github.com/wuyaos/ringpulse/releases/latest)
[![Windows](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078D4?logo=windows)](https://github.com/wuyaos/ringpulse/releases)
[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-DEA584?logo=rust)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-22C55E.svg)](LICENSE)

面向 **Windows 10/11** 的纯 Rust 轻量级 **AI Coding Plan 周期额度桌面监控工具**。基于 [GPUI (`gpui-kit`)](https://crates.io/crates/gpui-kit) GPU 矢量渲染与原生 Win32 / DWM 合成构建，无 WebView / Electron 依赖，常驻内存仅约 **8–16 MB**。

---

## 核心特性

### 1. 四边自适应贴边微签栏
- **横纵自动变形**：停靠在左/右屏幕边缘时呈紧凑竖排（上圆环 + 下别名与倒计时）；停靠在上/下边缘时自动切换为「左圆环 + 右文字」横排。
- **全区域自由拖动**：按住微签栏任意位置即可顺滑拖拽，松手自动按四象限吸附至最近屏幕边缘，并自动完成横竖切换与硬件 VSync 磁吸落位。
- **自动收起胶囊短条**：开启自动隐藏后平滑收起为贴边 `8×92px` 圆角健康色胶囊，鼠标驻留触发带即刻丝滑呼出，且全屏游戏/视频自动避让。

### 2. 三端统一的卡片视觉与时间语义
- **主面板 / 贴边悬浮单卡 / 托盘快捷浮层（`Alt + Q`）** 共享同一套卡片布局：顶部全宽双行账号区（品牌徽标、别名标签、套餐档位徽章、脱敏邮箱/API Key、独立单卡刷新）+ 按模型池逐行对齐的「同心双圆环 ↔ 5h/7d 进度条」。
- **固定视觉语义**：外环恒映射短周期（如 `5h`），内环恒映射长周期（如 `7d`）；鼠标悬浮进度条可查看精确本地重置时刻、用量明细与消耗节奏对比。
- **原生 Win11 Fluent 视觉**：支持 Acrylic / Mica / Solid 实时材质与透明度调节、四档动效曲线（含减弱动效支持）与 Win11 双栏即时生效设置页。

### 3. 多平台采集与隐私安全
- **支持 8 类 AI Coding Plan 与 API Key 订阅**：
  - 本地 OAuth / 缓存同步：Antigravity（多模型池）、Codex、Claude Code、OpenCode Go
  - API Key 直连查询：智谱 GLM（中国区）、Z.ai（国际版）、Kimi（国内/国际）、MiniMax（国内/国际）
- **三级降级采集**：优先复用本地 Kettu / CLI 缓存（后台轮询零多余请求），手动「刷新全部」或单卡右上角刷新可定向直连官方接口；接口波动时自动保留上次有效快照。
- **本机隐私保护**：所有配置与 API Key 仅保存于本机 `%APPDATA%\ringpulse\config.toml`，界面与 Tooltip 仅展示脱敏后的邮箱/API Key，绝不向任何第三方服务上传数据。

---

## 下载与安装（Windows x64）

前往本仓库的 [**Releases**](https://github.com/wuyaos/ringpulse/releases/latest) 页面下载最新安装包或单文件便携版：

| 分发形式 | 文件名 | 适用人群 |
| --- | --- | --- |
| **安装包（推荐）** | `ringpulse-v*-win64-setup.exe` | 普通 Windows 用户。支持向导内自由选择安装路径（免管理员默认自适应至当前用户程序目录，选择为所有用户安装时自适应至系统 `Program Files`），升级自动记忆原路径，支持开始菜单、可选桌面快捷方式、开机静默自启与干净卸载。 |
| **单文件便携版** | `ringpulse-v*-win64-portable.exe` | 零依赖单文件可执行程序，下载双击即可运行，适合便携使用。 |
| **校验文件** | `SHA256SUMS.txt` | 用于校验下载文件完整性。 |

校验示例（PowerShell）：
```powershell
Get-FileHash .\ringpulse-v0.10.3-win64-portable.exe -Algorithm SHA256
```

---

## 从源码构建与本地打包

### 环境要求
- Windows 10 / 11 (x64)
- Rust stable 工具链（Edition 2024）+ MSVC 构建工具
- 可选：[Inno Setup 6](https://jrsoftware.org/isinfo.php)（如需同步生成 `setup.exe` 安装包，可通过 `winget install JRSoftware.InnoSetup` 安装）

### 开发与质量门禁
```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

### 一键产出发布包
```powershell
# 运行全量门禁，并在 dist/ 下产出便携版 EXE、可选安装包与 SHA256SUMS.txt
.\packaging\build-release.ps1

# 可选：顺便安装到指定目录（省略 -InstallDir 时默认当前用户程序目录）并创建开始菜单快捷方式
.\packaging\build-release.ps1 -InstallLocal -InstallDir "D:\Apps\RingPulse"
```

---

## 自动发布流程（GitHub Actions）

- **持续集成（`.github/workflows/ci.yml`）**：每次推送到 `main` / `master` 或提交 Pull Request 时，自动在 `windows-latest` 上执行格式校验、Clippy（`-D warnings`）、单元测试与 Release 构建。
- **自动打包发布（`.github/workflows/release.yml`）**：推送语义化版本标签（例如 `git tag v0.10.3 && git push origin v0.10.3`）后，自动校验 `Cargo.toml` 版本号一致性、编译 Release、打包便携版 EXE 与 Inno Setup 用户级安装包、生成 `SHA256SUMS.txt` 并自动发布 GitHub Release。

---

## 项目结构

```text
ringpulse/
├── assets/                   # 应用图标、Windows 资源定义与服务商官方 SVG 徽标
├── packaging/
│   ├── build-release.ps1     # 一键门禁、编译、便携版/安装包打包与 SHA256 生成脚本
│   └── ringpulse.iss         # Inno Setup 6 免管理员用户级安装脚本
├── src/
│   ├── main.rs               # 入口、单实例唤醒与 Tokio current_thread 后台采集协程
│   ├── tray.rs               # 系统托盘图标合成与菜单交互
│   ├── data/                 # 数据模型、配置迁移、三级缓存采集与单元测试
│   ├── platform/             # Win32 窗口子类化、DWM 磨砂、贴边自动隐藏与系统集成（唯一 unsafe 边界）
│   └── ui/                   # GPUI 响应式状态中心、主题色阶、通用组件与多窗口视图
└── .github/workflows/        # CI 门禁与 Tag 自动发布工作流
```

---

## 配置文件与启动参数

- **配置文件**：`%APPDATA%\ringpulse\config.toml`
- **静默启动**：`ringpulse.exe --minimized`（开机自启默认参数：贴边模式静默停靠，悬浮模式静默驻留系统托盘）
- **全局快捷键**：`Alt + Q` 一键呼出/收起托盘快捷浮层
- **崩溃日志**：`%APPDATA%\ringpulse\last_panic.log`

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
