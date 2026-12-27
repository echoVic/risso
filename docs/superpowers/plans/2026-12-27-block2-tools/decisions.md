# 块 2（工具）要你决定的事

- 日期：2026-12-27。对应的清单草稿：`02-files.md`（FILE）和 `03-commands-web.md`（CMD），同一目录。
- 依据：`research/promises.md`（承诺和代码对照）、`research/history.md`（出过的 bug）、两份旧测试清单。引用的代码位置以 `3ab8ddd65` 为准。
- 结构：先是清单里标「待定」的 7 条，每条写文档怎么说、代码怎么做、有哪些选择、我推荐哪个；然后是 research 里原有的 8 条待定在这里的去向；再是 run_script 放在哪；最后是别的要你拍板的事，以及几处只要改文档、不用决定的地方。

## 一、清单里标「待定」的 7 条

### FILE-E-011 apply_patch 的两个上限（100 个操作、1 MiB）

- **文档**：README、站点 configuration 和 agent-loop 只说 apply_patch 默认关着、写之前先检查整个补丁；工具说明也没提上限。
- **代码**：`crates/orca-tools/src/apply_patch.rs:22-23`。补丁超过 1 MiB 报 `patch input exceeds 1 MiB`，超过 100 个操作报 `patch exceeds 100 operations`，什么都不写。有一条旧测试钉着。
- **选择**：
  - (a) 把这两个上限写进工具说明和站点文档，用例按现在的行为断言；
  - (b) 不对外承诺具体数字，删掉这一条，只留单测；
  - (c) 改上限。
- **推荐 (a)**：模型得知道一个补丁最多能做多少，写进说明以后，超限的失败才不让人意外。

### FILE-I-006 完成事件里约定没写的字段

- **文档**：约定（`docs/harness-contract.md:579`）只写了 `tool.call.completed` 带 name、status（completed、failed、denied）、output、truncated；站点的 jsonl-output 页也没有更多。
- **代码**：还带 id、error、exit_code、kind、改文件时的 diff 和 file_effects、terminal_source，bash 的事件还带它的命令任务；status 还会是 running、cancelled、not_implemented、indeterminate；结果被截断时另发一条 `task.status.updated`（`crates/orca-core/src/event_schema.rs:663-684`、`tool_types.rs:646-724`）。15 条旧测试钉着这些字段。
- **选择**：
  - (a) 全部写进约定，这一条逐项断言；
  - (b) 只写一部分：id（和 requested 事件对上）、error、exit_code、diff，以及 cancelled 状态；其余标为内部字段、可能会变；
  - (c) 都不写，删掉这一条，那 15 条旧测试随块删除，这些字段从此没有保护。
- **推荐 (b)**：脚本和编辑器真正会用的是这几个字段，kind 的每种取值、terminal_source、命令任务快照这类细节写进约定，只会把实现钉死。
- 连带的：FILE-E-003 等改文件的用例现在只看工作区里的文件和结果文字，没有断言 diff；选 (a) 或 (b) 后，diff 由这一条断言，不再分散到各条里。

### FILE-I-009 glob 和 grep 对隐藏文件、`.git`、忽略规则的处理不一样

- **文档**：约定只说 glob「按模式或模糊查询找文件和目录，按工作区相对路径排序」；「`.git` 总是跳过、递归时跳过隐藏文件、遵守忽略规则」只写在 grep 下面。
- **代码**：glob 的模式搜索会走进 `.git`、列出隐藏文件、不看 .gitignore，`*` 也匹配 `/`（globset 的默认行为；`crates/orca-tools/src/glob.rs:273`、`:288-321`）；模糊搜索倒是跳过隐藏文件。没有旧测试钉着这些。
- **选择**：
  - (a) 保持现状，并在文档里写明 glob 什么都列；
  - (b) glob 也总是跳过 `.git`、遵守忽略规则，隐藏文件只在模式里明写时才列；`*` 跨目录保持现状并写进说明；
  - (c) 只跳过 `.git`，别的不变。
- **推荐 (b)**：`.git` 里成千上万的对象和被忽略的构建产物只会挤占输出上限、淹没要找的文件，和 grep 一致也更好预料；`*` 改成不跨目录会打乱模型已有的用法，所以不动。选 (b) 是产品改动，按「产品错了」的流程在块 2 的 PR 里单独提交，并写发布说明。

