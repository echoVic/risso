# 03 跑命令、网络工具和保存的大结果（CMD）

模型跑命令、管后台任务、抓网页、搜索、读文档，以及工具结果太长时把它存下来让模型分页读，用的都是 Risso 的内置工具。这份清单列出这些工具上我们承诺的行为。E2E 和接口两节里的每一条对应一个自动化测试，测试名带着这一条的 ID。

- **状态**：已确认（2026-12-27）。
- **怎么读**：栏目的含义见 `00-turn.md` 开头，来源的写法见 `02-files.md` 开头（另有「提示词」，指系统提示）。场景里的命令用当前平台 shell 的写法：Unix 上是 POSIX shell，Windows 上是 PowerShell 7。
- **入口**：`exec` 指 `risso exec`，TUI 指终端界面。
- **模型**：除「实测」一节外，模型是本地的脚本化假服务，按测试的安排调用工具。
- **网络**：网页、搜索服务，以及 DeepSeek 的搜索、抓取和 OCR 接口，都是本机的假服务。测试连的不是官方端点，所以写着「官方端点下」的用例，由本机的假 DeepSeek 代替官方端点。这靠只在测试构建里编进去的地址覆盖项（DeepSeek 的三个接口和 Brave、Exa 各一个，只接受本机地址），发布构建里没有；测试默认把 Brave 和 Exa 指向一个总是回 503 的本机服务，所以没有哪个测试碰得到真的搜索服务。
- **不在这里**：读、搜、改文件，以及工具定义的快照，在 `02-files.md`；命令的批准和沙箱、停止、会话的保存、费用各在自己的块里。外部内容的标记，这里只管站点文档对 web 结果的承诺（CMD-I-010、CMD-I-013）；标记本身的规则（随机 id、来源怎么编码、伪造的嵌套标记）和并行抓取时的标记在权限与安全那一块。
- **和别的块共用的行**：CMD-E-002 里 `workdir` 写 `..` 和工作区外绝对路径的部分、CMD-E-008（密钥）、CMD-E-023 里的脱敏、CMD-E-024 和 CMD-I-010 碰到权限与安全那一块，CMD-E-006、CMD-E-015 和 CMD-E-019 碰到停止那一块。它们守的 bug 出在工具里，所以留在这里；那两块翻新时引用这些 ID，不再另写。

## E2E：模型跑命令、上网、读文档时，用户看到什么

