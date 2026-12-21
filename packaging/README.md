# P1 打包器迁移：`packaging/`（Rust 打包核心 + 无 Python 生命周期脚本）

本目录是 FPK 打包器的独立替代实现，不改动现有 Rust 核心、旧版 `build_fpk.py` / `cli.py` / `cmd/` / `config/`、CI 与 `manifest`。工具本身不依赖 Python 运行时：`packaging/fpk-packager` 是零外部 crate（仅 `std`）的 Rust 二进制，`packaging/build_fpk.sh` 是最小 POSIX 入口。

> 状态：**打包核心可替换并通过隔离差分验证；Rust profile 的 fnOS 生命周期脚本尚未在 Linux/真机上执行，非可上线结论。**

## 1. 旧版契约核对（基线：`origin/main` = `7e1fa31`，封存 `a422a06`）

核对来源：`build_fpk.py`、`manifest`、`cmd/*`、`config/*`、`ui/config`、`docs/部署说明.md`。

### 1.1 FPK 外层结构（tar.gz）

| 条目 | 类型 | mode | uid/gid | uname/gname | 内容来源 |
| --- | --- | --- | --- | --- | --- |
| `cmd/` | dir | 0755 | 0/0 | root/root | 目录项 |
| `config/` | dir | 0755 | 0/0 | root/root | 目录项 |
| `app.tgz` | file | 0644 | 0/0 | root/root | 载荷 tar.gz |
| `manifest` | file | 0644 | 0/0 | root/root | 按旧模板字段由仓库 `manifest` 生成 |
| `cmd/*` | file | 0755 | 0/0 | root/root | `cmd/` 文件逐个 LF 归一 |
| `config/*` | file | 0644 | 0/0 | root/root | `config/` 文件逐个 LF 归一 |
| `ICON.PNG` | file | 0644 | 0/0 | root/root | 官方 `icon.png` 字节 |
| `ICON_256.PNG` | file | 0644 | 0/0 | root/root | 官方 `icon.png` 字节 |
| `icon.png` | file | 0644 | 0/0 | root/root | 官方 `icon.png` 字节 |

输出文件名：`guangyapan-{version}-{x86_64|arm}.fpk`。

### 1.2 manifest 字段与架构映射

字段顺序固定：`appname, version, desc, arch, platform, maintainer, maintainer_url, distributor, distributor_url, display_name, desktop_uidir, desktop_applaunchname, service_port, source, reloadui, install_type, checkport, micro_app, disable_authorization_path, changelog`。

- `x86_64`：`platform="x86"`，`arch="x86_64"`，changelog 前缀 `[X86_64 架构] `。
- `arm`：`platform="arm"`，`arch="arm64 aarch64 arm"`，changelog 前缀 `[ARM 架构] `。
- 其余字段值取自仓库 `manifest`（当前为 `appname=guangyapan`、`version=1.2.19`、`service_port=8998`、`install_type=root`、`micro_app=true`、`disable_authorization_path=true` 等）；`changelog` 取仓库 `manifest` 的 `changelog=` 值并加架构前缀，缺失时沿用旧版兜底文案。
- 文本一律 LF，末尾带换行。
- 旧版 `build_fpk.py` 的 `desc` 等字段为硬编码模板，新版从仓库 `manifest` 读取；当前仓库两者逐字节一致（差分已验证）。若后续修改 `manifest`，新版会跟随，旧版不会——这是有意的单源化差异，须在发布前确认。

### 1.3 `app.tgz` 载荷约定

- 旧版/legacy 载荷共 49 个文件条目（无目录条目）：`guangyapan/*.py`（7）、根与 `guangyapan/` 的图标/静态资源、`cli.py`、`main.py`、`config.example.json`、`ui/config`、`ui/images/*`（7 个尺寸 × 3 命名 + 6 个特殊名 = 27）。
- mode：文件名以 `.py`/`.sh` 结尾或为 `main.py` 时为 0755，其余 0644；Rust profile 额外将 `guangyapan-rs` 设为 0755。
- uid/gid=0，uname/gname=`root`。
- 文本（`.py`/`.sh`/`main.py`/`ui/config`/`config/*`/`cmd/*`）做 LF 归一：`\r\n` 与独立 `\r` 都转为 `\n`，要求 UTF-8。
- `config.example.json`：解析 JSON 后将 5 个密钥字段（`access_token`、`refresh_token`、`sub`、`web_password_hash`、`web_session_secret`）置空，按 `indent=2, ensure_ascii=False` 重新序列化并加尾换行。
- **绝不打包 `config.json`**（载荷与仓库根目录、`guangyapan/config.json` 均忽略；工具内置拒绝断言）。

### 1.4 安装/启动/升级/卸载与进程停止约定

旧版脚本核对结论（已保留为 `packaging/rust/cmd/` 的无 Python 版本）：