### FILE-I-011 grep 的 `head_limit`

- **文档**：工具说明写「默认 250，0 表示不限」（`crates/orca-tools/src/registry.rs:901`）。
- **代码**：0 按 250 处理，任何值最多 1000（`grep.rs:28-29`、`:797-802`）。两条旧测试（`grep_zero_head_limit_uses_default_page`、`grep_head_limit_is_clamped_to_safety_ceiling`）钉的就是现在的行为，暂时放在单测主题 FILE-U-003 里。
- **选择**：
  - (a) 改说明：「默认 250，最多 1000；0 等于默认」；
  - (b) 改代码：0 真的不限，仍受输出上限和续页的约束；
  - (c) 改代码：0 表示「最多 1000」。
- **推荐 (a)**：一页本来就会被输出上限（默认 8 KiB）截断并给出续页提示，「不限」对模型没有实际意义，改说明最小也最诚实。决定后，那两条旧测试并入这一条。

### CMD-I-003 参数超出说明里的范围时，是夹紧还是拒绝

- **文档**：工具说明写了 `yield_time_ms` 0 到 30000、`max_output_tokens` 1 到 20000、`wait_ms` 最多 60000，read_file 的 `offset` 从 1 开始（定义里有 minimum 和 maximum）。约定说参数按「常见的 JSON Schema 对象关键字、枚举、数组和 oneOf/anyOf」校验，没提数值范围。
- **代码**：校验器不查 minimum、maximum、minItems、minLength（`registry.rs:406-454`），由工具自己夹紧：30001 按 30000，20001 按 20000，60001 按 60000，offset 0 按 1（`runtime_normal_tool.rs:1011-1020`、`:715-720`，`read_file.rs:113`）。
- **选择**：
  - (a) 保持夹紧，在约定里写明「超出范围的数值按最近的边界处理」；
  - (b) 校验器加上 minimum、maximum，超出范围按参数错误拒绝；
  - (c) 有的夹紧、有的拒绝。
- **推荐 (a)**：模型偶尔给出越界的数，夹紧能让这次调用照常完成，拒绝只会多一轮失败和重试，对用户没有好处。

### CMD-I-004 命令运行中的输出事件 `tool.output.delta`

- **文档**：约定的事件列表（`docs/harness-contract.md:204-221`）里没有它；v0.5.23 的发布说明说命令的输出在运行时就能看到（那里说的是终端界面）。
- **代码**：exec 的 JSONL 里，命令每有一段输出就发一个 `tool.output.delta`（id、chunk）；文本模式把输出原样打印（`crates/orca-runtime/src/tool_router.rs:659-663`、`orca-core/src/event_sink.rs:211-224`）。三条旧测试钉着。
- **选择**：
  - (a) 写进约定的事件列表和 jsonl-output 文档，变成承诺；
  - (b) 不写，标为可能会变的内部事件，删掉这一条；
  - (c) 只承诺文本模式的实时输出。
- **推荐 (a)**：CI 脚本和编辑器正是靠它看长命令的进度，这个事件已经发了好几个版本，写进约定才不会被无意改掉。

### CMD-I-011 web_fetch 的「最多 100,000 个字符」

- **文档**：v0.5.18 的发布说明说 web_fetch「最多返回 100,000 个字符」，代码里的注释也说字符。
- **代码**：按字节截，而且上限是「输出上限」和 100,000 字节里小的那个（`crates/orca-tools/src/web_fetch.rs:122-124`）。记录历史的运行里，超过 12,500 token 的结果整份另存，不受这个上限管；所以这个上限只在不记录历史、用户又把输出上限调到 100,000 以上时才起作用，默认设置下页面在 8 KiB 处就截断了。
- **选择**：
  - (a) 改文档：「最多 100,000 字节，并且不超过输出上限」；
  - (b) 改代码，按字符数截；
  - (c) 去掉 100,000 这一层，只用输出上限和另存的规则。
- **推荐 (a)**：改动最小，保留一道安全上限；按字节和别的工具一致，也比按字符更好预料。

## 二、research 里原有的 8 条待定在这里的去向

