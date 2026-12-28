# 块 2 报告（清单 B）——跑命令、网络工具和保存的大结果

2026-12-27 到 12-28，我们先做了「工具」的清单 B，代码在 `test/block2-tools` 分支的草稿 PR 2B。接下来做清单 A「文件工具」，单独提 PR 2A。按修订后的设计，文件是块 2，命令和网络工具是块 3，`run_script` 另做块 4。[PR #237](https://github.com/echoVic/risso/pull/237) · [设计](../superpowers/specs/2026-12-20-inverted-triangle-testing-design.md)

## 结论

- 故意改坏 26 处，清单 B 抓到了全部 26 处。25 处由 E2E 或接口用例抓到。还有 1 处，服务从磁盘读回来会丢掉生命周期，只有单测能抓到。原来准备删的那批测试在这次检查中抓到了 14 处。
- 审查后放回了 8 个测试，最终删了 153 个，净少 4,909 行。
- Mac 上连续 20 遍全过，9 遍带有 `leaky` 标记。Windows 上的两条新用例发现了换行和输出分页的问题，修好后两种架构都跑过了。最新一次 macOS 作业没等到机器。

## 验收标准逐条对照

| 标准 | 结果 |
|---|---|
| 清单经你确认 | 12 月 27 日确认。之后增加了 CMD-E-025，改过的场景和原因见下文 |
| 每条 E2E 和接口用例各有一个测试 | 42 条，两个程序各自的清单检查都通过。按平台编译，清单里写了哪些行只在哪个平台跑 |
| Mac 上连续 20 遍，重试 0 次 | 20 遍全过，每遍 166 个通过、0 个跳过 |
| 沿用试点的 Linux 3 分钟标准 | 并行跑完约 91.4 秒。按试点的逐项相加口径是 182.327 秒，超出 2.327 秒 |
| 故意改坏至少 15 处，逐处查谁能拦住 | 第一轮 25 处，补完一处无效改动，删测试前又试了一个历史问题。最终 26 处都过了合格线 |
| 删完旧测试后各平台的 CI | `f80707fe1` 上 Linux 全过，Windows 两种架构的测试还在跑，macOS 因容量取消。恢复 8 个测试前的 `0b92fd410` 上 Linux 和 Windows 都通过了 |

## 用例

| 清单 | E2E | 接口 | 单测主题 | 发布前实测 | 合计 |
|---|---:|---:|---:|---:|---:|
| B（CMD） | 25 | 17 | 8 | 1 | 51 |
| 其中只在 Unix 跑 | 7 | 0 | | | |
| 其中只在 Windows 跑 | 0 | 1 | | | |

- 清单 B 的 E2E 和接口用例在 Unix 上跑 41 条，在 Windows 上跑 35 条。CMD-E-006、007、009、010、015、019、025 只在 Unix 上跑。CMD-I-005 只在 Windows 上跑，检查 PATH 里找不到 PowerShell 7 时能否用上它。CMD-E-005 在 Windows 上检查命令被停下和超时原因。PowerShell 冷启动可能用完 500 毫秒，所以只在 Unix 上检查已打印的那一行也交回了模型。[清单 B](cases/03-commands-web.md)
- 两个程序还跑试点的用例、从 main 带来的文件用例和测试工具的自测。本机假服务现在可以看过请求再回话，也可以一直不回，等用户按 Esc。测试工具为此加了 10 个自测。整套测试在当前 Mac 上是 `e2e` 90 个、`interface` 76 个。
- CMD-L-001 由发布前的 K-1、K-2、K-3 检查。真实 DeepSeek 要搜到网址、抓到网页标题、从文档识别出指定文字。脚本即使有一项失败也能退出 0，发布人要看到三项各自通过。本次只核了运行参数和场景选择。[发布步骤](../release-process.md#run-the-live-deepseek-checks-manually-before-tagging)

## 跑一遍要多久

取 PR #237 各平台最近跑完这两个程序的作业。和试点一样，按程序把 nextest 每条测试的秒数加起来，包含清单检查和自测。最后一栏只加名字以 `commands::` 开头的测试。点平台名可以查作业日志。

| 平台 | 提交 | 测试数（E2E + 接口） | `e2e`（秒） | `interface`（秒） | 合计（秒） | 其中清单 B（秒） |
|---|---|---:|---:|---:|---:|---:|
| [Linux](https://github.com/echoVic/risso/actions/runs/52324381282/job/161826963334) | `f80707fe1` | 90 + 76 | 117.594 | 64.733 | 182.327 | 65.735 |
| [Windows x64](https://github.com/echoVic/risso/actions/runs/52307981985/job/161771079451) | `0b92fd410` | 78 + 77 | 108.607 | 72.421 | 181.028 | 72.329 |
| [Windows arm64](https://github.com/echoVic/risso/actions/runs/52307981985/job/161771079082) | `0b92fd410` | 78 + 77 | 117.504 | 81.939 | 199.443 | 80.679 |
| [macOS](https://github.com/echoVic/risso/actions/runs/52226392371/job/161510358982) | `e6249677a` | 88 + 76 | 139.752 | 59.297 | 199.049 | 84.562 |

- 只有 macOS 单独用 `--test e2e --test interface` 跑这两个程序。并行跑完实际用了 66.562 秒，Summary 是 164 个通过、0 个跳过。那时还少 CMD-E-025 和 FILE-E-028。
- Linux 和 Windows 把它们放在更大的测试集里。整组 Summary 分别是 Linux 3,856 个通过（936.873 秒），Windows x64 和 arm64 各 9,086 个通过（1,910.513 和 2,070.022 秒）。用每条测试的结束时间减去耗时，得到起点。按两个程序从最早开始到最晚结束估算，三台机器并行跑完分别用了 91.4、93.0 和 102.6 秒。

## 稳定性

测试代码是 `f80707fe1`，清单措辞更新到 `ef927a4e4`。在开发用的 Mac 上连续跑 20 遍 `env -u NODE_OPTIONS cargo nextest run --locked --test e2e --test interface --retries 0`。每遍 166 个全过，两个清单检查各过 20 次。平均 21.095 秒，最快 19.832 秒，最慢 21.776 秒。

第 1、2、4、8、9、10、12、13、17 遍共 10 个 `leaky` 标记。第 8 遍有两个，其余各一个。清单检查的自测占 8 个，CMD-E-004 和 CMD-E-006 各 1 个。

<details>
<summary>每遍的 nextest Summary</summary>

```text
01 Summary [  21.424s] 166 tests run: 166 passed (1 leaky), 0 skipped
02 Summary [  20.814s] 166 tests run: 166 passed (1 leaky), 0 skipped
03 Summary [  21.776s] 166 tests run: 166 passed, 0 skipped
04 Summary [  19.832s] 166 tests run: 166 passed (1 leaky), 0 skipped
05 Summary [  21.197s] 166 tests run: 166 passed, 0 skipped
06 Summary [  20.281s] 166 tests run: 166 passed, 0 skipped
07 Summary [  21.396s] 166 tests run: 166 passed, 0 skipped
08 Summary [  21.391s] 166 tests run: 166 passed (2 leaky), 0 skipped
09 Summary [  20.371s] 166 tests run: 166 passed (1 leaky), 0 skipped
10 Summary [  21.741s] 166 tests run: 166 passed (1 leaky), 0 skipped
11 Summary [  21.143s] 166 tests run: 166 passed, 0 skipped
12 Summary [  21.437s] 166 tests run: 166 passed (1 leaky), 0 skipped
13 Summary [  21.395s] 166 tests run: 166 passed (1 leaky), 0 skipped
14 Summary [  21.124s] 166 tests run: 166 passed, 0 skipped
15 Summary [  21.037s] 166 tests run: 166 passed, 0 skipped
16 Summary [  21.309s] 166 tests run: 166 passed, 0 skipped
17 Summary [  21.441s] 166 tests run: 166 passed (1 leaky), 0 skipped
18 Summary [  21.362s] 166 tests run: 166 passed, 0 skipped
19 Summary [  19.958s] 166 tests run: 166 passed, 0 skipped
20 Summary [  21.463s] 166 tests run: 166 passed, 0 skipped
```

</details>

- 开发中偶尔也会看到 `leaky`，落在不同的旧测试上，包括 CMD-E-002、004、009、013 和清单检查的自测。nextest 在测试退出后仍检测到输出管道开着，测试本身通过了。单独再跑曾经标过的几条时，标记又消失了。原因还没查清。
- 在 `453ece43e` 上，Windows 两种架构的 CMD-E-011 都没等到一整行输入，CMD-E-012 都在正好一页时读到了 `eof: false`。修好后两边都过了。另有 8 个定时任务旧测试靠等标准输入把命令挂在后台，改成不读输入也能持续跑。工具说明变长还触发了系统提示的长度和内容检查，缩短后更新了三份摘要。CI 用 `--retries 0` 跑这两个程序。
- Windows x64 上，`ee04453be` 的旧测试 `host_shutdown_retries_prepared_actor_without_blocking_later_actor_cleanup` 失败过，在后续的 CI 上通过。另一个已有的偶发失败是 `hosted_child::tests::enter_in_a_running_agents_view_queues_for_the_agent_while_main_is_idle`。它在发布分支 `2ac479b64` 的 x64 上关闭运行时遇到 `ThreadActorPanicked`，在本 PR 的 `0b92fd410` 上两种架构都通过了。[发布分支的作业](https://github.com/echoVic/risso/actions/runs/52263096057/job/161621533902)
- macOS 多次因 GitHub 没有空闲的 arm64 机器而取消。`e6249677a` 第二次拿到机器才跑完。`0b92fd410` 和 `f80707fe1` 都没跑到测试。[最近一次取消](https://github.com/echoVic/risso/actions/runs/52324381420/job/161826963869)

## 删掉的旧测试

删之前按源码重新盘点了 71 个文件，把 Mac 上列不出来的 11 个 Windows 专用测试也算了进去。每个测试的去向都能逐条查到。[处置表](../superpowers/plans/2026-12-27-block2-tools/disposition-b.md)

| 去向 | 数目 |
|---|---:|
| 盘点到的测试 | 1,523 |
| 归其他块 | 1,192 |
| 留在 B 的 8 个单测主题下 | 178 |
| 删除 | 153 |

- 留下的 178 个包括本轮为修复问题新写的 10 个。删除的 153 个里，128 个写明了接替的 E2E 或接口用例，2 个由留下的测试接手，23 个只检查内部做法或提示词措辞。
- 第一版删了 161 个。逐条对照发现，有的旧测试还查了新用例没查的事。恢复了 6 个放回清单 B，检查控制台的后台任务、Windows 也能保住工作区服务、网页重试失败的提示、抓到空内容、OCR 页序和截断、文档逐页提示。另 2 个分别交给权限与安全（保存文件的权限为 `0600`）和停止（用 `cmd.exe` 跑终端抽屉的测试命令）。
- 从 `3b83e3a1d` 到 `f80707fe1`，`git diff --stat` 扣掉处置表本身，33 个文件删 5,059 行、加 150 行，净少 4,909 行。这里算了只供旧测试用的辅助代码、CI 和检查清单的改动。

## 新旧对比

| 比什么 | 最终删除的测试 | 清单 B 的 E2E 和接口测试 |
|---|---:|---:|
| 测试数（所有平台） | 153 | 42 |
| 抓到的故意改坏（共 26 处） | 13 | 25 |

两个程序的 `commands.rs` 共 2,755 行。故意改坏时，原拟删除的测试抓到 14 处。其中一处只有 `drop_leaves_workspace_service_running` 这条旧测试抓到，后来它留在了 CMD-U-002。按最终删除名单重算，抓到 13 处。另有 3 处在旧测试中只有其他块的测试抓到。[逐项记录](cases/03-commands-web.break-it.md)

## 故意改坏的结果

一个没看过新测试的 agent 写了 25 处改动。每次在单独的工作树里只改一处，跑新用例、点名的单测和旧测试。第一轮有 21 处被 E2E 或接口用例抓到，1 处只有单测抓到，3 处清单没抓到。跑这些检查的脚本已经进了仓库。[运行方法](../../scripts/break-it/README.md)

| 第一次发生了什么 | 后来怎么查 |
|---|---|
| 原想重现停命令后漏掉普通后台子进程的问题。第一版只去掉了两次进程组设置中的一次，实际命令仍有自己的进程组 | 写测试的 agent 补全改动，去掉两处设置。CMD-E-006 同时启动一个普通子进程和一个忽略 SIGTERM 的子进程，超时后逐个确认都已消失 |
| Risso 的 home 路径经过符号链接时，命令打不开存档。原先的测试用内存里的任务表，只有准备删的旧测试发现了问题 | 加 CMD-E-025，打开历史记录，前台跑一次，后台再跑一次，按任务 id 读回后台输出 |
| DeepSeek 错误正文里单独出现的密钥原样交给了模型 | CMD-I-012 让假服务在 502 正文里带回请求用的假密钥，检查模型只能看到 `<redacted>` |
| 后代进程占着输出管道，命令结果要等到它退出才交回。只有单测发现，CMD-E-007 等了 35.6 秒照样通过 | 现在子进程等模型收到下一次请求才放开管道。改坏后发不出下一次请求，测试到 60 秒上限就失败。正常运行只需要等事件 |

删测试前，按 v0.5.1 的历史问题又试了第 26 处。重新读任务文件时把 `workspace` 读成 `task`，CMD-E-015 仍然通过，因为那次运行只用内存里的任务表。于是保留了 CMD-U-002 下面检查从磁盘刷新生命周期的单测。

最终按先看 E2E、再看接口、最后看单测的顺序，每处只算一次。E2E 抓到 21 处，接口又抓到 4 处，最后 1 处靠单测，占 1/26，低于设计里四分之一的提醒线。

## 找到并修好的产品问题

| 你会看到什么 | 怎么改的 | 提交 |
|---|---|---|
| 命令已超时，模型却收到普通的结束原因 `terminal_observed` | 合并最后一页输出时保留超时标志，交回 `timed_out` 和 `deadline_exceeded` | 71aa37222 |
| Unix 上给交互程序发 `eof: true`，它还在等输入 | PTY 按终端设置交付输入结束信号 | 2137a4666 |
| 模型用默认管道跑命令，读标准输入可能一直等到超时 | 模型启动的管道命令一开始就读到 EOF。再写会提示改用 PTY。协议客户端仍可写入自己开的管道 | 34a343886 |
| 发 EOF 时命令恰好已经结束，写入会报错 | 把这条命令的最终状态交回模型 | 09b4b1a4d |
| Windows 上模型发出换行，ConPTY 把它当成了 Ctrl+Enter | 把模型输入的 LF 和 CRLF 变成 Enter，跨两次调用的 CR、LF 也只按一次。协议客户端传入的字节原样写入 | 083b75889、06f953106 |
| Windows 上管道正好写满 8,000 字节就退出，模型却读到 `running`、`eof: false` | 满一页后继续等到进程退出、有更多输出或本次等待到期 | 9aab5935f |
| `task_read_output` 的说明让模型弄不清从哪里续读 | 写清命令按字节、子 agent 等任务按字符。显式 cursor 可重复读，省略时命令从上次 `bash`、`task_send_input` 或省略 cursor 的读取位置继续 | b9a7e2012、ee04453be、6b0cdb5d3 |
| `web_fetch` 连不上或超时时都只报发送请求失败 | 说清是连接失败还是超时，并给出底层原因 | 9a8178a48 |

这轮审查还发现了另外一些问题，修复随 [v0.6.8](https://github.com/echoVic/risso/releases/tag/v0.6.8) 和 [v0.6.9](https://github.com/echoVic/risso/releases/tag/v0.6.9) 发布。

有两处改的是清单。CMD-E-014 从结束通知和 `task_wait` 看退出码，`task_list` 只列状态。CMD-E-016 里筛网页段落的关键词至少要 3 个 UTF-8 字节，一个「鹊」就够了。

## 试点合入后，块 0 和块 1 清单外加了几个测试

**0 个。** 从试点合入的 `3ab8ddd65` 到 `f80707fe1`，逐个比较 90 个改过的 Rust 文件，按文件路径和带测试属性的函数名找出新增项，包含所有平台。再按每项实际测的行为判断归属，连混在其他块文件里的也看。这样数的是两个版本间新增且仍在的测试。

- main 带来 130 个，其中 2 个是 FILE 用例。其余 128 个逐项对过，都属于其他块。
- PR 2B 另加 62 个，分别是 42 个 CMD 用例、10 个测试工具自测、10 个命令和网页工具的回归测试。
- 块 0 和块 1 的两份清单及对应的四个测试模块也核过，两个版本相同。按试点报告第 7 条建议，暂时继续靠评审核对。

## 和别的块共用的行

后面两块翻新时直接引用这些 ID。A 的行列在这里供接手时查，统计只算 B。[清单 B](cases/03-commands-web.md) · [清单 A 草案](../superpowers/plans/2026-12-27-block2-tools/02-files.md)

| 以后哪一块要用 | 清单 B | 接下来清单 A 要管的 |
|---|---|---|
| 5 权限与安全 | CMD-E-002 的工作区边界、CMD-E-008 的密钥、CMD-E-023 的脱敏、CMD-E-024 的跨会话读取、CMD-I-010 的外部内容标记 | FILE-E-001、FILE-E-002 的工作区边界 |
| 6 停止 | CMD-E-006 的进程树、CMD-E-015 的服务生命周期、CMD-E-019 的 Esc 取消 | FILE-E-026（运行时按 Esc）、FILE-U-003 里启动 git 之前就取消的情形 |

CMD-I-010 和 CMD-I-013 只管网页和搜索结果交给模型时的样子。标记 id 的随机性、来源编码、伪造嵌套标记和并行抓取都留给块 5。93 个 `run_script` 测试交给块 4，15 个 `update_plan` 测试交给块 8 的计划面板，2 个 `ask_user_question` 测试交给块 12 的协议回答。

## 局限

旧测试删掉后，还有一些细节没有用例单独检查。

| 工具 | 漏掉的情形 |
|---|---|
| `web_fetch` | 用 prompt 筛完段落后仍保留 DeepSeek 重试的说明。接受主机名末尾带点的 `https://example.com./a`。用不了 DeepSeek 时，只有前端空壳的页面直接交回，不附说明 |
| OCR | 服务没发结果就断开时提示 `closed the connection without a result`。缺少页码时按所在位置编号 |
| `web_search` | `fresh_days` 把 7.6、0.3、1e30 分别调成 8、1、365，丢掉 `"abc"` 和 0。只有空白的 Brave 密钥当作没填 |
| 保存大结果 | 普通输出里伪造了一条保存提示，截断时仍要带 `[output truncated]` |
| 命令和通知 | `yield_time_ms: 0` 的命令转到后台后到期被停。新一轮开始时还有工具调用没结束，通知要等。按 token 配置命令输出截断时的行为（CMD-E-012 按字节配置） |

- CMD-E-021 要验证非官方端点下 PDF 不会上传，因此测试保留了 DeepSeek OCR 的真实服务地址。如果将来判断端点的代码坏了，测试会失败，但在失败前可能已向真实 API 发出一次请求，带的是假密钥和测试用 PDF。
- 工作区里没有产品代码调用 `orca_tools::bash` 的执行器。模型的 `bash` 走 `runtime_normal_tool.rs` 里的 `execute_bash` 和终端服务。CMD-U-004 还保留着这个独立执行器的读出错、读线程崩溃和后代占管道三项检查，清理到块 17 时再决定去留。

## 块 5「权限与安全」开始前，设计要改的地方

1. **删测试时逐个核对断言。** 给每个要删的测试标出接手它的用例，再核对原来检查的每个结果在哪里验证。比如 CMD-I-015 查了文档开头的识别页数，逐页的空白和截断提示还得靠单测。对只在 Windows 上运行的分支也要这样查。
2. **故意改坏前先查能不能走到。** 这次进程组设了两遍，只删一遍就算有单测变红，实际命令仍照常运行。涉及权限时，把尝试越界的动作和能从外面看到的结果写在一起。脚本写不出来的改动交给人来试，没试的单列。
3. **让测试在产品判断出错时也只能连本机。** 给 CMD-E-021 这类用例加一个能拦下真实请求、又能照常判断端点的办法。用本机服务记下有没有收到请求，和最终报错一起检查。
4. **分开记录用例耗时和人要等多久。** Linux 这次各项相加超过 3 分钟，并行只用了约一半。后面每多翻一块，继续报整套的总数，也报本块新增用例的耗时。要把实际等待时间当门槛，CI 得先单独计时。
