# Opt70 · RX 7900 XTX

[2026-12-15 实机结果与 Opt69 对照](https://github.com/caozhenxiong/LarpCity-RX7900XTX/blob/rx7900xtx/opt70/rx7900xtx/opt70/results-2026-12-15.md) · [可复算数据](https://github.com/caozhenxiong/LarpCity-RX7900XTX/tree/rx7900xtx/opt70/rx7900xtx/opt70/data-2026-12-15/) · [校验脚本](https://github.com/caozhenxiong/LarpCity-RX7900XTX/blob/rx7900xtx/opt70/rx7900xtx/opt70/verify_results.py)

基于 Opt69 的独立运行时实验。保留 4K、HDR、FSR 4.1.2 质量档、60 FPS 上限、5 个工作线程和 1024 MiB 纹理缓存上限。原有显存和系统提交余量保护继续生效。内置插帧关闭，不调用小黄鸭。使用自己的 data、cache、bin 和日志目录，不覆盖 Opt69。程序只在已支持的硬件及依赖开关满足时启用实验。

## 首次验证

直接运行 Diagnose-Opt70.cmd 一次。沿用上次存档和路线，先经过流送密集区，中段去密集建筑区，五分钟后再重复一次关键场景，总计 7 至 9 分钟。不要切画质，正常退出后等脚本完成输出。在 logs 目录读取 play-Opt70-Diagnose.opt70.md 与 opt67、opt69 报告。Recover-Opt70.cmd 可尝试恢复中断场次的内部日志。恢复记录不计分。

## 改动及证据

- pso70 控制原生图形管线优先预建。实际绘制请求仍先执行。对已知完整键按历史最高等待耗时排队，每次最多 24 个。内存保护解除后，因压力延期的键各有一次补排机会。首次遇到且尚未具备必要状态的对象仍走原路径。已编译的磁盘缓存不能保证原生对象已经驻留。
- 两组共享同一份历史。新增 Opt69 参考日志及最近三份默认场次，优先近期路线。单次至少 250 ms 的等待可入选。同帧多个键各至少 50 ms，等待区间并集达到 250 ms 时也可入选。Opt70 用单调时钟，旧 Opt65 用日志 UTC 时间近似结束点，仅供排名。新旧记录不重复计算。events70、pso70 与 stalls70 区分实际排队、驱动创建、首用、等待与帧内并集。每种细节事件限 4096 条。
- texture70 控制提交范围内的临时引用、分配尺寸和视图处理。保留原有上传、复制、同步、槽位代际、描述符写和回收条件。texture70.csv 给出每窗计数和每帧时间。比较同负载时另查管线长等待。
- probe70 只在内部诊断时生效。clocks70.csv 对齐两队列校准点，并检查向两侧移动时钟后重叠是否仍为零。偏移量仅为实测敏感性参考。队列等待次数不等于等待时长。water70.csv 以同窗、同程序交替对比抓取实际参数与只计时，保留零工作量的有效时间样本。后者没有 XYZ，不能据此算每组成本。原 water69.csv 只保留非空有效配对。
- 本轮没有替换着色器或改变精度、分段与渲染尺寸。延续 [已有离线分析](https://github.com/caozhenxiong/LarpCity-RX7900XTX/blob/rx7900xtx/opt70/rx7900xtx/opt69/isa/README.md)。下一步依据同等负载和真实硬件数据挑选单一候选，并验证输出一致性。

## 启动与对照

Play-Opt70.cmd 为无详细 GPU 捕获的日常模式。两种入口都支持 -NoPso70、-NoTexture70、-NoProbe70 独立回退。-Opt69Baseline 在同一二进制和新名单下关闭三项功能，不等同于原 Opt69。-CheckOnly 检查目录、清单、开关、名单和监控，不启动游戏。Launch-Opt70.ps1 -WarmOnly 仅执行离线缓存预热，可加 -Diagnose。

正式对照与单次诊断分开。用 Play-Opt70.cmd -FreezeHints 固定当前名单和历史，再按 A、B、B、A 各跑一次同一路线。A 用 Play-Opt70.cmd -FrozenTrial -Opt69Baseline，B 用 Play-Opt70.cmd -FrozenTrial。每轮使用独立存档副本。将按时间排序的四个日志前缀交给 checks/Compare-ABBA.py --trial opt70，结束后用 Play-Opt70.cmd -ThawHints。此对照测量预建和提交优化的合并效果，学习名单的变化不计入两组差异。需要单独归因时另做单项对照。

## 可选 AMD 抓取

默认 Diagnose 与 Play 都不启动 AMD 面板。仅对独立诊断场次使用 Diagnose-Opt70.cmd -AmdProfile Timeline -Band High。可选 Low 或 High。Counters 与 Instructions 是单独的配置，三者只启用一种，使用低 SQTT 缓冲。需要经过验证的本地 AMD 工具、唯一目标进程和连续合格窗口。调用工具本身就可能改变时间线。

发出请求前检查相邻两次系统提交余量均至少 4096 MiB，间隔 0.5 至 2.5 秒，下降速度每秒不超过 512 MiB。缺测或不达标则跳过该窗口。保护线来自 Opt69 风险估计，无法保证抓取成功。amd70.csv 记录请求、跳过原因、工具返回码、传输进度与文件状态。仅有文件仍需在 RGP 中验证。Windows 1455 或提交失败的场次禁止计分。不调整系统页面文件。

若停止使用本实验，直接使用原 Opt69 包。待正式对照确认收益后保留有收益的路径，撤掉无效路径、临时开关与探针。

## 部署前的离线验收

本地 RX 7900 XTX 通过 734 项 Rust 测试和 74 项 Python 测试，另运行 10 次独立设备测试，含新旧纹理路径真实读回、双队列时间戳、水面控制样本与复用。该阶段仅验证功能，随后完成的实机测试见本页顶部链接。

Opt69 实际日志回放识别 14 个单次长等待键和 8 个满足连续等待筛选条件的附加键。按 24 项预算补入历史键。固定名单下同一二进制的两种模式均通过离线预热，清单匹配 89599 项，优先键 24 项驻留，新增管线和着色器缓存未命中均为 0。沿用已有的 6 个 AMD 兼容性跳过项。驻留仅代表各自预热进程中的状态。

Test-Capture70.ps1 可用 -ReplayStem 指定上轮 Diagnose 日志前缀。复现第 48 窗的低余量并验证跳过请求，另用模拟进程校验传输中断和返回码。没有启动外部分析工具。实机测试也保持了外部抓取关闭，硬件计数器仍待采集。