### 跑命令

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| CMD-E-001 | 模型跑两个命令：一个往 stdout 和 stderr 都写、退出码 0；一个退出码 3 | 第一个的两路输出都交回模型，状态 completed、退出码 0；第二个这次调用失败，带着退出码 3 和输出，模型看到的结果以 `ERROR:` 开头；任务继续，最后 success、退出码 0 | exec | README、约定、工具说明 | |
| CMD-E-002 | 命令的 `workdir` 写子目录 `sub`、写不存在的目录、写 `..`、写工作区外的绝对路径；另外，一次调用里 `cd sub` 并设一个环境变量，下一次调用打印当前目录和这个变量 | 第一个在 `sub` 里运行；后三个都不启动命令（没有留下任何文件），失败并说明原因；下一次调用仍在工作区根，变量不存在（每次调用都是新的 shell） | exec | 工具说明、站点 agent-loop | |
| CMD-E-003 | 模型不给 `yield_time_ms`，跑一个 2 秒后输出并退出的命令；用 `terminal: "pty"` 跑一个 3 秒后才结束的命令；给 `yield_time_ms: 500` 跑一个 3 秒的命令 | 第一个在同一次调用里就交回 completed 和输出，不用再等；pty 那个至少 1 秒后返回 running；给了 500 的那个至少 0.5 秒后返回 running | exec | #63 | |
| CMD-E-004 | 模型用 `yield_time_ms: 0` 启动一个等工作区里出现 `go` 才写 `done.txt` 并退出的命令；接着用 task_list 看它；再写出 `go`；再 task_wait 等它 | 第一次立刻返回 running，没有退出码，带着 task_id；task_list 列出它，状态 running、没有退出码；task_wait 交回 completed、退出码 0 和输出，`done.txt` 在 | exec | README、工具说明、提示词 | |
| CMD-E-005 | 命令先打印一行，再睡 30 秒，再写一个文件：一次调用给 `timeout_ms: 500`；另一次用户在配置里设了 `[tools] shell_timeout_secs = 1`，调用给 `timeout_ms: 60000` | 两次命令都被停下，文件没有写出来，已经打印的那一行照样交回；结果说明是超时（timed_out、deadline_exceeded），第一次的时限来源是调用给的 timeout_ms，第二次是管理员的上限；从开始到返回分别至少 0.5 秒和 1 秒（Windows 上 PowerShell 启动可能就超过 0.5 秒，只检查命令被停止并按截止时间报告） | exec | README、工具说明、v0.5.18 | |
| CMD-E-006 | 命令用 `&` 起了一个普通的后台子进程和一个不理会 SIGTERM 的子进程，然后自己一直睡，调用给 `timeout_ms: 500` | 到点后命令和两个子进程都不再存在，结果说明是超时 | exec（仅 Unix） | v0.1.42、v0.5.18、v0.5.33 | |
| CMD-E-007 | 命令在后台留下一个占着输出管道的子进程，自己打印一行就退出。子进程等到模型收到下一次请求、写出 `release` 文件才退出 | 同一次调用里就交回 completed、退出码 0 和那一行，不等那个子进程，也不变成 running | exec（仅 Unix） | v0.2.24、v0.5.18 | |
| CMD-E-008 | 启动 Risso 时环境里有 RISSO_API_KEY、ORCA_API_KEY、DEEPSEEK_API_KEY、BRAVE_SEARCH_API_KEY，以及 npm 启动器设的 RISSO_INVOKED_AS 这类标记；模型让命令打印所有环境变量，用 pipe 和 pty 各跑一次 | 两次的输出里都没有这些变量，也看不到它们的值；模型服务照常收到了密钥 | exec | #178、旧测试 | |
| CMD-E-009 | 工作区里有一个假的 `bin/sh`，PATH 里它排在最前；用户在别的目录里启动 Risso，用 `--cwd` 指向这个工作区；模型跑一个命令 | 命令由系统的 shell 执行，输出是真的；假的 `sh` 没有被运行（它会留下的记号文件不存在） | exec（仅 Unix） | #71 | |
| CMD-E-010 | Risso 的 home 路径经过一个符号链接（比如 home 本身就是链接）：模型跑一个命令，再用 task_read_output 读它的输出；在记录历史的运行里，web_fetch 抓到一个超过 12,500 token 的页面，模型按结果里的路径用 read_file 读回 | 命令照常运行并交回输出，task_read_output 读得到；长页面照常被保存，结果里有保存路径，read_file 能按字节读回 | exec（仅 Unix） | v0.6.2、v0.6.7 | |
| CMD-E-025 | `RISSO_HOME` 指向一个通往实际 home 目录的符号链接，记录历史时模型跑一个命令，再启动一个后台命令，等它结束后用 task_read_output 读它的输出 | 第一个命令完成，输出交回模型。后台命令先返回 running，结束后 task_read_output 能读回它的输出 | exec（仅 Unix） | v0.6.2 | |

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

