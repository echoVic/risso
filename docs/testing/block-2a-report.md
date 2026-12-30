# 块 2 报告（清单 A）——读、搜、改文件

2026-12-29 到 12-30，我们在 `test/block2-files` 分支上翻新了文件工具的测试。命令、网络工具和保存的大结果已随清单 B 合入。按修订后的设计，文件是块 2，命令和网络工具是块 3，`run_script` 单独做块 4。[PR #239](https://github.com/echoVic/risso/pull/239) · [清单 B 报告](block-2-report.md) · [设计](../superpowers/specs/2026-12-20-inverted-triangle-testing-design.md)

## 结论

- 故意改坏 25 处。两份清单的 E2E 和接口用例抓到 21 处，另有 2 处只靠单测。余下 2 处归权限与安全、停止，都有留下来的测试抓到。
  - 让 read_file 从最后一行起读时误报越界，FILE-E-012 起初照样通过。它分三次读完了 300 行，最后一次从第 201 行开始。补上从第 300 行起读的检查后，才抓到这个错误。
- 删掉 144 个旧测试，删除和恢复合计净少 3,601 行。最终删掉的测试抓到了 25 处里的 10 处。
- Mac 上用最终代码连续跑 20 遍，全过，平均每遍 26.728 秒。Linux 上两个程序并行跑完约 121.2 秒，逐项相加是 241.903 秒，超过试点的 3 分钟。

## 验收标准逐条对照

| 标准 | 结果 |
|---|---|
| 清单经你确认 | 12 月 27 日确认。之后补了 6 条用例里的漏项，复查时又补了写文件的 diff、重复调用提醒和可选工具的快照。FILE-I-004 把报错位置收窄到出错操作的序号和标题行，5 个单测主题补了模块名和检查内容。FILE-E-028 随 v0.6.9 的写入修复从 main 带来 |
| 每条 E2E 和接口用例各有一个测试 | 44 条，逐条对过测试名。两个程序各自的清单检查都通过 |
| Mac 上连续 20 遍，重试 0 次 | 最终的 `9cca0fa2f` 上每遍 214 个通过、0 个跳过，6 遍共 10 个 `leaky` 标记。之前在 `5ef12cf46` 上跑的 20 遍也全过 |
| CI 上新测试的失败都有解释 | FILE-E-026 在 Linux 上把沙箱里的进程号拿到外面查。FILE-I-001 在 macOS 上碰到了 Git 后台维护。改了测试，两条后来都通过了 |
| 沿用试点的 Linux 3 分钟标准 | 并行跑完约 121.2 秒。逐项相加超出 61.903 秒。只加清单 A 的 43 条是 63.937 秒 |
| 故意改坏至少 15 处，逐处查谁能拦住 | 25 处都过了合格线。两份清单管的 23 处里，只有单测抓到的占 2 处 |
| 删旧测试后的 CI | PR 上的最终版本 `9cca0fa2f` 在 Linux、Windows x64、Windows arm64 和 macOS 都通过了。下面的耗时取自更早的 `61b062ecb` 那次运行 |

## 用例

| 清单 | E2E | 接口 | 单测主题 | 发布前实测 | 合计 |
|---|---:|---:|---:|---:|---:|
| A（FILE） | 28 | 16 | 7 | 1 | 52 |
| 其中只在 Unix 跑 | 5 | 1 | | | |
| 其中只在 Windows 跑 | 0 | 1 | | | |

- Unix 上跑 43 条，Windows 上跑 38 条。FILE-E-001、002、009、016、026 和 FILE-I-013 只在 Unix 跑。FILE-I-016 只在 Windows 跑，检查盘符相对路径和搜索结果的分隔符。FILE-E-001 和 FILE-E-028 在 main 上已有测试，这次新写了 42 条。[清单 A](cases/02-files.md)
- 两个程序还跑试点、清单 B 和测试工具的自测。文件工具加了 5 个自测，检查链接、写入原始字节、恢复目录权限和建 Git 仓库。恢复只读目录权限那条只在 Unix 跑，Windows 上跑其余 4 个。
- FILE-L-001 跟 K-1、K-2、K-3 一起在发布前跑。真实模型要在三个源文件的小项目里补上 `compute_total`，原有测试通过，测试文件也要和原先一样。脚本退出 0 仍可能有场景失败，要逐个看 `attempt 1: pass`。这次用 `--dry-run` 核对了四个场景的选择，真实 DeepSeek 实测留到发布前。[发布步骤](../release-process.md#run-the-live-deepseek-checks-manually-before-tagging)

## 跑一遍要多久

取 PR #239 上最近一次四个平台都通过的提交。和试点、清单 B 一样，按程序把 nextest 记下的每条测试耗时相加，清单检查和自测也算。最后一栏只加名字以 `files::file_` 开头的用例。点平台名可以查作业日志。

| 平台 | 提交 | 测试数（E2E + 接口） | `e2e`（秒） | `interface`（秒） | 合计（秒） | 其中清单 A（秒） |
|---|---|---:|---:|---:|---:|---:|
| [Linux](https://github.com/echoVic/risso/actions/runs/52606125050/job/162784186735) | `61b062ecb` | 116 + 98 | 151.360 | 90.543 | 241.903 | 63.937 |
| [Windows x64](https://github.com/echoVic/risso/actions/runs/52606125233/job/162784187020) | `61b062ecb` | 100 + 98 | 188.387 | 140.582 | 328.969 | 83.876 |
| [Windows arm64](https://github.com/echoVic/risso/actions/runs/52606125233/job/162784187007) | `61b062ecb` | 100 + 98 | 188.127 | 144.841 | 332.968 | 84.104 |
| [macOS](https://github.com/echoVic/risso/actions/runs/52606125088/job/162784186272) | `61b062ecb` | 116 + 98 | 160.147 | 75.069 | 235.216 | 58.458 |

macOS 单独跑这两个程序，214 个通过、0 个跳过，并行跑完用了 78.608 秒。Linux 和 Windows 把两个程序放在更大的测试集里。用每条测试的结束时间减去耗时，从最早开始算到最晚结束，Linux 约 121.2 秒，Windows x64 约 167.7 秒，arm64 约 169.6 秒。

## 稳定性

CodeRabbit 审完后又改了测试工具：测试用的 Git 配置改由夹具提供，权限夹具先检查自己真的拦得住。测试代码到 `9cca0fa2f` 后，12 月 30 日在同一台 Mac 上又连续跑了 20 遍同样的命令。每遍 214 个都通过，两条清单检查各 20 次 PASS。最快 24.028 秒，平均 26.728 秒，最慢 30.541 秒。6 遍共 10 个 `leaky` 标记：检查清单的自测 7 个，CMD-E-002 2 个，CMD-E-008 1 个。

下面是更早一次的 20 遍。12 月 30 日，在开发用的 Mac 上连续跑了 20 遍 `env -u NODE_OPTIONS cargo nextest run --locked --test e2e --test interface --retries 0`。测试代码是 `81767bdc2`，清单和说明更新到 `5ef12cf46`。每遍 `e2e` 116 个、`interface` 98 个都通过了。最快 23.921 秒，平均 25.947 秒，最慢 28.339 秒。

第 6、7 遍，nextest 分别给 CMD-E-002 和 CMD-E-007 标了 `leaky`。第 9、14、19、20 遍共 5 个标记，都在检查清单的自测上。测试已经通过并退出，nextest 仍看到输出管道开着，原因还没查明。实际核对清单和测试名的两条检查各有 20 次 PASS。

<details>
<summary>每遍的 nextest Summary 和两条清单检查</summary>

末两列依次是 `harness_e2e_cases_match_the_tests`、`harness_interface_cases_match_the_tests`。

```text
01 Summary [  27.669s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
02 Summary [  25.088s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
03 Summary [  27.545s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
04 Summary [  24.380s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
05 Summary [  25.111s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
06 Summary [  27.868s] 214 tests run: 214 passed (1 leaky), 0 skipped  PASS  PASS
07 Summary [  26.979s] 214 tests run: 214 passed (1 leaky), 0 skipped  PASS  PASS
08 Summary [  25.011s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
09 Summary [  28.339s] 214 tests run: 214 passed (2 leaky), 0 skipped  PASS  PASS
10 Summary [  27.074s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
11 Summary [  24.265s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
12 Summary [  24.703s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
13 Summary [  24.522s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
14 Summary [  27.815s] 214 tests run: 214 passed (1 leaky), 0 skipped  PASS  PASS
15 Summary [  25.502s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
16 Summary [  23.921s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
17 Summary [  25.806s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
18 Summary [  24.700s] 214 tests run: 214 passed, 0 skipped  PASS  PASS
19 Summary [  27.679s] 214 tests run: 214 passed (1 leaky), 0 skipped  PASS  PASS
20 Summary [  24.953s] 214 tests run: 214 passed (1 leaky), 0 skipped  PASS  PASS
```

</details>

PR 上有两条新用例失败过。

- Linux 的 FILE-E-026 在按 Esc 之前就报 `git (3) exited before Esc`。这个 3 是沙箱里的进程号。改成让测试用的 git 开着一个命名管道的写端，按 Esc 前确认写端开着，按下后等读端读到 EOF。这样两边各用一套进程号也能查。修复在 `d25e99cc9`。[失败的作业](https://github.com/echoVic/risso/actions/runs/52540393564/job/162556394763)
- macOS 的 FILE-I-001 检查关着 `apply_patch` 时工作区有没有变。两次目录快照差了一个 `.git/objects/maintenance.lock`。建测试仓库时的提交会启动 Git 后台维护，`61b062ecb` 在测试仓库里关了自动维护和自动垃圾回收。另有两次 macOS 作业没等到机器。[失败的作业](https://github.com/echoVic/risso/actions/runs/52590242136/job/162729559818)

## 删掉的旧测试

12 月 30 日按 `240ffa1fc` 的源码盘点。47 个文件里有 1,302 个测试，其他文件里补查了 84 个，按平台筛选前计数。清单 B 已经删掉的测试不再算。[逐条去向](../superpowers/plans/2026-12-27-block2-tools/disposition-a.md)

| 去向 | 数目 |
|---|---:|
| 盘点到的测试 | 1,386 |
| 归其他块 | 1,109 |
| 留在 A 的 7 个单测主题下 | 133 |
| 删除 | 144 |

- 133 个里包括当时为修复问题新写的 20 个。盘点后，`3e6fb631b` 又为仓库外的忽略规则补了两个单测，归 FILE-U-004。
- 第一版删了 147 个，复查后恢复了 3 个。一个查同一进程会记住对同一目录的 Git 仓库判断，一个查参数错误里给了哪些允许和必填的字段。另一个查任务工具的权限和并发限制，归权限与安全。这些从工具定义快照里看不出来。
- 最终删除的 144 个里，116 个写明了接手的 FILE 用例，1 个由 TURN-I-003 接手，27 个查内部实现或提示词措辞。
- 删除提交 `927244c9d` 删了 3,685 行、加了 8 行。`d4326dbc5` 恢复 76 行。把这两次对测试代码、辅助代码、nextest 配置和 Windows 检查清单的改动合起来看，30 个文件删 3,609 行、加 8 行，净少 3,601 行。

## 新旧对比

| 比什么 | 最终删除的测试 | 清单 A 的 E2E 和接口测试 |
|---|---:|---:|
| 测试数（所有平台） | 144 | 44 |
| 抓到的故意改坏（共 25 处） | 10 | 20 |

两个程序的 `files.rs` 共 2,711 行，含从 main 带来的用例和自测。故意改坏时，记录里「这一块的」旧测试抓到 11 处。其中抓到并行结果错序（file-24）的两个测试都留在了 FILE-U-007 下，按最终删除名单算是 10 处。清单 B 的 CMD-I-011 另外抓到一处，算在两份清单合计的 21 处里。[逐项记录](cases/02-files.break-it.md)

## 故意改坏的结果

一个没看过新测试的 agent 写了 25 处改动。每次在单独的工作树里只改一处。第一轮只看清单 A，E2E 和接口抓到 15 处，4 处只有单测抓到，还有 6 处没抓到。补了下面 6 条用例，重跑了原版和其中 10 处改动。

| 第一次漏了什么 | 后来怎么查 |
|---|---|
| 从最后一行起读，工具说越界 | FILE-E-012 从第 300 行再读一次，核对 `300: row 300` |
| 读不存在的文件，报错说打开时路径变了 | FILE-E-015 除了查路径，还核对操作系统给的文件不存在的原因 |
| 整篇读有上限，按行读却能一次交回 13,217 字节 | FILE-E-013 从第 2 行读到第 1024 行，查首尾、省略字节数、截断提示和完成事件 |
| 在 Git 仓库外，grep 和 glob 也按 .gitignore 排除了文件 | FILE-E-024 和 FILE-I-009 分别搜内容、找文件。要找到 `.gitignore` 列的文件，跳过 `.ignore` 列的文件 |
| 补丁写进去了，完成事件里却没 diff。覆盖大文件时，解释为什么没 diff 的说明也丢了 | FILE-I-006 查补丁改了哪个文件、删了哪行、加了哪行。再单独去掉大文件的说明，这条也变红 |

重跑后，E2E 抓到 13 处，接口抓到 9 处。仓库外的忽略规则两边都抓到了，只算一次。正好填满输出上限却被截断那一处，由清单 B 的 CMD-I-011 抓到。

只有单测抓到的两处，一处是参数定义只写了 `anyOf`，校验器放过了 `head_limit: "abc"`（FILE-U-006）。另一处是并行读完后倒着取结果（FILE-U-007）。模型收到结果前，Risso 会按调用 id 排回原序，FILE-I-007 看到的五个结果都对。完成事件已经倒序发出，钩子也收错了结果。

余下两处，一处把工作区目录换成链接后仍能往外写，一处是被叫停的 glob 报失败。分别由权限与安全、停止留下的测试抓到。

删测试后又单独试了两条用例，下面的结果另计。

- FILE-I-001 开启 `apply_patch` 后，原先只检查多了一个工具。现在删掉说明里的 `Partially written`，快照就会指出 `apply_patch.function.description` 变了。[工具快照](../../tests/interface/snapshots/apply-patch-tool.json)
- FILE-I-008 让模型在一条回复里读 A 三次、读 B 一次。去掉等整组结果到齐的判断，模型会同时收到「连续 3 次」和「连续 5 次」两条提醒。在测试读到的消息里把提醒挪到 B 的结果前面，顺序检查也会失败。再用 310 个汉字做路径，去掉截断，第 5 次失败。只把第 8 次改成留 299 个字符，第 8 次失败。[接口测试](../../tests/interface/files.rs)

## 找到并修好的产品问题

这个分支在发布记录的 Fixes 里加了 8 条。表里列了发现问题或重现问题的用例。只靠单测查到的细节也标了出来。[发布记录](../releases/unreleased.md)

| 你会看到什么 | 怎么改的 | 用例或单测主题 | 提交 |
|---|---|---|---|
| glob 收到 `head_limit: "abc"`，过了校验，进工具才报错 | 校验 `null` 分支和类型列表。碰到不认识的类型名，仍按声明检查对象和数组的结构 | FILE-U-006 | `a2acae047`、`a2d485d77`、`358b2dc89` |
| read_file 的 offset、limit、unit 或带 pattern 的 glob 的 mode 写成 null 就失败 | 内置工具的顶层可选参数写成 null 时，定义赋予 null 含义的保留，其余按省略处理 | FILE-I-003、FILE-U-006 | `529c9210e` |
| 旧提示里只给 path 调 list_files，列不了目录 | 给 list_files 自己的参数定义，传 path 就能列一层 | FILE-I-010、FILE-U-006 | `10f5bba7c` |
| git_status 卡住时按 Esc，界面有时显示失败 | 界面显示中断，模型收到取消。exec 里取消和 Git 退出撞在一起时也报取消 | FILE-E-026、FILE-U-003 | `7093fe4b2` |
| 上限 2,000 字节却交回 2,036 字节。另一次少了 4,675 字节，只报 4,632，沙箱里连数字也没有 | 先给省略说明留位置，两端保留完整字符，按实际少掉的字节数报告，再附截断标记 | FILE-E-025、FILE-E-027、FILE-U-006 | `230c9710d`、`735b875d5`、`0f2891266` |
| read_file 和 read_document 把文件不存在说成打开时路径变了 | 两个工具共用的打开文件逻辑保留系统的文件不存在错误。FILE-E-015 直接测了 read_file | FILE-E-015、FILE-U-002 | `849a8bfe0`、`498ff1a73` |
| 用工作区里的绝对路径开始 grep，结果也带着绝对路径 | 搜工作区时统一给相对于工作区根目录的路径 | FILE-E-020、FILE-U-001 | `67b3ca479` |
| grep 的说明告诉模型 `head_limit: 0` 能拿到全部匹配 | 把说明改成默认每页 250 条，最多 1,000 条。FILE-I-011 查分页，FILE-I-001 查说明 | FILE-I-011、FILE-I-001 | `6c6c50e6e` |

还有一项改了用户能搜到的文件。过去 `glob **/*` 连 Git 对象和被忽略的构建产物都会列，可能先把输出上限占满。现在 glob 和 grep 一样跳过 `.git` 和被忽略的文件。要找隐藏项，用 `.github/**` 这样的模式点名，或者用 `!` 规则放回来。FILE-I-009 查两种搜索模式，FILE-U-004 还查 Windows 的隐藏属性。改动在 `bc2a9c9a7` 和 `cd51f5701`。

## 和别的块共用的行

| 以后哪一块要用 | 直接引用的行 |
|---|---|
| 5 权限与安全 | FILE-E-001、FILE-E-002 查读写的工作区边界。FILE-E-028 查写工具对受保护目录的限制 |
| 6 停止 | FILE-E-026 查 git_status 运行时按 Esc。FILE-U-003 查启动 Git 之前已取消、取消与工作线程退出同时发生 |

这几处问题出在工具里，测试留在文件清单。另有一处跨到会话的保存。FILE-I-008 查运行中的轮询和连续次数。`the_reminder_survives_resume_as_a_system_message` 查从历史重建计数时能否跳过 `task_wait`、`task_read_output`。

## 局限

- FILE-E-025、FILE-E-027 都在 `full-auto` 下检查 git_status 的长输出。沙箱里能不能在上限内放下两端和省略字节数，只有 FILE-U-006 的 Unix 单测检查。FILE-E-026 在两种模式下都按了 Esc，故意改坏时没试恰好在 Git 退出时取消。
- FILE-I-013 只在 Unix 跑。显式搜索二进制文件命中时的 `binary file matches`，Windows 上缺这一项检查。
- 读工具的 `tool.call.requested` 里，`action` 和 `target` 的取值归块 12「协议」。TURN-I-003 查的是 write_file 和 bash。
- FILE-U-007 能发现并行结果取反了。PostToolUse 收到的请求和执行结果能否一一配对，留给块 11「扩展」直接查。
- FILE-I-001 对照默认工具和单独开启的 `apply_patch`。系统提示还有长度上限检查，整段提示、外部工具和自定义 agent 的请求前缀没有逐字节快照。
- 测试夹具给每次运行指定了一个系统级 Git 配置文件，放在测试账户的目录里。在不受信任的文件夹里，沙箱只能读工作区和系统目录，产品只改写全局配置的位置，那时沙箱里的 git_status 会因为读不到这个文件而失败。现在没有用例这样跑。块 5「权限与安全」第一次这样跑时，把夹具改成 `GIT_CONFIG_NOSYSTEM=1`。
- glob 展开花括号时最多展开 64 个模式。这个上限数的是模式个数，不是工作量：几十 KB 长、套了很多层的模式要花好几秒，期间不能取消。模型不会写这样的模式。

## 下一块开始前，设计要改的地方

1. **删测试时把开关和一条回复里的调用数写下来。** 只开默认工具，漏掉了 `apply_patch` 的说明。每条回复只读一次，连读 8 次也查不到同一组结果被重复计数。下一块测 `run_script` 时，要把脚本里一起发出的调用和分开等待的调用都列出来。
2. **按接收方检查结果。** 模型拿到了正确顺序，钩子仍可能把 A 的失败记到 B 上。用例写清谁收到什么，删测试时分别找出检查模型请求、完成事件和钩子参数的断言。
3. **把清单里的单测模块和保留名单对一遍。** 这次清单写了忽略规则，最初却没有单测能拦住仓库外误用 .gitignore。每项至少核对模块、测试名和改坏后失败的位置。
4. **给两个程序单独计时。** Linux 上逐项相加超过 4 分钟，并行约 2 分钟。继续用 3 分钟作门槛，得先定看哪一个数。要看实际等多久，就让 CI 单独跑这两个程序，直接取 Summary。