| promises.md 里的 ID | 这里的 ID | 现在 |
|---|---|---|
| FILE-I-004（完成事件的其他字段） | FILE-I-006 | 待定，见上 |
| FILE-I-009（glob 和 grep 不一致） | FILE-I-009 | 待定，见上 |
| FILE-I-011（grep 的 head_limit） | FILE-I-011 | 待定，见上 |
| FILE-E-019（edit 的 16 MiB 上限） | FILE-E-006 | **不再待定**：v0.2.24 的发布说明写了「Exact edits reject files above 16 MiB」，已经是写下来的承诺 |
| FILE-E-026（apply_patch 的上限） | FILE-E-011 | 待定，见上 |
| CMD-I-003（夹紧还是拒绝） | CMD-I-003 | 待定，见上 |
| CMD-I-004（`tool.output.delta`） | CMD-I-004 | 待定，见上 |
| CMD-I-011（100,000 个字符） | CMD-I-011 | 待定，见上 |

promises.md 还在单测主题 CMD-U-001 里标了一处待定：`[tools] shell_timeout_secs = 0` 时的 10 分钟上限。这一处**已经有答案**：v0.5.18 的发布说明写明「默认的 0 现在是 10 分钟硬上限，明确设的值最多一小时」。和它矛盾的只是代码注释（`crates/orca-core/src/config/mod.rs:302-306`、`:440-447` 还写着「0 表示没有管理员上限」「命令没有默认的执行期限」），改注释就行，见第五节。

## 三、run_script（code mode）放在哪

- **现状**：run_script 是内置的实验性工具，默认关着，开了以后让模型用一段脚本调 read_file、glob、grep 和 git_status。站点 configuration 有它的说明（`:346-369`），v0.5.22、v0.5.23 有发布说明。旧测试有 93 条归到块 2：`tests/workflow_contracts/script_engine_contract.rs` 49 条、`crates/orca-runtime/src/script/` 36 条，以及 `tool_turn_tests.rs`、`tool_invocation.rs`、`registry_tests.rs`、`config/file.rs` 里的 8 条。按旧测试清单的分法，其中 75 条该留作单测（脚本引擎的语义、限制和隔离，脚本里的调用，以及给人看的调用报告），16 条是能从外面看到的行为，2 条是内部细节。另有一条权限开关的测试归块 3。
- **选择**：
  - (a) 块 2 里单独一份清单（比如 `04-code-mode.md`，后面的块号再顺延一位），另起一轮写和翻转，不放进这次的 PR；
  - (b) 放进块 9（扩展）；
  - (c) 先不认领，等最后的清扫。
- **推荐 (a)**：它是建立在块 2 读工具之上的内置工具，承诺写在同一页配置文档里；近百条测试塞进最后的清扫太重，而它和 MCP、插件、钩子这些扩展也不是一回事。它的清单会以单测主题为主（脚本引擎），偏离倒三角的形状，要在清单里说明原因。

## 四、别的要你拍板的事

### 1. 块 2 拆成两份清单，后面的块号顺延一位

块 2 的行为加起来有 100 多行，按「一份清单不超过约 60 行」拆成 `02-files.md` 和 `03-commands-web.md`，和试点把块 0、1 拆开是一样的做法。这样权限与安全变成 04，以此类推，spec 的块表要改；选了第三节的 (a)，还要再顺延一位。**推荐**照此改 spec 的块表。

### 2. 碰到别的块的行，是留在块 2 还是交出去

按要求，history.md 排进前 25 的 bug 都要在块 2 有一行。其中几条的主题属于别的块：

| 行 | 碰到的块 | 为什么在这里 |
|---|---|---|
| FILE-E-001、FILE-E-002 | 3（工作区边界） | 写文件、读文件经链接越出工作区；FILE-E-001 已经先定好了 |
| CMD-E-002 里 `workdir` 写 `..` 和工作区外的绝对路径 | 3 | bash 参数自己的检查 |
| CMD-E-008 | 3（密钥） | #178：命令看不到 API 密钥 |
| CMD-E-023 里的脱敏、CMD-E-024 | 3 | 保存的大结果里的密钥、只能读本会话的结果 |
| CMD-I-010 | 3（外部内容标记） | 站点文档对 web 结果的承诺 |
| FILE-E-026、CMD-E-019 | 4（停止） | v0.5.23、v0.3.3：按 Esc 时 git_status、网页和搜索要立刻停 |
| CMD-E-006、CMD-E-015 | 4 | 超时时停掉整个进程组；workspace 生命周期的命令活过 exec |
| FILE-U-003 里 git_status 启动前就被取消（v0.5.32） | 4 | 从块 4 认领了 `git.rs` 的一条单测 |