### 网页和搜索

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| CMD-E-016 | 模型用 web_fetch 抓本机的一个 HTML 页面（有标题、meta description、正文、script、style、nav、footer 和 `&amp;` 这类实体）、一个纯文本页面；再带着 prompt 抓一个分好几段的页面，一次 prompt 里的词出现在其中几段，一次都不出现；抓另一个中文页面时，一次 prompt 写「猫头鹰 海鸥」，一次只写「鹊」 | HTML 交回 `# 标题`、描述和正文，script、style、nav、footer、aside、head 里的东西不在，实体已还原；纯文本原样交回；带 prompt 时只交回含关键词的段落（关键词是 prompt 里用空白分开、至少 3 个字节的词：英文词要 3 个字母以上，一个汉字就够），都不匹配时交回全文；页面服务器每次只收到一个 GET，请求带 `User-Agent: Risso (+https://github.com/echoVic/risso)` 和 `Accept: text/html, text/plain, */*` | exec | 站点 configuration、工具说明、v0.5.18、v0.5.20 | |
| CMD-E-017 | 页面在同一个服务器上跳转 10 次才到；另一个跳 11 次；第三个跳到另一个端口；第四个返回 404，第五个返回 500，第六个的端口上没有服务 | 跳 10 次的照常拿到页面；跳 11 次的失败并说明跳转太多；跳到别的端口的被拒绝，那个端口上的服务器没有收到请求；404、500 和连不上都失败，说明 HTTP 状态或连接失败，交回的就是这次直接请求的结果；任务继续 | exec | 站点 configuration、v0.5.18 | |
| CMD-E-018 | 地址是 `file:///etc/hosts`、`ftp://` 开头的地址、带用户名和密码的本机地址、单段主机名 `http://intranet/`、以点结尾的单段主机名 `https://nas./` | 都失败，说明地址无效或不支持；本机的页面服务器没有收到任何请求 | exec | v0.5.18、v0.5.20 | |
| CMD-E-019 | 在终端界面里，模型在等一个迟迟不响应的网页（web_fetch），另一次在等一个迟迟不响应的搜索服务（web_search）；用户按 Esc | 这次调用显示为已取消（不是等到超时后失败），界面可以继续输入 | TUI（仅 Unix） | v0.3.3 | |
| CMD-E-020 | web_search 的查询词是空白 | 失败，说明需要查询词；没有向任何搜索服务发请求 | exec | 工具说明 | |

### 读文档

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| CMD-E-021 | 模型用 read_document 读一个 PDF（测试连的不是官方端点）、一个文本文件、一个不存在的 PDF | PDF 那次失败，说明要用官方 DeepSeek 端点、API 密钥，并打开 `[tools] deepseek_web`，没有任何上传；文本文件失败并指向 read_file；不存在的 PDF 失败，说读不到这个文件，不提 DeepSeek | exec | 站点 configuration、工具说明 | |

### 保存的大结果

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| CMD-E-022 | 在记录历史的运行里（默认的文本输出，以及 JSONL 加 `--save-history`），web_fetch 抓到一个超过 12,500 token 的页面；同一个页面在 JSONL 不加 `--save-history` 时再抓一次 | 记录历史时，模型拿到页面的开头和结尾和一句说明：省略了多少字节、完整内容存在 `<home>/session-results/<会话 id>/spill/` 下的哪个文件、可以用 read_file 按字节读或用 grep 搜；JSONL 完成事件的输出只有开头和结尾、标为截断、不带这句说明；不记录历史时不保存，按普通上限截成开头和结尾，结果里没有路径 | exec | README、站点 context-window、v0.5.26 | |
| CMD-E-023 | 模型按说明用 read_file（`unit: "bytes"`、offset、limit）把保存的结果分几页读回来，再按行读一段，再对它 grep；页面末尾有一段像密钥的内容 | 按字节读的各页拼起来就是页面的文本，每页不超过输出上限；按行读交回带行号的那几行；grep 交回 `行号:内容`；预览和读回的内容里那段密钥都是 `<redacted>` | exec | README、站点 context-window、工具说明 | |
| CMD-E-024 | 第二次运行（另一个会话）里，模型去读第一次运行保存的结果；再去读当前会话保存目录下一个子目录里的路径 | 都被拒绝，什么都读不到 | exec | 站点 context-window | |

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
| CMD-I-009 | 命令给了 `timeout_ms: 500`（Windows 上为 2000）和 `yield_time_ms: 0`，自己很快以退出码 3 结束；模型过了 1 秒（Windows 上为 2.5 秒）才用 task_wait 和 task_read_output 去看 | 两次都报告它自己的结束：退出码 3、正常退出，不说超时 | exec | v0.5.9 | |