- 目录解析优先级：`TRIM_APPDEST`/`TRIM_PKGVAR` → `/var/apps/guangyapan/{target,var}` → `/vol*/@appcenter/guangyapan`、`/vol*/@appdata/guangyapan` → `/usr/local/apps/@appdata/guangyapan` → `/vol1/...` 兜底。
- `install_callback`：创建 `guangyapan` 用户/组、建 `@appdata`、`config.json` 迁移（`.bak` → 旧 `TARGET_DIR` → `/vol*` 历史路径）或从 `config.example.json` 初始化、`chmod 600` 配置、目录/UI 权限与 `chown guangyapan:guangyapan`。
- `upgrade_init`：解包前备份/抢救配置到 `@appdata/config.json(.bak)`，`has_user_config` 识别有效配置，然后按精确进程匹配停止旧进程（`TERM` → `sleep 1` → `KILL`）。
- `upgrade_callback`：缺失 `config.json` 时从 `.bak` 恢复，重设权限与属主。
- `uninstall_init`：精确停止本安装服务进程、`systemctl stop guangyapan`；**不删除 `@appdata`**。
- `cmd/main`：`APP_PORT=8998`、`app.pid`/`info.log`、启动前 `>10MB` 日志轮转、PID 管理、15 秒端口探测、`start|stop|status|restart`；`status` 返回 0/3。
- 旧版 `install_callback`/`cmd/main`/`upgrade_callback` 会后台 `pip install oss2`、`cmd/main` 用 `python3 -c socket` 探测端口；Rust 版本**移除所有 Python/pip 调用**，端口探测改用 Bash `/dev/tcp/127.0.0.1/$port`。
- Rust 版本停止 `${TARGET_DIR}/guangyapan-rs` 真实服务进程（兼容旧 Python `main.py` 路径精确匹配，便于覆盖升级切换），并 `chmod 755 "${TARGET_DIR}/guangyapan-rs"`。

### 1.5 进程停止安全匹配（P1 修复：避免误杀验证器/同机其他进程）

背景：D1 packaging-ci 的 x86_64 smoke 失败（verifier exit 143），原因是旧 `cmd/main` 的 `pkill -9 -f "guangyapan-rs"` 把命令行参数含 `--binary .../guangyapan-rs` 的父验证进程一并匹配并杀死。现已改为精确匹配并移除广播式停止：

- 移除全部 `pkill -f` / `pkill -u -f main.py` 子串匹配与 `fuser -k 8998/tcp`（避免误杀仅参数含目标名或占用端口的无关进程）。
- `main`、`upgrade_init`、`uninstall_init` 共用同一套安全发现逻辑（各脚本内自包含，无外部依赖）：
  1. 先读 `${DATA_DIR}/app.pid`，校验为数字、非 `$$`/`$PPID`、存活，且满足服务身份校验才加入停止列表；
  2. 服务身份校验基于 `/proc/<pid>/exe` 精确等于 `${TARGET_DIR}/guangyapan-rs`（含解析后的真实路径与升级中被替换后的 ` (deleted)` 后缀）；对 shebang 脚本型服务，仅当解释器为 bash/sh/dash/zsh/env/py* 且 `/proc/<pid>/cmdline` 的 `argv[1]` 精确等于服务路径时才匹配，不扫描任意后续参数；
  3. fallback 扫描 `/proc/[0-9]*` 用同一精确校验补获 pidfile 缺失/过期的孤儿服务；无 procfs 环境退回 `pidfile + pgrep -x guangyapan-rs`（comm 精确名，不用 `-f`）；
  4. 旧 Python 服务仅在 `/proc/<pid>/exe` 为 `python*` 且 cmdline 中存在精确安装脚本路径（`${TARGET_DIR}/main.py`、`${DATA_DIR}/main.py`、`*/@appdata/guangyapan/main.py`、`*/@appcenter/guangyapan/main.py`、`/usr/local/apps/@appdata/guangyapan/main.py`、`/var/apps/guangyapan/*/main.py`）时停止。
- 因此命令行仅“出现”目标名/路径的启动器、验证器、同名其他目录进程、`exec -a` 伪造 argv[0] 的进程以及占用 8998 的无关监听都不会被误杀；真正由 `cmd/main` 启动的服务、孤儿服务与旧版 Python 服务仍可被停止。
- 9 个 `packaging/rust/cmd/*` 脚本统一补齐末尾单个 LF、LF-only（此前 9 个均缺末尾换行；b 报告 B12 观察项）。

## 2. 工具与用法

### 2.1 构建与入口

```sh
# 最小 POSIX 入口（自动离线构建零依赖 crate 后转发参数）
./packaging/build_fpk.sh version
./packaging/build_fpk.sh build --repo . --profile legacy-python --arch all --out-dir dist
./packaging/build_fpk.sh build --repo . --profile rust --arch x86_64 \
  --binary target/x86_64-unknown-linux-gnu/release/guangyapan-rs \
  --scripts packaging/rust/cmd --out-dir dist
```

也可直接调用二进制：

```sh
cargo build --release --offline --manifest-path packaging/fpk-packager/Cargo.toml
packaging/fpk-packager/target/release/fpk-packager build --help
```

`build` 选项：

