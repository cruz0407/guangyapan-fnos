# HDD 相邻 Range 窗口与单流自动判定（v1.3.41）

自 v1.3.41 起随正式版发布：默认（未设置 `GUANGYAPAN_HDD_ORDERED`）先顺序单流，仅在下方门槛与配对增益均满足时才把本次任务升为有界四读单写者窗口，条件变差即回到单流尾部。

## 路由与覆盖

调度器构造时读 `GUANGYAPAN_HDD_ORDERED`：`0` 保留基线，`1` 强制旧实验窗口，未设置或其他值使用自动判定。改值后重启。库 `fetch_to_part` 由 `PartOptions.ordered_reads` 强制、`disable_adaptive_reads` 禁用自动；直接调用低层 `fetch_segmented` 不能绕过窗口准入。覆盖不改变手动 1–16、SSD/Unknown、谨慎来源提示 2、小文件和进程票数。已有 v2 按原表补缺，不重新分片；普通前缀从原偏移单流恢复，不再探测。强制路径从头按 v2 窗口运行，可能严重退化，仅用于 A/B。

## 单流 → 一次双读试验 → 顺序窗口 → 单流尾部

1. **单流**。仅自动、确认单旋转盘、新任务、无来源提示、已知 ≥256 MiB、200 长度匹配、有强 ETag 或调用方保证最终 MD5，且已配置 8–128 MiB/s 才观察。成功 GET 发出至响应头（不含准入排队）≤35 ms，无来源拒绝恢复压力。该值包含服务器处理，不是 TCP RTT。无限速、快源及未知证据不为探测另发请求。
2. **筛选**。连续两个 ≥1 s 窗口按实际写进度测量；首批 ≤300 ms，两窗均 5 MiB/s 至限速 70%，速度差 ≤首窗 20%；等待共享写令牌 ≤窗长 1/8。写入与 flush 耗时折算能力须 ≥目标 1.25 倍，无单批 >80 ms。任一失败或限速变化即退出，整次尝试不再升级。剩余须 ≥64 MiB，批量上限 ≤2 MiB，非阻塞取得进程窗口票后原句柄 flush + sync_data 须 ≤80 ms。页缓存可使估算偏乐观，这不是硬盘硬件测速。
3. **双读证据**。保留原 200 流，读下一块的同时只发一个相邻 2 MiB GET。必须满足唯一 206/精确范围/长度/表示验证、低延迟、无压力，扣掉已缓存字节后两路合计速度 ≥单流第二窗 1.30 倍。整体慢源无法由单流观测唯一识别，所以允许一次可丢弃的试读。未通过时继续原响应，保留原响应跨块余量。通过后释放原响应，写完这两个块再次检查盘服务余量后才开四读。TCP 已预取的重叠尾部可能重传，绝不重复写。
4. **窗口**。四个读取中/待写结果 + 一个排写块，每块 ≤2 MiB，应用正文 ≤10 MiB/票，进程两票；不含 HTTP chunk、分配器、系统缓存与取消中的对象。重排阻塞即停补。独立共享预读日历控制实验读块，所有写仍共用原 GCRA。沿用原文件句柄、成功写进度、最终同步与发布；不预分配、不新建 sidecar、不复制历史字节。暂停或失败后只有实际文件连续前缀可续。D90 开启时 `orderedReadersPeak` 表示已验证响应头的并行正文峰值，1 也可能仅是试读；不是 TCP 连接总数。
5. **收口**。拒绝、头延迟 >35 ms、限速变更、写批 >80 ms、每 ≥1.5 s 窗口增益不足 12% 或写服务占比 >85% 时停止补货，排空已分配块后对剩余尾部发一个精确 Range，不再升级。无效响应、短正文或不可恢复拒绝不拼接，走错误/同步路径；后续 429/503 的连续前缀还要求原始收据、当前身份与已报告长度相符。I/O 失败不把未确认落盘的数据作为断点。原 v1/v2、活动删除、最终 MD5 和发布规则不变。

## 取舍与验证

不采用跨 GiB 大段交错、全文件位图、临时溢写、读后搬移或盲目扩连接。每 GiB 约 512 GET，慢头、服务器频控和长 RTT 成本真实存在；200 ms 时四读的理想上界也仅 40 MiB/s。单流已接近限速时没有这样的收益空间。45000/50000 KiB/s 为 43.945/48.828 MiB/s；不要用速度显示替代成功写统计。

隔离运行 `cargo test --offline --locked --lib auto_dispatch_probe -- --ignored --nocapture`。`AUTO_STORAGE=rotational AUTO_MIB=640 AUTO_KIB=45000 AUTO_PACE=100 AUTO_DISK_SEQ_MIB=70 AUTO_DISK_JUMP_MIB=34 AUTO_DISK_CACHE_MIB=8 EXPECT_HDD=upgrade`；每连接每 MiB 等待 100/40/0 ms，`AUTO_RTT=200`、不限速或快源应为 `EXPECT_HDD=single`。另测 `AUTO_SCENARIO=first/no_tag/pilot429/shared/late_rtt/hot/late_disk/short/late503/pause/pattern`（逐项），`AUTO_SYNC=120`，`AUTO_WRITE=32`。调度器单独运行 `cargo test --offline --locked --bin guangyapan-rs adaptive_hdd_queue -- --ignored --nocapture`。回环与逻辑写计数不能代替实际 Linux NAS、Btrfs 物理写放大与掉电验证。