### 网络工具和保存的大结果

| ID | 场景 | 期望 | 入口 | 来源 | 状态 |
|---|---|---|---|---|---|
| CMD-I-010 | web_fetch 成功和失败各一次，用 JSONL | 模型收到的页面夹在 `<external-data id="…" source="web_fetch <url>">` 和 `</external-data id="…">` 之间，id 每次调用都不同、首尾一致；JSONL 完成事件的输出里没有这两行；失败的结果不加标记 | exec | 站点 configuration | |
| CMD-I-011 | 运行不记录历史，用户把输出上限设成 200,000 字节，web_fetch 抓一个正好 100,000 字节和一个 100,001 字节的纯文本页面，都是多字节字符；再在默认的输出上限下抓那个 100,001 字节的页面 | 100,000 字节的完整交回，不标截断；100,001 字节的截成开头和结尾，连同省略标记一共不超过 100,000 字节，不切开多字节字符，标为截断；默认上限下按 8 KiB 截断：上限是 100,000 字节和输出上限里小的那个 | exec | 站点 configuration | |
| CMD-I-012 | 官方端点下，直接请求失败（连不上，比如端口上没有服务）、页面只有一个前端空壳没有正文、直接请求 404、跳转到别的网站、地址是私有的、直接请求和 DeepSeek 都失败、DeepSeek 返回 401、402、429 或 5xx，其中一次错误正文原样带回请求里的密钥 | 前两种改由 DeepSeek 的 Fetch 接口再抓一次，请求带密钥，结果第一行说明为什么。404、跳转被拒和私有地址都不重试，假 DeepSeek 没有收到请求。两边都失败时两个原因一起报，保留 DeepSeek 的原话，密钥只显示为 `<redacted>` | exec | 站点 configuration、v0.5.20 | |
| CMD-I-013 | 选搜索服务：设了 `BRAVE_SEARCH_API_KEY`；官方端点；既没有 Brave 密钥、也用不了 DeepSeek（不是官方端点，或者 `[tools] deepseek_web = false`）；DeepSeek 搜索失败；DeepSeek 和 Exa 都失败；DeepSeek 搜不到结果 | 前三种依次由 Brave、DeepSeek、Exa 回答；DeepSeek 失败时由 Exa 回答，结果开头说明；都失败时两个原因一起报；DeepSeek 搜不到时不改问 Exa，交回 `(no web search results)`；结果是编号的标题（日期）、摘要和网址，夹在来源为 web_search 的 external-data 标记之间 | exec | 站点 configuration、工具说明 | |
| CMD-I-014 | 官方端点下搜索：`count` 分别是 10 和 11，`fresh_days` 分别写 7、`7.0` 和 `"7"`，查询有 200 字；另一次不给 fresh_days，但查询里写着「最新」；DeepSeek 返回的一条摘要正好 800 字，另一条 801 字且分成多行 | 请求是 `POST /v1/tools/search`，带密钥、query 和 count（11 也按 10）；三种写法的 fresh_days 都让查询末尾加上 `after:<7 天前的日期>`，连同操作符不超过 128 字；第二次不加时效；800 字的摘要原样，801 字的截到 800 字加 `…`，标题和摘要都压成一行 | exec | v0.5.20、工具说明 | |
| CMD-I-015 | 官方端点下读一个 3 页的 PDF，其中一页没识别出文字；再用 offset 和 limit 读一段；OCR 服务先发几个空行再回复；另一次 OCR 服务返回 HTTP 200，但正文是错误 | 每页前有一行 `--- Page N ---`（按 DeepSeek 给的页码），第一行说明有的页没有文字；offset 和 limit 按识别出的文字的行算；上传是只有 purpose 和 file 两个字段的 multipart；先到的空行被忽略；正文是错误时失败，并带上 DeepSeek 的原因 | exec | 站点 configuration、工具说明、v0.5.20 | |
| CMD-I-016 | 官方端点下：同一个文件读两次；改了内容再读；识别失败后再读；读内容相同的另一个文件；下一次 exec 再读；读一个正好 100 MiB 和一个 100 MiB 多一字节的文档；`[tools] deepseek_web = false` 时再读 | 第二次不再上传；改过的、失败过的重新识别；内容相同的另一个文件和下一次 exec 都从磁盘缓存读，不上传；100 MiB 的照常上传，多一字节的被拒且不上传；开关关掉时说明原因，不上传 | exec | 站点 configuration、工具说明 | |
| CMD-I-017 | 记录历史时，页面的文字正好 12,500 token，另一次 12,501 token | 正好 12,500 的不保存，按普通上限截断；12,501 的保存 | exec | 站点 context-window | |

