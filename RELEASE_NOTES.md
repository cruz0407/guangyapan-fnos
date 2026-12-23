## 光鸭网盘 fnOS 原生适配版 v1.3.0（Rust 正式版）

`v1.3.0` 是光鸭网盘 fnOS 套件的 Rust 正式版：以单一 Rust 二进制 `guangyapan-rs` 交付，套件标识 `guangyapan-rust`，默认端口 `8999`，面向 Debian 12（GLIBC <= 2.36）构建，支持 x86_64 与 ARM/ARM64（RK3588 / RK3568 / 斐讯 N1 等）双架构。

### 核心特性

- **网盘浏览与管理**：官方 OAuth 设备扫码登录、短信登录、Token 导入与登出；文件/文件夹分页浏览、分类筛选与搜索、新建文件夹、移动、删除、回收站恢复/彻底删除/清空、云添加磁链/BT `.torrent`/HTTP 直链与离线任务暂停/继续/重试/清理记录。
- **官方 Skill 协议上传下载**：下载携带 `requestId` 获取直链，支持 `Range` 断点续传、`Content-Range` 严格校验、`.part` 临时文件与身份校验、大小/MD5 校验以及硬链接/排他复制原子发布；上传支持迅雷哈希秒传与 STS 签名 OSS 物理上传（整对象 PUT / 分片上传 / abort / 云端确认）。
- **多连接 Range 分片下载**：`download_connections` 支持 `0` 自动（大文件默认 4 连接）、`1` 单连接、`2..16` 手动连接数；实测分段并发、缺失区间续传与损坏 `.segmeta` 安全回退。
- **全局限速与动态并发**：下载/上传独立共享令牌桶，所有并发任务合计限速、运行中调整即时生效；`max_concurrent_downloads`（1..16）保存后立即调度补位；`download_buffer_kb`（64 KiB..8 MiB，默认 512 KiB）控制限速下载单批缓冲上限。
- **批量下载与批量删除**：多选文件/文件夹递归批量下载并保留目录结构，下载任务支持取消、重试、删除与同步清理本地文件；批量删除/移动与回收站管理。
- **STRM 影视库与 302 直连网关**：扫描网盘目录生成 `.strm` 映射、同步外挂字幕/元数据，动态 302 重定向网关与直链缓存，支持定时/增量同步、总开关与清理已生成 STRM，适配飞牛影视、Emby、Jellyfin、Infuse、PotPlayer。
- **通用联动下载接口（外部调度器）**：`/api/integration/*` 作业接口默认关闭，独立 `X-Integration-Token`、令牌哈希、目录白名单、持久化作业、幂等提交、失败重试、半成品隔离与重启对账。
- **Web 访问密码与安全**：`PBKDF2-HMAC-SHA256` 加盐密码哈希、HMAC 会话、Cookie/Header 双轨认证、登录暴破限流；STRM 播放链路保持免密直连。
- **日志中心与设置**：下载传输、云端离线、STRM 同步、系统服务等分类日志、级别筛选、关键词搜索、导出 TXT 与轮转归档；设置页集中管理下载目录、并发数、连接数、限速、缓冲、STRM 与 Web 密码。
- **CLI 工具**：`guangyapan-rs` 提供 `server`（默认）、`list`、`download`、`magnet`、`torrent`、`tasks`、`upload`、`mkdir` 命令。

### 📦 安装包

- **Intel / AMD x86_64**: `guangyapan-1.3.0-x86_64.fpk`
- **ARM / ARM64 (斐讯 N1 / RK3588 / RK3568 等)**: `guangyapan-1.3.0-arm.fpk`
- **校验文件**: `SHA256SUMS.txt`

安装后可在飞牛桌面图标打开微应用窗口，或在浏览器访问 `http://<NAS_IP>:8999`。数据与配置保存在 `/vol1/@appdata/guangyapan-rust/config.json`（升级自动保留）。
