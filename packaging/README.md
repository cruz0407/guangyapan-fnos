# P1 打包器迁移：`packaging/`（Rust 打包核心 + 无 Python 生命周期脚本）

本目录是 FPK 打包器的独立替代实现，不改动现有 Rust 核心、旧版 `build_fpk.py` / `cli.py` / `cmd/` / `config/`、CI 与 `manifest`。工具本身不依赖 Python 运行时：`packaging/fpk-packager` 是零外部 crate（仅 `std`）的 Rust 二进制，`packaging/build_fpk.sh` 是最小 POSIX 入口。

> 状态：**Rust 版 1.4.5 正式发布打包器；`packaging/rust/manifest` 与 `packaging/rust/ui/config` 定义正式套件身份（`guangyapan-rust` / 1.4.5 / 8999），打包与发布由 `packaging-ci.yml` 与 `release.yml` 门禁覆盖。**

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
- 旧版 `legacy-python` profile 字段值取自仓库 `manifest`（`appname=guangyapan`、`version=1.2.19`、`service_port=8998`，旧 Python 包保持不变）；Rust profile 从独立 `packaging/rust/manifest` 读取全部字段（`appname=guangyapan-rust`、`version=1.4.5`、`service_port=8999`、`desktop_applaunchname=guangyapan-rust.Application`），并与旧 Python 包并存互不覆盖。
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
# D47：构建 Rust 服务二进制时自动读取 packaging/rust/manifest 的 version
# 并注入 GYP_RUNTIME_VERSION（额外的 cargo 参数如 --target/--offline 原样转发）
./packaging/build_fpk.sh build-rust --offline
./packaging/build_fpk.sh build-rust --target x86_64-unknown-linux-gnu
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

`app.tgz`：`guangyapan-rs`(0755)、`config.example.json`、`ui/config`（来自 `packaging/rust/ui/config`，入口为 `guangyapan-rust.Application`，端口 8999）、`ui/images/*`（27 项；D28 起 Rust profile 的 16/32/48/64/128/256/512 使用仓库多分辨率图标 `guangyapan/icon-{size}.png`/`ui/images/*`，6 个 `{0}` 特殊别名仍用官方 `icon.png`，与已安装 Python 版一致）、`icon.png`、`favicon.ico`。不包含任何 `.py`、`cli.py`、`main.py`、`guangyapan/` Python 包、`config.json`。外层 `manifest` 来自 `packaging/rust/manifest`，`cmd/*` 来自 `packaging/rust/cmd/`（已切换到 `guangyapan-rust` appid、默认 `APP_PORT=8999`，支持 `APP_PORT` 环境变量覆盖）；不打包旧版 `cmd/`、`config/` 之外的脚本。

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

## 3.1 D25：Rust 正式版独立身份、端口与绑定

- **独立身份**：`packaging/rust/manifest` 使用 `appname="guangyapan-rust"`（3–32 位小写合法 appid，带 `rust` 标识）、`version="1.4.5"`（高于旧版 1.2.19，符合 fnOS `1.0.0` / `2.1.3-beta` 版本格式）、`service_port="8999"`、`desktop_applaunchname="guangyapan-rust.Application"`，`ui/config` 入口与端口同步。安装目录/数据目录解析为 `/var/apps/guangyapan-rust`、`/vol*/@appdata/guangyapan-rust`，用户/组为 `guangyapan-rust`；不触碰旧 Python 包 `guangyapan` 的 `@appdata/@appcenter`、`systemctl stop guangyapan` 或旧 `main.py` 进程。
- **端口与旧配置兼容**：`packaging/rust/cmd/main` 默认 `APP_PORT=${APP_PORT:-8999}` 并导出 `PORT` 给二进制（二进制 CLI/配置默认端口仍保持 8998 以维持 a422a06 旧版 CLI 契约；Rust 包通过生命周期环境变量使用 8999）。`config.json` 字段结构保持与旧版兼容，旧配置可手动复制到新的 `@appdata/guangyapan-rust/config.json`，不会写回旧目录。`BIND_ADDR` 可覆盖监听地址（见下）。
- **监听地址**：Rust 服务默认绑定 `0.0.0.0`（与旧 Python `run_server` 一致，飞牛桌面/手机/局域网浏览器可访问），`BIND_ADDR=127.0.0.1` 可显式覆盖为本机地址用于隔离验证；不新增任何关闭鉴权/TLS 的开关，Web 密码/Cookie 会话与 cloud/version 的 rustls 证书校验保持原行为。
- **构建/CI 门禁**：`package-verify` 保留 Rust 1.97.1 与 arm64 交叉工具链，运行在 `ubuntu-22.04`（glibc 2.35；arm64 交叉 libc 同代）确保产物 `GLIBC<=2.36`；新增 `tests/packaging_ci/check_glibc.py` 通过 `readelf --version-info`/`objdump -T` 检查构建二进制与 FPK 内 `guangyapan-rs` 的最大 GLIBC 版本 <= 2.36；新增 Debian 12 容器冒烟 `tests/packaging_ci/debian12_smoke.sh`（x86_64 原生、arm64 经 QEMU）验证二进制执行、FPK 解包/启动/停止、`0.0.0.0` 监听与容器 LAN IP 可达、`BIND_ADDR=127.0.0.1` 本机地址覆盖，以及旧 `@appdata/guangyapan` 哨兵不被修改。