## 单测：纯逻辑，以及从外面触发不了的故障

这一节列的是保留下来的单测主题，不是逐条测试。

| ID | 主题 | 覆盖什么 | 在哪 | 为什么留在单测 |
|---|---|---|---|---|
| CMD-U-001 | 命令的时限怎么定 | 取调用给的 timeout_ms、`[tools] shell_timeout_secs` 和上一层的期限里最早的一个；`shell_timeout_secs` 为 0 时 10 分钟的硬上限，明确设的值最多一小时（v0.5.18） | `orca-runtime` 的 `runtime_tool_call.rs`，`orca-core` 的 `config/file.rs` | 10 分钟和一小时没法在 E2E 里等 |
| CMD-U-002 | 命令输出、任务列表和服务的生命周期 | 每个任务 32 MiB、每个会话 128 MiB、最多 256 个任务，超出后说明前面省略了多少字节，不切开多字节字符；存档的重新打开、属主锁、清理和损坏；两个进程共用一个 home 时各写各的存档，也不把对方还活着的命令当成死的（v0.5.27）；每个读的人各有 cursor；运行中的输出每 200 毫秒收集一次、最多 64 KiB；结束的命令怎么记下和读回、在任务列表里怎么描述；输出文件只放在会话自己的目录下；终端服务关闭后，workspace 生命周期的服务继续运行（Windows 上也一样）；控制台的后台任务列表只列出调用返回时还在跑的命令，停掉后仍列出并显示状态 | `orca-runtime` 的 `task_output.rs`、`task_output/`、`terminal_service.rs`、`tool_router.rs`、`task_owner.rs`、`task_view.rs`、`tasks_tests.rs` | 大小和数量太大；进程重启、锁和损坏从外面造不出来 |
| CMD-U-003 | 结束通知遇上竞态和故障 | 几个命令同时结束时先按结束时间、再按任务 id 排；和其他提醒一起时的先后；最终回答时才结束的，等下一轮再说；队列最多 64 条；早期输出已经不在时的措辞（要超过 32 MiB）；用户在界面里停掉的命令也告诉模型 | `orca-runtime` 的 `terminal_service.rs`、`controller_tests.rs`、`runtime_actor/thread_actor_shell_tasks.rs` | 命令结束和下一次请求谁先谁后，从外面排不了 |
| CMD-U-004 | 找 shell 和跑进程 | 符号链接的 BusyBox `sh` 用找到时的名字去运行（#70）；PATH 里落在工作区内的程序不拿来当 shell；Windows 上 cmd.exe 收到的引号原样不变（v0.5.23），以及按哪种 shell 的写法拼命令；选 pipe 还是 PTY；读输出时出错或崩溃照样交回；逃出进程组、占着输出管道的后代拖不住命令的结束 | `orca-platform` 的 `shell/resolve.rs`、`shell/command.rs`，`orca-tools` 的 `bash.rs`、`process.rs`，`orca-runtime` 的 `shell_session.rs` | 要 Alpine 容器（`scripts/eval/linux_shell_probe.py` 就是这样跑的）、没有 PowerShell 7 的 Windows 或不支持 PTY 的主机；CI 的 Windows 装着 PowerShell 7，要让 Risso 改用 cmd.exe 只能靠没写进文档的 `RISSO_SHELL`，受限会话在没有 PowerShell 7 时退回 cmd.exe 的那条路径到权限与安全那一块再看能不能写成 E2E；读取出错要注入故障 |
| CMD-U-005 | 网页的处理和地址规则 | HTML 转文本（标题、描述、去掉哪些元素、实体）、前端空壳和 noscript 算不算有正文、prompt 的过滤；http 升级成 https、同源的判断（加减 www、不许降级协议）；私有地址（IPv4 和 IPv6 各段、内网后缀）；哪些失败可以交给 DeepSeek 重试 | `orca-tools` 的 `web_fetch.rs` | 纯逻辑；升级成 https 后要连外网，私有和公网地址的组合在本机造不全 |
| CMD-U-006 | 搜索、DeepSeek 客户端和文档的逐页提示 | fresh_days 的取整和夹紧、旧的 freshness 写法、从查询字面推断时效（只给 Brave 和 Exa）、按本地日期算窗口；Brave、Exa、DeepSeek 各自的查询和响应解析；只有官方 https 端点加上密钥才能用 DeepSeek；网络错误说清是超时、连不上还是别的；OCR 上传的 multipart 边界不与文件内容冲突、文件名跑不出头部、超过上限的拒绝、版面标记的清理；`read_document` 在没识别出文字的页上标出 `[no text on this page]`，达到 OCR 输出上限时标明哪一页被截断（`[page N was cut short: DeepSeek OCR stopped at its output limit]`） | `orca-tools` 的 `web_search.rs`、`deepseek_web.rs`、`read_document.rs` | 纯逻辑；搜索 25 秒、抓取 60 秒、OCR 180 秒的时限没法在 E2E 里等 |
| CMD-U-007 | OCR 缓存 | 内存里最多 8 份、磁盘 64 MiB 按最近使用淘汰；坏条目重新识别；写不进磁盘时跳过；并行读同一个文件只识别一次，等着的读直接拿到第一次的失败、不再上传（v0.5.21）；正在识别的读被取消时，等着的读接手；只识别出一部分的结果不落盘；被杀掉的写入留下的临时文件一小时后清掉（v0.5.21）；缓存键保持 v1；条目只有本人可读 | `orca-tools` 的 `read_document.rs`、`ocr_disk_cache.rs` | 并行的读谁先谁后、取消落在哪一刻、淘汰和损坏，都要在同一个进程里精确安排，单个任务从外面造不出来 |
| CMD-U-008 | 保存大结果时的预览，和存不下的时候 | 按 token 算预算、说明本身也算在内、开头和结尾按 token 切、脱敏后重新计数（脱敏后放得下就不存文件）、文件名的规则（调用 id 不合规时用它的 SHA-256）；存不下时交回普通的输出 | `orca-tools` 的 `spill.rs`、`registry_tests.rs`，`orca-core` 的 `tool_types.rs` | 纯逻辑；存储失败要注入故障 |

## 实测：真实模型，发布前跑

| ID | 场景 | 期望 | 由什么覆盖 |
|---|---|---|---|
| CMD-L-001 | 在真实的 DeepSeek 上：用 web_search 搜一个词，把第一条结果的网址写进文件；用 web_fetch 抓 https://example.com，把标题写进文件；用 read_document 读一个 docx，把里面的标记写进文件 | 三个工具都被调用，写出的内容对 | `scripts/eval/capability/scenarios/K-1-web-search`、`K-2-web-fetch`、`K-3-read-document-ocr`，每次发布前的检查里跑（`docs/release-process.md`） |