- **选择**：(a) 留在块 2，块 3、块 4 翻转时引用这些 ID，不再另写；两份旧测试清单分给块 3、块 4、又被这些行覆盖的 11 条旧测试（名单在 `mapping-summary.md`）随块 2 删除；(b) 现在就交出去，等块 3、块 4 翻转时再写，这里的 ID 作废。
- **推荐 (a)**：这些 bug 出在工具里，测试现在就能写；等块 3、块 4 要好几轮，排进前 25 的 bug 在这期间就没有新测试守着。

### 3. 产品代码里加只在测试构建里生效的入口

DeepSeek 的搜索、抓取和 OCR 只发往 `https://api.deepseek.com`（`crates/orca-tools/src/deepseek_web.rs:15-79`），Brave 和 Exa 的地址也写死在代码里；测试用的二进制从外面改不了这些地址。CMD-I-012 到 CMD-I-016 这 5 行，CMD-E-019 的搜索那一半，以及 CMD-E-020 的「保证不会真的发到 Exa」，都需要在产品代码里加一个只在 `test-utils` 构建里编译进去的覆盖项，和 web_fetch 现有的本机放行规则（`web_fetch.rs:390-392`）一样，发布构建里没有。做法见 `prerequisites.md` 的 G3、G4。

- **选择**：(a) 加；(b) 不加，这几行删掉，行为只留在单测主题 CMD-U-005 到 CMD-U-007 里，清单 B 剩 45 行左右，DeepSeek 回退、搜索请求的形状和 OCR 缓存就只剩单测守着。
- **推荐 (a)**：spec 本来就要求网页、搜索和 OCR 的后端用本机假服务，这是唯一的办法；覆盖项只进测试构建，不改变发布出去的行为。

### 4. 后台命令的结束通知万一排不出先后

CMD-E-014 要求「命令结束」排在「模型的下一次请求」之前，而从外面没有一个信号能说明后台监督已经处理完这个结束；能想到的办法都要先确认代码里的顺序（见 `prerequisites.md` 的 G5）。如果计划阶段确认现在的顺序靠不住：

- **选择**：(a) 只留单测主题 CMD-U-003，T2（v0.5.25，排第 5 的 bug）就只有单测守着；(b) 在产品里加一个小保证：监督先把通知排进队列，再把任务标成已结束，这样「task_list 显示已结束」就意味着「通知已经排好」，测试可以照此等待；(c) 加一个测试专用的钩子。
- **推荐 (b)**：task_list 和结束通知本来就该一致，这个保证对用户也成立，不只是为了测试。

### 5. 工具定义的快照，和系统提示里讲工具的 4 条旧测试

- FILE-I-001 用一份审阅过的快照比对发给模型的全部工具定义（名字、说明、参数、默认值、范围、枚举）。改任何说明或参数都要在同一个 PR 里改快照，评审时就能看见。它替代 13 条旧测试：有的钉着某句说明，有的钉着 apply_patch 开关只多出一个定义。
- `crates/orca-runtime/src/system_prompt.rs` 有 4 条旧测试钉着系统提示里讲工具的措辞。
- **选择**：(a) 工具定义用快照，系统提示那 4 条删掉（措辞属于实测和人工评审，break-it 也不改措辞）；(b) 两样都用快照；(c) 都不用快照，只对名字、必填参数和默认值逐项断言，钉措辞的旧测试全删。
- **推荐 (a)**：工具定义是模型的接口，值得用快照守着；系统提示的措辞经常调，做成快照只会频繁改动，换不来保护。

### 6. update_plan 和 ask_user_question 的 17 条旧测试没有归属