## 3.2 D47：Rust 包运行版本统一为 manifest 版本（当前 `1.4.5`）

- **构建注入（优先）**：`packaging/build_fpk.sh build-rust` 从 `packaging/rust/manifest` 读取 `version`，以 `GYP_RUNTIME_VERSION` 编译 `guangyapan-rs`；`.github/workflows/packaging-ci.yml` 的 `package-verify` 构建步骤改用该入口。二进制通过 `option_env!("GYP_RUNTIME_VERSION")` 固化版本，打包产物无需依赖运行环境变量。
- **运行时回落**：若构建时未注入，二进制首次读取并缓存进程环境 `GYP_RUNTIME_VERSION`（构建注入始终优先）；二者均缺失时保持旧契约默认 `1.2.19`。旧版 Python 归档（`guangyapan/1.2.19/8998`）不受影响。
- **用户可见版本**：CLI `--version`、启动日志初始化行、`GET /api/settings.version`、`GET /api/version/check` 的 `current_version`/失败时 `latest_version`/`has_update` 比较、联动 `GET /api/integration/health.version` 均使用运行 profile 版本；启动日志不再同时显示旧版 1.2.19。
- **版本比较**：`parse_version` 保留旧版数字分段顺序（如 `1.2.19 < 1.2.19.0`），并正确处理 `1.3.2-rc.1` 这类 semver 预发布后缀（低于正式 `1.3.2`、高于 `1.2.19`，构建元数据 `+` 忽略），因此任意预发布运行包面对 GitHub `v1.2.19` 不会误报更新或降级。
- **打包产物验证**：`tests/packaging_ci/verify_fpk.py --smoke-start`（同架构宿主）与 `tests/packaging_ci/debian12_smoke.sh`（Debian 12 容器 / arm64 QEMU）执行打包二进制 `--version`、启动日志初始化行与 `/api/settings` 版本断言，要求等于 FPK manifest 版本且不出现旧版 1.2.19。`tests/audit_fix_d47` 提供运行期端到端回归。

## 4. 发布校验与运行边界

- Linux 产物构建：`packaging-ci.yml` 在 `ubuntu-22.04` 为 `x86_64-unknown-linux-gnu` 与 `aarch64-unknown-linux-gnu` 构建真实 ELF 二进制，并用 `tests/packaging_ci/verify_fpk.py --smoke-start` 与 `debian:12` 容器冒烟校验 FPK 布局、启停、监听与运行版本。
- 兼容性门禁：`tests/packaging_ci/check_glibc.py --max 2.36` 检查二进制及 FPK 载荷内 `guangyapan-rs` 的 GLIBC 符号版本（Debian 12 兼容）；`packaging-ci.yml` 与 `release.yml` 均复用该门禁。
- 生命周期与身份：`packaging/rust/cmd/*` 使用独立 appid `guangyapan-rust`、端口 `8999` 与精确进程匹配，不修改旧 Python 包 `@appdata/@appcenter/guangyapan`；`tests/packaging_ci/test_deploy_compat.py` 与 `tests/packaging_ci/test_verify_fpk.py` 持续回归。
- Rust Web 前端已内嵌于二进制静态资源（新版 `assets/web-next/` 为默认根入口，界面与交互完整对齐旧版官方 UI；旧版 `assets/web/` 仅作隐藏回退），构建时由 `cargo test --locked` 与静态资源哈希/入口契约断言校验；旧版 Python 的 `verify_frontend_javascript()` 仍保留于 legacy-python 发布路径。
- 正式发布由 `.github/workflows/release.yml` 在合并到 `main` 时自动触发（并保留 `workflow_dispatch` 手动触发）：只读 `check` 守卫后，`web-contract` 仅做同 SHA 提交快照快速校验（`npm ci` + `npm run verify`），`build` 以 x86_64/arm 双架构矩阵并行构建并验证两份 FPK，`publish` 下载 artifact、生成 `SHA256SUMS.txt` 并发布到 GitHub Releases；发布前由 `.github/scripts/check_release_version.py` 检查目标 tag/Release 与版本号：push 到 `main` 时，manifest 版本已递增且对应 tag/Release 不存在则自动创建新 tag/Release，该版本 Release 已存在或版本未递增则跳过并成功结束（普通未递增推送不失败），tag 已存在但缺少对应 Release 则明确失败并提示人工处理；手动触发仍严格校验，已有 tag/Release 或未递增直接失败；工作流只创建新版本 Release，绝不覆盖已有版本资产或正文，也不复用/移动已发布 tag。
- **发布规则**：每次对外发布（含修复与特性交付）必须先在 `packaging/rust/manifest` 递增版本号（如 `1.4.4` → `1.4.5`），同步更新 `packaging/rust/ui/config`、`RELEASE_NOTES.md` 对应版本小节与产物名（`guangyapan-<version>-x86_64.fpk` / `guangyapan-<version>-arm.fpk`），再创建新的 tag/Release；禁止复用或移动已发布 tag，禁止覆盖已有 Release 资产或正文。合并到 `main` 时工作流会自动判定：已递增且 tag/Release 不存在则自动创建新版本 Release，已发布或未递增则跳过并成功结束，tag 已存在但缺少 Release 则失败并提示人工处理。应用内「检查更新」按版本号比较 GitHub `/releases/latest`，因此递增版本号并发布新 Release 是更新提示生效的前提。
