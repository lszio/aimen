# Aimen — Modular AI Harness, Env & Service Gateway

**Aimen** 是一个用 Rust 编写的**跨平台**轻量级统一控制面与流式网关，将 **AI Harness 管理、Herdr Studio、Guix/Nix 环境底座、Dokploy 服务桥接与快捷方式、VNC 可选桌面系统** 收敛为单一静态二进制，并将 **fnOS（飞牛 OS）`.fpk`、通用 Linux `systemd`、Docker 容器** 作为平等的分发目标形态。

## 多平台分发形态 (`packaging/`)

| 目标平台 | 分发产物 / 路径 | 快捷方式导出 |
| :--- | :--- | :--- |
| **通用 Linux (Ubuntu/Debian/UOS/Arch)** | `packaging/systemd/` + 静态 `musl` 二进制 | `.desktop` (XDG) |
| **fnOS（飞牛 OS）** | `packaging/fnos/build_fpk.sh` → `.fpk` | 微应用 `.fpk` + `.desktop` |
| **Docker / Compose** | `packaging/docker/Dockerfile` & `docker-compose.yml` | 同源 Web Proxy |
| **macOS / Windows (CLI/本地网关)** | `cargo build --release` | 同源 Web Proxy |

## 核心模块

- **Core 零缓冲流式网关 (`src/gateway/`)**：TCP + Unix Domain Socket 双监听，HTTP/SSE 零缓冲流式反代，内置 Rust VNC-over-WebSocket 隧道（免 `websockify`），以及自动脱敏的 `/api/core/diagnostics` 诊断接口。
- **平台适配层 (`src/platform/`)**：自动识别 `fnOS` / `Linux` / `Docker` / `macOS` / `Windows`，按平台提供默认存储卷提示与快捷方式导出器（fnOS `.fpk` 与 Linux XDG `.desktop`）。
- **AI Harness (`src/modules/harness.rs`)**：预置 `dsh`、`opencode`、`nodecode`、`codex` 清单，支持常规或 `EnvProvider` 隔离安装、同源代理 `/h/<id>/` 与内置 WebSocket PTY 终端。
- **Herdr Studio (`src/modules/herdr.rs`)**：整合 `herdr` / `hc` 一键安装、`HC_SOCKET` / `extra_path` 注入与 PTY 会话接入。
- **统一环境底座 (`src/modules/env/`)**：抽象 `Guix` / `Nix` 双引擎，支持数据盘 `bind mount` 防爆系统盘、隔离 Profile 声明式安装、版本回滚与 GC。
- **Dokploy 与快捷方式 (`src/modules/dokploy.rs`, `src/fpk/`)**：支持 `/api/dokploy/discover` 服务自动发现、PNG 图标抓取、一键导出 fnOS `.fpk` 或 Linux `.desktop`。
- **VNC 桌面系统 (`src/modules/desktop.rs`)**：复用当前环境底座 Profile，支持 `XFCE4` / `Openbox` / `labwc` / `niri` 切换与 `/desktop/ws` 直连。

## 快速构建

```bash
# 运行全部单元测试
cargo test

# 1) 通用 Linux systemd 部署
cargo build --release
sudo sh packaging/systemd/install.sh target/release/aimen

# 2) 构建 fnOS .fpk 安装包
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
sh packaging/fnos/build_fpk.sh 0.1.0 target/x86_64-unknown-linux-musl/release/aimen

# 3) Docker 运行
docker compose -f packaging/docker/docker-compose.yml up -d
```

## 启用 GitHub Actions 多平台发布

仓库已在 `packaging/ci/release.yml` 预置多平台 CI/Release 流水线（同时构建通用 Linux `musl` 静态包与 fnOS `.fpk`）。本地执行以下命令即可启用：

```bash
mkdir -p .github/workflows
git mv packaging/ci/release.yml .github/workflows/release.yml
git commit -m "ci: enable multi-platform release workflow"
git push
```
