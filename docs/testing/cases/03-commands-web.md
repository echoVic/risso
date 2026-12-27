# 03 跑命令、网络工具和保存的大结果（CMD）

模型跑命令、抓网页，以及工具结果太长时把它存下来让模型分页读，用的都是 Risso 的内置工具。这份清单列出这些工具上我们承诺的行为。E2E 和接口里的每一条对应一个自动化测试，测试名带着这一条的 ID。

- **状态**：已确认（2026-12-27）。
- **怎么读**：栏目的含义见 `00-turn.md` 开头，来源的写法见 `02-files.md` 开头（另有「提示词」，指系统提示）。场景里的命令用当前平台 shell 的写法：Unix 上是 POSIX shell，Windows 上是 PowerShell 7。
- **入口**：`exec` 指 `risso exec`。
- **模型**：模型是本地的脚本化假服务，按测试的安排调用工具。
- **网络**：网页由本机的假服务提供。
- **不在这里**：读、搜、改文件，以及工具定义的快照，在 `02-files.md`；命令的批准和沙箱、停止、会话的保存、费用各在自己的块里。
- **和别的块共用的行**：CMD-E-002 里 `workdir` 写 `..` 和工作区外绝对路径的部分、CMD-E-008（密钥）碰到权限与安全那一块，CMD-E-006 和 CMD-E-015 碰到停止那一块。它们守的 bug 出在工具里，所以留在这里；那两块翻新时引用这些 ID，不再另写。

## E2E：模型跑命令时，用户看到什么

### 跑命令

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| CMD-E-001 | 模型跑两个命令：一个往 stdout 和 stderr 都写、退出码 0；一个退出码 3 | 第一个的两路输出都交回模型，状态 completed、退出码 0；第二个这次调用失败，带着退出码 3 和输出，模型看到的结果以 `ERROR:` 开头；任务继续，最后 success、退出码 0 | exec | README、约定、工具说明 | |
| CMD-E-002 | 命令的 `workdir` 写子目录 `sub`、写不存在的目录、写 `..`、写工作区外的绝对路径；另外，一次调用里 `cd sub` 并设一个环境变量，下一次调用打印当前目录和这个变量 | 第一个在 `sub` 里运行；后三个都不启动命令（没有留下任何文件），失败并说明原因；下一次调用仍在工作区根，变量不存在（每次调用都是新的 shell） | exec | 工具说明、站点 agent-loop | |
| CMD-E-003 | 模型不给 `yield_time_ms`，跑一个 2 秒后输出并退出的命令；用 `terminal: "pty"` 跑一个 3 秒后才结束的命令；给 `yield_time_ms: 500` 跑一个 3 秒的命令 | 第一个在同一次调用里就交回 completed 和输出，不用再等；pty 那个至少 1 秒后返回 running；给了 500 的那个至少 0.5 秒后返回 running | exec | #63 | |
| CMD-E-004 | 模型用 `yield_time_ms: 0` 启动一个等工作区里出现 `go` 才写 `done.txt` 并退出的命令；接着用 task_list 看它；再写出 `go`；再 task_wait 等它 | 第一次立刻返回 running，没有退出码，带着 task_id；task_list 列出它，状态 running、没有退出码；task_wait 交回 completed、退出码 0 和输出，`done.txt` 在 | exec | README、工具说明、提示词 | |
| CMD-E-005 | 命令先打印一行，再睡 30 秒，再写一个文件：一次调用给 `timeout_ms: 500`；另一次用户在配置里设了 `[tools] shell_timeout_secs = 1`，调用给 `timeout_ms: 60000` | 两次命令都被停下，文件没有写出来，已经打印的那一行照样交回；结果说明是超时（timed_out、deadline_exceeded），第一次的时限来源是调用给的 timeout_ms，第二次是管理员的上限；从开始到返回分别至少 0.5 秒和 1 秒（Windows 上 PowerShell 启动可能就超过 0.5 秒，只检查命令被停止并按截止时间报告） | exec | README、工具说明、v0.5.18 | |
| CMD-E-006 | 命令起了一个不理会 SIGTERM 的子进程，然后自己一直睡；调用给 `timeout_ms: 500` | 到点后命令和那个子进程都被停掉，子进程不再存在；结果说明是超时 | exec（仅 Unix） | v0.1.42、v0.5.33 | |
| CMD-E-007 | 命令在后台留下一个占着输出管道的子进程（`(sleep 30) &`），自己打印一行就退出 | 同一次调用里就交回 completed、退出码 0 和那一行，不等那个子进程，也不变成 running | exec（仅 Unix） | v0.2.24、v0.5.18 | |
| CMD-E-008 | 启动 Risso 时环境里有 RISSO_API_KEY、ORCA_API_KEY、DEEPSEEK_API_KEY、BRAVE_SEARCH_API_KEY，以及 npm 启动器设的 RISSO_INVOKED_AS 这类标记；模型让命令打印所有环境变量，用 pipe 和 pty 各跑一次 | 两次的输出里都没有这些变量，也看不到它们的值；模型服务照常收到了密钥 | exec | #178、旧测试 | |
| CMD-E-009 | 工作区里有一个假的 `bin/sh`，PATH 里它排在最前；用户在别的目录里启动 Risso，用 `--cwd` 指向这个工作区；模型跑一个命令 | 命令由系统的 shell 执行，输出是真的；假的 `sh` 没有被运行（它会留下的记号文件不存在） | exec（仅 Unix） | #71 | |
| CMD-E-010 | Risso 的 home 路径经过一个符号链接（比如 home 本身就是链接）：模型跑一个命令，再用 task_read_output 读它的输出；在记录历史的运行里，web_fetch 抓到一个超过 12,500 token 的页面，模型按结果里的路径用 read_file 读回 | 命令照常运行并交回输出，task_read_output 读得到；长页面照常被保存，结果里有保存路径，read_file 能按字节读回 | exec（仅 Unix） | v0.6.2、v0.6.7 | |

