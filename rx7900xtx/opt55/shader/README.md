# Opt54 GPU 计时与 Opt55 RDNA 3 渲染路径

## 读取数据

用诊断启动器采样。平时的性能测试不插入 GPU 时间戳，两个报表只有表头是预期行为。已有日志可以用以下命令重新生成报表。

~~~powershell
& .\checks\Measure-Opt55Shaders.ps1 -Stem (Join-Path $PWD 'logs\play-Opt55-Diagnose')
~~~

把示例中的文件前缀换成实际运行的日志名，去掉末尾的 `.log`。

* `*.gpu55.csv` 按窗口、队列、阶段 ID、PSO 和着色器联合统计。每个窗口每条队列最多维护 4,096 个组合，输出耗时最高的 96 个，另保留各阶段前两项。未输出组合的每帧合计见 tailMsPerFrame，超出容量的区间数见 overflow。PSO 序号仅在一个窗口和一条队列内有效，0 表示未关联直接命令。日志不写入对象地址。
* `*.shader55.csv` 对 Opt47 的 11 个和 Opt55 的 2 个计算程序独立计数，关闭变体后也可以追踪其原始着色器。这一表不受前述排名和容量限制。selection 表示运行时是否观察到选择记录，预热时选中也可能没有实际执行。
* msPerFrame 是该队列已完成工作区间的 GPU 时间除以窗口帧数。多个队列可能重叠。图形路径以最后一个可识别阶段的程序为索引，耗时包含该管线的其他阶段及区间内的额外工作。两个表共享时间戳，不能加总。
* stretches 是连续计时区间数。draws、dispatches、mesh、indirect 是关联到该区间的直接绘制、直接计算、网格调度和间接命令调用次数。indirect 仅统计 ExecuteIndirect 调用，实际执行条数及其组数未知。groups 汇总直接调度的组数。shape 给出直接调度的组网格维度，多种维度记为 mixed。绑定后被其他工作切换了计时标记的调用不强行归属。
* 正式对照只使用完整窗口。partial 表示过渡或仅部分采样，incomplete 表示采样不全，overflow 表示联合统计已超限。no_stretch 表示在该队列可用的样本中没有该程序的计时区间。没有样本的运行不能记为零耗时。

## Opt55 具体变化

对存在空洞的输入布局，比较 D3D12 实际布局的槽位掩码和同一命令列表当前已知的绑定。只有布局读取的槽位需要改动时才发出顶点缓冲区绑定，写入区间的内部空洞仍按原逻辑设置空视图。新列表、状态失效和未知槽位沿用原有初始化。所有活跃槽位的资源刷新、保持引用及用途记录仍执行。日志 Opt55 vertex 给出相对旧范围额外省去的绑定和槽数。单测覆盖切换布局、活跃槽置空、重置以及 4,096 组模拟重放。

Opt47 运行得到 556 个有效重负载 GPU 采样帧。扣除已有替换后，有两个上榜计算程序通过此前的等价性和静态 ISA 筛选。二者上榜的区间合计约 0.04755 ms/帧，只能覆盖很少一部分工作。离线结果无法确定实际帧率是否提高。

| 程序 | 上榜毫秒/帧 | 原 ISA 字节 | 新 ISA 字节 | 减少 s_min_u32 | 减少 s_delay_alu |
|---|---:|---:|---:|---:|---:|
| 117143a278e9a631 | 0.02293 | 16,460 | 16,320 | 15 | 5 |
| b22a16a178976e1b | 0.02462 | 13,240 | 13,136 | 11 | 4 |

两对 DXIL 通过 Windows SDK 验证器校验。复用 Opt47 的地址范围证明，只消除输入已知不越界的整数限幅。其余 IR、容器元数据和翻译接口一致。AMD RGA 2.15 对 gfx1100 重新编译后，两侧均为 wave64，VGPR、SGPR、LDS、scratch 不变，其余指令种类计数相同。保留适配器、描述符布局、原始与替换 BLAKE3 完整摘要检查。切换 Opt55 影响本组替换的预热标识，做对照时两组都要先预热。

## 私有离线复核

在仓库根目录执行。需要本地 Opt38 翻译导出、隔离的接口测试程序、AMD RGA、Windows SDK、Opt47 的缓存与 GPU 报表。使用新输出目录，禁止提交程序二进制及资源文件。

~~~powershell
python -B rx7900xtx/opt47/shader/test_audit.py
python -B rx7900xtx/opt55/shader/audit.py --out rx7900xtx/local/opt55/recheck
Get-FileHash rx7900xtx/local/opt55/recheck/pairs55.rs, crates/larp-gpu/src/shader_replace/opt38/pairs55.rs
~~~

同一份样本应得到相同的摘要表。安装只取已审计的 approved 目录里的两个文件，放在私有运行目录的 bin/shader-replace/opt55 下。
