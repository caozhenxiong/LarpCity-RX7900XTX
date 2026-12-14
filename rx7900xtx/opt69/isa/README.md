# Opt69 · RX 7900 XTX 编译器离线基线

Opt67 这次 Diagnose 有 8 个 GPU 窗口，共 1,084 帧。按主队列各计算程序进入排名的区间总时间排序，选出每个窗口都有记录的前 12 个。这个筛选会跳过只出现在部分窗口的热点。排名区间可以含其它工作，不能当作独立指令执行时间或可节省帧时间。

## 两条水面程序和一条高寄存器用量的光照程序

| 着色器 | 基线 | 每帧入榜区间 | 线程组 | ISA Wave | VGPR 峰值活跃 / 申请 / 分配 | SGPR | LDS 字节 | ISA 字节 |
| --- | --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 915ed81ea580a276 | Opt24 | 0.529 ms | 32×1×1 | 32 | 139 / 144 / 144 | 103 | 0 | 50,340 |
| 8bbcbda6008eaa37 | 原译 | 0.376 ms | 8×4×1 | 32 | 139 / 144 / 144 | 96 | 0 | 45,332 |
| a53a7977fe762268 | 原译 | 0.185 ms | 64×1×1 | 64 | 242 / 248 / 252 | 103 | 512 | 371,584 |

12 个程序的 RGA 静态统计均为 0 scratch、0 VGPR/SGPR spill。两条水面程序的静态活跃寄存器峰值相同。后续编译器实验可以优先研究高峰区间内的临时值存活范围，再核对编译结果是否跨过分配粒度。RGA 的静态存活分析无法测量实机 occupancy、缓存命中率或着色器耗时。

[7 对同接口复测](comparisons.csv)中的旧优化将这 7 个程序的 ISA 合计从 367,996 缩至 362,732 字节，申请的 VGPR、SGPR 数均未变化。其中 915e 的原译为 50,952 字节，Opt24 为 50,340 字节。这些变体在 Opt67 已经生效。Opt69 本次只做离线复核和候选比较，未启用新代码替换。

[推断根签名复测](inferred.csv)用相同 DXIL 运行旧版 Compare-Isa。915e 得到 49,024 字节和 100 SGPR，8bbc 得到 44,856 字节和 102 SGPR。旧签名按反汇编推断，把 t252 当成根描述符，静态采样器也依赖推断。新基线依据 VSH1 重建 t252 单项描述符表、参数次序、易变标志及具体采样器。不同签名产生的差异不能计作编译优化。

## 可核实的范围

- [baseline.csv](baseline.csv) 的 `shader` 是客体哈希前 16 位，`guest_blake3` 是完整容器哈希。采集时只从本地 Opt67 创建记录复制目标容器，用 Opt67 的 `warm_opt03_catalog` 在空目录复译。12 条相同缓存键下的 VSH1 文件都与原缓存逐字节相同。原译 DXIL 和 HostShader 接口摘要分别保存在 `translated_blake3` 和 `translated_interface_blake3`。
- `dxil_blake3` 对应分析用代码。`active_pair` 共 7 条，Opt67 有明确的 active 记录，原译和替换都与代码清单完整摘要相符。`cache_replay` 共 3 条，8bbc、2dc3、a53a 的缓存一致，本地没有替换文件。`logged_prefix` 共 2 条，6d7f 和 f22a 依据通用替换日志中的文件名、大小、保留摘要标志和 BLAKE3 前 16 位匹配。后两类没有 Opt67 当次运行的完整代码摘要。
- 关联 Opt69 运行日志应同时匹配 `shader` 和完整 `dxil_blake3`。匹配成功只能确认代码身份。根签名由缓存和结构视图侧文件重建，通过 DXC 的根签名验证。未捕获实际运行时序列化的根签名或驱动内部 PSO。
- `dxil_wave` 是 DXIL 请求。`unconstrained` 表示未限定。`wave` 读取 gfx1100 反汇编的版本指令。RGA 统计表的 WAVEFRONT_SIZE 在这次 DX12 输出中为 0，不能据此推断 Wave。机器码摘要采用 Opt13 Report-Isa 对反汇编机器字的同一算法，长度使用 RGA 的 ISA_SIZE。
- [liveness.csv](liveness.csv) 中 `active` 是所选代码，`translated` 是同接口原译。峰值和分配量取自 RGA --livereg。行数按静态输出计。两条通用替换使用结构视图侧文件，接口与普通翻译不同，未强行组成对照。
- 对照表的差值为对照代码减去所选基线，正值代表对照代码数值较大。候选必须通过同一个根签名的 DXC 验证、相同的 DXIL 反射接口与非代码容器块检查。对照结果仍需单独验证数据流等价性、HostShader 元数据、画面和实际 GPU 时间。脚本没有部署逻辑。

## 复现

在仓库根目录使用 PowerShell 7 和 Python 3。需要旁边的 Opt67 本地安装、原始 Diagnose 日志及 gpu55.csv，以及独立的 Opt69 目录下的 checks/validation。原有测试程序已单独保存在忽略目录的 tools 子目录。复译用的短期缓存建在 checks/validation 下的随机 isa-temp- 子目录，完成即清理。Git 跟踪的结果只保留摘要，运行生成的原始数据位于忽略目录 rx7900xtx/local/opt69/isa。

```powershell
$isa = "rx7900xtx/opt69/isa"
$private = "rx7900xtx/local/opt69/isa"
python -B "$isa/test_isa.py"
python -B "$isa/audit.py" repeat01 --inferred-reference
```

每次运行选择一个新的输出名。额外的候选检查使用 `--candidate <目录>`，放入基线内的 `<16位小写哈希>.Cs.dxil`。已用 915e 原译回代和 8bbc 原样输入走通此入口。915e 的差为 +612 字节，8bbc 两次机器字摘要完全相同。公开的对照表只保留 7 对旧优化的有效比较。

若需重建工具，可以在与 Opt67 相同的本地编译环境中运行以下命令。用与生成 blake3 依赖匹配的 rustc，选择该次调试构建的实际依赖与 larp_gpu 测试程序。测试程序需包含 `pipeline::created::opt03_warm::warm_opt03_catalog`。不能将游戏可执行文件作为 --warm 参数。

```powershell
New-Item -ItemType Directory -Force "$private/tools" | Out-Null
$dep = "target/debug/deps"
$blake = "$dep/libblake3-515b2ab4742a44c3.rlib"
rustc --edition=2021 "$isa/catalog.rs" --extern "blake3=$blake" -L "dependency=$dep" -o "$private/tools/catalog.exe"
python -B "$isa/audit.py" repeat02 --warm "$private/tools/opt67-test.exe"
```

本次使用 Opt67 的 RDTS 随附 RGA 2.15.0.30、DXC 1.8.2502.8，驱动 32.0.32015.7029，目标为 gfx1100。这里的离线分析在游戏进程外运行 RGA 的 DX12 后端，使用本机驱动，未使用模拟无适配器的 --offline。Opt67 测试程序 SHA-256 为 `05c6898c35fd9311d0746a83e817a84b2f0c3f7fae4d88c405d624f0555ae824`。