### 输入和输出

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| CMD-E-011 | 用 `terminal: "pty"` 运行一个读一行再回显的程序，然后 task_send_input 写入 `hello` 和换行，再 task_wait；另一个 pty 程序先看自己的输入输出是不是终端，再读一行，收到的内容中间有一个 Ctrl+U（Ctrl+U 这一段只在 Unix 上做）；第三个等输入的 pty 程序只收到 `eof: true`；再用默认的 pipe 跑一个读标准输入的命令，并对一个还在跑的 pipe 命令 task_send_input | 回显 `got:hello`，task_wait 交回的输出里有它；第二个程序看到的是终端，读到的是 Ctrl+U 之后的内容；只收到 eof 的程序也结束了；pipe 命令立刻读到结尾、正常结束、不会挂住；对 pipe 命令写入失败，说明它的标准输入已经关了 | exec | README、工具说明 | |
| CMD-E-012 | 命令输出正好 8000 字节；另一个输出 8001 字节，模型再用 task_read_output 从 cursor 8000 读；再用 `max_output_tokens: 100` 跑一次；再在配置里把输出上限设成 1000 字节、`max_output_tokens: 20000` 跑一次 | 8000 字节的一次交回，不截断，eof 为真；8001 字节的第一页正好 8000 字节、标为截断，next_cursor 是 8000、eof 为假，续读拿到最后 1 字节；`max_output_tokens: 100` 时一页 400 字节；上限 1000 字节时一页不超过 1000 字节 | exec | README、工具说明、旧测试 | |

### 后台命令

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| CMD-E-013 | 一个要睡 30 秒再写文件的命令在后台跑：模型 task_stop 它，再 task_wait，再 task_stop 一次；另一个后台命令用旧参数名 `shell_id` 去停 | 第一次说已经停止或已请求停止；task_wait 看到它被取消（cancelled），文件没有写出来；第二次失败，说明它已经结束、不能再停；用 `shell_id` 也停得下来 | exec | README、工具说明 | |
| CMD-E-014 | 几个后台命令在启动它们的调用返回之后才结束，模型这时还在做别的事：A 以退出码 3 结束，输出正好 8 KiB；B 以退出码 0 结束，输出 8 KiB 多一字节；C 结束前模型已经用 task_wait 拿到了它的结束状态；D 被模型 task_stop 了；E 在启动它的那次调用里就结束了。之后模型调一次 task_list | 之后的一次请求里有 A 和 B 各一条结束通知，排在工具结果之后，不夹在调用和结果之间：任务 id、状态、退出码和最后的输出；A 的通知带完整输出，并提醒先看输出再继续；B 只带最后 8 KiB，并说明前面还有 1 字节没显示、可以用 task_read_output 从 cursor 0 读；C、D、E 没有通知；task_list 显示这些命令都已结束（退出码看结束通知和 task_wait 的结果，task_list 不显示退出码） | exec | README、v0.5.25、v0.5.8 | |
| CMD-E-015 | 模型启动两个一直打点的命令，一个用 `lifetime: "workspace"`，一个用默认的生命周期，然后给出最终回答，exec 退出 | exec 退出后，workspace 生命周期的那个还在打点；默认的那个已经停了 | exec（仅 Unix） | #115、v0.5.1 | |