两份旧测试清单都没把它们分给任何块（update_plan 15 条，ask_user_question 2 条，都在 `crates/orca-tools`）。约定的工具表里有这两个工具。**推荐**：ask_user_question 归块 10（约定里写了它的 JSON-RPC 回答格式），update_plan 归块 6（人看到的是计划面板；它对 DeepSeek 布尔参数的整理是纯逻辑，留单测）。

### 7. 实测：那几个评测场景是不是每次发布前都跑

FILE-L-001 和 CMD-L-001 指向 `scripts/eval/capability/scenarios/` 下的 B-l2-three-files、K-1-web-search、K-2-web-fetch、K-3-read-document-ocr，它们用真实的 DeepSeek。spec 说实测是「发布前跑的真实 API 脚本和评测」；这几个场景现在不在 `scripts/release/` 里，是不是每次发布前都跑，我没有找到记录。**推荐**把 K-1 到 K-3 加进发布前的检查：只有它们能证明真实的 DeepSeek 还接受我们发出的搜索、抓取和 OCR 请求。不加的话，CMD-L-001 就指着一个没人跑的检查，应该删掉。

### 8. `RISSO_SHELL` 没写进文档，v0.5.23 的 cmd.exe 引号问题只能留在单测

v0.5.23 修过：没有 PowerShell 7 时，命令交给 cmd.exe，每个 `"` 都变成了 `\"`。CI 的 Windows 上装着 PowerShell 7，想让 Risso 用上 cmd.exe，只能用没写进文档的环境变量 `RISSO_SHELL`（`crates/orca-platform/src/shell/resolve.rs:38-50`）。**推荐**先留在单测主题 CMD-U-004；README 说「受限会话在没有 PowerShell 7 时退回 cmd.exe」，那是块 3（沙箱）的路径，到那时再看能不能写成 E2E。另一个选择是把 `RISSO_SHELL` 写进文档，再加一条仅 Windows 的 E2E。

### 9. 外部内容的标记，块 2 和块 3 怎么分

两份旧测试清单的说法不一样：`crates/orca-tools` 那份把「web 结果夹在 external-data 标记之间」算块 2，另一份把外部内容的标记都算块 3。这里的分法是：站点文档对 web 结果的承诺放块 2（CMD-I-010、CMD-I-013），标记本身的规则（随机 id、来源怎么编码、伪造的嵌套标记）和并行抓取时的标记留给块 3。**推荐**照此分。

### 10. 一条被标成「内部细节、删除」的旧测试，其实守着出过的 bug

`crates/orca-runtime/src/tasks_tests.rs::a_workspace_lifetime_survives_a_refresh_from_disk` 在旧测试清单里标为内部细节、删除，但它守的是 history.md 里 T1 的第二个 bug（v0.5.1：重新读任务文件时丢了 workspace 生命周期，关掉对话就把服务停了）。CMD-E-015 是否也会在这种情况下变红，要看 exec 退出时会不会重读任务文件。**推荐**：break-it 检查专门试一下这个 bug；CMD-E-015 抓得到才删这条，抓不到就把它留进单测主题 CMD-U-002。

## 五、只要改文档、不用决定的地方

列在这里让你知道。我建议放进块 2 的 PR，每处一个单独的文档提交。

- 约定的工具表说 bash「Executes via `sh -c`」，实际用的是解析出来的本机 shell，Windows 上是 PowerShell 7（README:65-70，工具说明 `registry.rs:922`）。
- 约定的工具表里没有 web_fetch、read_document、apply_patch、run_script 和五个 `task_*` 工具。
- `[tools] output_truncation`（输出上限，默认 8 KiB）哪份文档都没写，FILE-E-027 和 CMD-E-012 用到了它。
- `[tools] shell_timeout_secs` 的代码注释和 v0.5.18 的发布说明矛盾，见第二节。
- 约定第 529 行讲忽略规则，没说 `.gitignore`、`info/exclude` 和全局 excludes 只在 Git 仓库里才生效，`.ignore` 和 `.rgignore` 在哪里都生效（`workspace_ignore.rs:132-166`）。
- 站点 agent-loop 页描述的工具结果对象（`status: success | error | timeout`、stdout 和 stderr、artifacts、duration_ms）、「带超时的沙箱子进程」「语义代码搜索」和「文件读写出错就换个句柄重试」，都不是产品现在的做法。