| 选项 | 说明 |
| --- | --- |
| `--repo <dir>` | 仓库根（`manifest`、`icon.png`、`config/`、`ui/` 等） |
| `--profile legacy-python\|rust` | 必填；`legacy-python` 复刻旧载荷用于差分，`rust` 打包当前 Rust 构建产物 |
| `--arch x86_64\|arm\|all` | 默认 `all` |
| `--out-dir <dir>` | 输出目录，默认仓库根 |
| `--app-tgz-out <file>` | 额外写出内层 `app.tgz` 便于隔离差分 |
| `--work-dir <dir>` | 保留中间 `app.tgz`/`manifest` |
| `--binary <path>` | `rust` profile 必填：`guangyapan-rs` 构建产物 |
| `--scripts <dir>` | `rust` profile 生命周期脚本目录，默认 `<repo>/packaging/rust/cmd` |
| `--config-dir <dir>` | 覆盖 `config/` 输入目录 |

### 2.2 Rust profile 载荷布局

`app.tgz`：`guangyapan-rs`(0755)、`config.example.json`、`ui/config`、`ui/images/*`（27 项）、`icon.png`、`favicon.ico`。不包含任何 `.py`、`cli.py`、`main.py`、`guangyapan/` Python 包、`config.json`。外层 `manifest`/`cmd/*`/`config/*`/图标与 legacy 约定一致；本仓库不打包 `packaging/rust/cmd/` 之外的脚本。

### 2.3 已知实现取舍

- **gzip 为有效但未压缩的 stored block 实现**（RFC 1952 + DEFLATE BTYPE=00），避免引入外部 crate；包体积大于旧版 zlib 压缩结果（当前 fixture：外层 FPK 约 2.13MB vs 旧版约 1.07MB）。`gzip -t` / Python tarfile / GNU tar 1.35 均可正常读取。压缩是后续优化，不是本次已验证项。
- tar 采用 USTAR（旧版 Python 默认 PAX），固定 mtime=0，条目按路径排序，因此输出**可复现**（两次构建 SHA-256 完全一致）；mtime/PAX/gzip 头不参与差分契约。
- 新工具从 `manifest` 读取版本号（旧版硬编码 `VERSION="1.2.19"`）；当前仓库二者一致。

## 3. 验证

```sh
python -m unittest tests.packaging_parity.test_packaging_parity -v
python -m unittest tests.packaging_parity.test_lifecycle_stop -v
python -m tests.packaging_parity.run_parity
python -m tests.packaging_parity.run_negative_controls
```

结果摘要（脱敏，详见 `packaging/VERIFICATION.md`）：

- 隔离临时目录中，旧版 `build_fpk.py` 与 `legacy-python` profile 在 `x86_64`、`arm` 下：外层 18 项、内层 49 项，条目/类型/权限/属主/大小/内容 SHA-256/manifest **0 差异**；`manifest` 原始字节一致；写出的 `app.tgz` 与嵌入 FPK 的字节一致。
- CRLF 输入夹具（`cmd/main`、`cmd/install_callback`、`ui/config`、`guangyapan/ratelimit.py`、`config.example.json`、`manifest` 全部改为 CRLF）：旧新 0 差异，输出无 `\r`。
- Rust profile（合成二进制与真实本机构建产物 `guangyapan-rs.exe`）布局、权限、manifest、脚本无 Python 调用均通过。
- 差分断言负对照 12 项（漏外层/内层文件、改 cmd/载荷/app.tgz 权限、改属主、载荷/cmd 注入 CRLF、错 manifest 版本/平台/缺字段、多余条目）+ 打包器负对照 6 项（缺图标、缺载荷源、缺 `--binary`、二进制不存在、缺 `cmd/` 目录、正常基线）全部被捕获。

## 4. 未验证项（不得宣称可上线）

- Linux 环境下用本工具实际构建 ELF 版 `guangyapan-rs`（含 `aarch64-unknown-linux-gnu` 交叉产物）并打包：仅在 Windows 工作区用本机 PE 产物做了布局验证。
- 产物在真实 fnOS 上的安装/升级/回滚/卸载：`cmd/*` 的 `bash /dev/tcp` 探测、`useradd`、`chown`、`systemctl`、`/proc` 进程匹配在 fnOS 实机及 Linux CI smoke（ELF 版 `cmd/main start/status/stop`）均尚未执行；只在本机 Git Bash + 编译产物/模拟服务下做隔离验证。
- `ui/config` 在 fnOS 桌面（微应用窗口）对 `guangyapan-rs` 的启动效果；Rust 核心当前 `src/main.rs` 绑定 `127.0.0.1` 而非 `0.0.0.0`，本任务未改核心，打包产物会如实携带该行为。
- 旧版 `verify_frontend_javascript()` 的 node 语法门禁未纳入新打包器（Rust 核心不内嵌 `web_server.py`；若保留 Python profile 发布，仍须在调用方执行该门禁）。
- 未在 CI 中接入新测试（按要求未改 CI），未推送 GitHub、未发布 Release、未触碰 NAS。