## 接口：模型拿到的命令结果、网页和文档

### 命令和后台任务

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| CMD-I-001 | bash 的结果 | 是一个 JSON：task_id、state、return_reason、termination_reason、exit_code、output、next_cursor、eof、terminal、effective_deadline_ms、deadline_source；还在跑时 exit_code 为空，被截断时有 next_cursor | exec | 提示词、旧测试 | |
| CMD-I-002 | bash 的参数不对：命令为空、`terminal: "tty"`、`lifetime: "forever"`、`timeout_ms: 0` | 都不启动进程（工作区里没有命令会留下的文件），失败并说明原因；枚举外的值由参数校验拦下 | exec | 工具说明、旧测试 | |
| CMD-I-003 | 参数超出说明里写的范围：read_file 的 `offset: 0`；用户把输出上限设成 200,000 字节，bash 用 `max_output_tokens: 20001` 跑一个输出 100,000 字节的命令；bash 用 `yield_time_ms: 30001` 跑一个很快结束的命令；task_wait 用 `wait_ms: 60001` 等一个很快结束的后台命令 | 都不报参数错误，照常执行，超出的值按最近的边界处理：`offset: 0` 从第 1 行读起；`max_output_tokens: 20001` 和 20000 一样，第一页正好 80,000 字节；后两个在命令结束时照常返回 | exec | 约定、工具说明 | |
| CMD-I-004 | 命令分几次输出，用 JSONL 和默认的文本输出各跑一次 | JSONL 里有 `tool.output.delta`，id 和这次调用的 requested、completed 事件相同，各段 chunk 按顺序拼起来就是命令的输出，都在这次调用的完成事件之前；文本输出把这些输出原样打印出来 | exec | 约定、站点 jsonl-output、v0.5.23 | |
| CMD-I-005 | Windows 上装着 PowerShell 7，但它的目录不在 PATH 里 | bash 仍用 PowerShell 7 运行（命令打印的版本号是 7）；系统提示的环境一节写明了当前的 shell | exec（仅 Windows） | README、工具说明 | |
| CMD-I-006 | 两个后台命令同时跑，其中一个输出 10000 字节：模型对它用 cursor 8000 读两次，再不带 cursor 读一次，等它结束后再读一次 | 同一个 cursor 两次拿到相同的字节；不带 cursor 的读取从任务自己的读取位置继续（bash 调用、task_send_input 或上一次不带 cursor 的读取停下的位置）；带显式 cursor 的读取不改变该位置；结束后照样读得到；另一个命令的输出不会混进来；读不改变任务的状态 | exec | 工具说明 | |
| CMD-I-007 | 两个后台命令 A（写出 `go` 后结束）和 B（睡 30 秒）：task_wait 两个，`condition: "any"`；再只等 B，`wait_ms: 300` | 第一次在 A 结束时返回，说明目标已经结束并点名是 A，B 仍在跑；第二次至少 300 毫秒后返回「等待时间到」，B 仍在跑、没有被停掉 | exec | 工具说明 | |
| CMD-I-008 | 用一个不存在的 task_id 调 task_read_output、task_wait、task_send_input 和 task_stop；task_stop 不给 task_id | 都失败，说明不认识这个任务（或者缺 task_id）；任务继续 | exec | 旧测试 | |
| CMD-I-009 | 命令给了 `timeout_ms: 500` 和 `yield_time_ms: 0`，自己很快以退出码 3 结束；模型过了 1 秒才用 task_wait 和 task_read_output 去看 | 两次都报告它自己的结束：退出码 3、正常退出，不说超时 | exec | v0.5.9 | |
