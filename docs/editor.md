# JadeMarkdown 编辑器：Rust 接入与 Windows 示例

JadeMarkdown 继续使用同一套 Skia 排版。编辑会话持有原始 UTF-8、选区、事务和撤销历史，不持有窗口、文件或平台控件。宿主只需依赖一个 `jade-markdown`：

| Cargo feature | 能力 |
| --- | --- |
| 默认 | 保留原有阅读器 |
| `editor` | 原始 Markdown 编辑、选区／历史、共享命令、渲染位置映射 |
| `editor-toolbar` | 可配置的图标工具栏、顺序／分组、溢出菜单和共享无障碍语义，自动开启 `editor` |

## Windows 示例

```powershell
cargo run --example windows-editor --features editor-toolbar,prebuilt-only -- .\examples\markdown-preview.md
cargo run --example windows-editor --features editor-toolbar,prebuilt-only -- --no-toolbar
cargo run --example windows-editor --features editor-toolbar,prebuilt-only -- --no-scrollbar
```

- **可视化**（Ctrl+1）：直接在排版好的正文里编辑段落、标题及可安全改写的列表／引用。新段落可先选标题、列表、引用或粗斜体，输入文字后一起写入 Markdown，一次撤销；Esc 可取消尚未写入的格式。围栏代码正文、简单行内代码和链接文字可在原始字节可精确定位时直接编辑。围栏标记等复杂语法仍受保护；不能安全改写的结构可通过「编辑源码」定位原文。
- **仅源码**（Ctrl+2）：编辑完整、未转换的 Markdown 原文。
- **双栏**（Ctrl+3）：左侧源码、右侧只读预览，滚轮和拖动滚动条都按文档位置对齐。拖动分隔线或切换视图会保留正在浏览的位置。
- **只读**（Ctrl+Shift+L）：独立于三个视图的锁。保留原来的视图、选区和滚动位置，允许滚动、选择、复制和使用大纲；不允许输入、格式化、常规保存、撤销或重做。双栏右侧无论锁定与否都不可编辑。

工具栏直接提供一级标题、粗体、斜体、链接、引用、无序／有序列表和行内代码。右侧是三个视图按钮，旁边另有只读锁；锁不加入视图单选组。二／三级标题和空间不足时的命令收入「更多命令」（Alt+M）。F10 进入工具栏，方向键移动焦点，回车执行，Esc 返回正文。Ctrl+Shift+O 打开同一个文档大纲：仅源码直接定位原文，双栏同步定位，保留选区。源位置不可靠的条目不会冒充可定位的源码行。

Ctrl+O 打开，Ctrl+S 保存，Ctrl+Shift+S 另存为，Ctrl+Z/Y 撤销／重做，Ctrl+B/I 改粗斜体。连续相邻键入一次撤销；停顿超过 500 ms、移动光标、切换编辑面会开始新一组。输入法提交、粘贴、格式和换行各自独立。源码中 Ctrl+K 插入链接语法并选中地址，不访问网址。右侧代码块的复制按钮只在启用时显示，与编辑工具栏的开关无关。复制代码走系统剪贴板；预览超链接只接受主动点击的 HTTP(S) 地址。保存遇到磁盘上的外部修改时会报告冲突，不静默覆盖。

可视化支持显式缩进的多行列表正文和显式带引用符的多行引用。嵌套叶子列表可在末尾续项（任务默认未勾选）；Tab／Shift+Tab 仅在能验证层级和相邻条目不被改挂时缩进或提升。引用可在正文中继续换行，独立引用可用 Shift+Tab 退出一层。懒续行、附带子块的结构、可能改挂其他条目的提升和终端空白引用不可视化改写，请切到源码。

源码视图中，如果选区穿过已有的同种粗体或斜体，或贴着其定界符，格式命令会拒绝而不修改选区与原文；精确选中一段受支持的现有强调可正常取消格式。

Ctrl+F 在当前窗格打开原生查找，Enter／F3 下一处，Shift+Enter／Shift+F3 上一处，Esc 关闭。源码查原始 Markdown，预览和可视化查实际排版文字（含代码正文和表格单元格，不查隐藏的链接地址、生成标签或图片描述）；切换窗格会重新查找。查找不改正文和选区，结果不依赖窗口宽度；总数带「+」表示已超过可导航的 2,048 处。Ctrl+H 打开替换：源码按源字节替换；可视化仅允许能精确映射到普通段落内同一个文本片段的命中，跨格式、表格、代码块或不确定的边界请切到源码。预览和只读视图只查找。全部替换不跳过受保护命中或使用被截断的结果；一次替换或全部替换均可一次撤销。

关闭窗口或打开另一份文档时，可选择保存、不保存或取消，默认取消。只读锁下也可明确保存上锁前的修改。取消另存为或保存失败时，不会关闭或替换当前文档。

可视化中，Enter 拆分普通段落或续写简单平级列表，空条目按 Enter 退出，标题行尾按 Enter 开始正文。新任务项默认未勾选。普通正文 Shift+Enter 是段内换行；在简单条目开头可用 Backspace 合并或退出列表，Shift+Tab 可退出平级列表。跨结构的部分选区不做推测性改写。

Ctrl+Home／Ctrl+End 定位可视化中可落光标的首尾，不一定是源码的第一个或最后一个字节。段间空隙只有对应实际、安全的空白行才可点击输入；若只是排版留白，或中间含隐藏的注释、引用定义等语法，不会猜一个插入点。文末有独立可写的空白时，可点击末尾留白续写；在那里连续按 Enter，光标会逐行推进并跟随滚动。布局还未完成时，不能把当前已排版区域的底部当作文末。

Markdown 表格可点击有明确源码位置的纯文本单元格，包括显式留空的单元格。Tab／Shift+Tab 在可编辑单元格间移动，到表格边界退出而不新增行。对每行都显式写全、两端都有竖线的顶层 Markdown 表格，可右键插入或删除行列。表头不能删除，且只能在下方新增表体行；最后一列不能删除。复杂格式格子与解析器补齐的格子不能当成普通文本直接改写。

右键、菜单键或 Shift+F10 打开原生菜单。右键针对命中的窗格，键盘针对焦点窗格；在已有选区内右击不会取消选区。支持撤销、重做、剪切、复制、粘贴、删除、全选；只读只提供复制和全选。可作用的链接／代码会添上打开链接、复制链接地址或复制代码。

可视化右键还可编辑命中对象的属性：用「链接属性」修改支持的 Markdown 链接地址，用「图片属性」修改图片地址、可安全改写的替代文字及标题，用「代码块语言」修改受支持的围栏代码块语言。修改地址本身不会访问链接。闭合、受支持的顶层 `<div>` 或普通 HTML `<table>` 可用「编辑 HTML 片段」局部修改源码；HTML 表格的单元格不能在预览表格里直接编辑，也不使用 Markdown 的行列菜单。HTML 只作为文本编辑，并按渲染器允许的标签显示，不会执行。复杂、嵌套或无法确认边界的 HTML 请改用源码。

这些结构和属性操作成功后只记一次撤销，保留正文中未涉及的原始字节；不受支持或已经过期的操作不会改正文。双栏右侧及只读视图不提供写入操作。

## Rust 宿主如何接入

```rust
use jade_markdown::{ParseOptions, Renderer, Theme};
use jade_markdown::editor::{Editor, EditorPresentation, FormatSurface, MarkdownCommand, Selection};

let renderer = Renderer::default();
let shared_reader_theme = Theme::light();
let config = EditorPresentation::new(shared_reader_theme, ParseOptions::default());
let mut editor = Editor::new("# 文档\n\n正文".into());

editor.set_event_observer(Some(Box::new(|event, source| {
    if let Some(change) = &event.edit {
        // 同步处理轻量通知；耗时更新由宿主排队。索引是原始 UTF-8 字节。
        println!("新文本：{}", &source[change.after_range.clone()]);
    }
})));

let start = editor.source().find("正文").unwrap();
editor.set_selection(Selection { anchor: start, focus: editor.source().len() })?;
if editor.can_format(FormatSurface::Source, MarkdownCommand::Bold) {
    editor.format(FormatSurface::Source, MarkdownCommand::Bold)?;
}

let view = config.visual_document(&editor);
let layout = renderer.layout_reader(view.reader(), None, 640., &config.rendered_theme);
for heading in view.reader().outline() {
    // 宿主自己选择何时滚动；取得 ID 或锚点不会启动布局或滚动。
    let y = view.reader().heading_anchor(heading.id)
        .and_then(|anchor| layout.measured_viewport_offset(anchor));
    let _ = (y, heading.text);
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

- **可视化输入**：`Editor::can_format` 与 `Editor::format` 使用同一安全规划；空选区预选格式会返回 `Ok(false)`，表示正文未变。宿主可读 `visual_typing()` 更新工具栏；随后的文字插入才发文档事件。切换编辑面应清理待输入格式。可视键盘结构用 `VisualDocument::apply_visual_input` 和 `VisualInput`，与普通插入、剪贴板分开；成功的结构编辑是一笔撤销事务。
- **文档事件**：`Editor::state()` 读取修订号、选区、未保存与历史状态。成功操作只发一次事件，可同时包含修改字节和选区变化；无变化、被锁定或过期操作不发文档修改事件。首次安装监听器不发事件。保存成功后用 `mark_saved_at(revision)` 确认，避免误把后来输入的内容标记为已保存。
- **键入与撤销**：普通键入用 `Editor::type_source` 或 `VisualDocument::type_text`，传入同一单调时钟起点的经过时间；切面或失焦调用 `end_typing_group`。输入法提交用独立的 `insert_source` / `insert`。合组只影响撤销，不合并文档事件。单次变更原字节与新字节合计超过 4 MiB 会报告 `HistoryBudgetExceeded`，正文、选区和已有撤销／重做不变；这不是文档打开大小限制。
- **剪贴板与历史**：`copy_selection` 按 `ClipboardSurface::Source` 复制原 Markdown，或按 `Visual` 复制屏幕上显示的文字；独立预览区用 `copy_rendered_selection` 传入它自己的选区。宿主负责剪贴板：粘贴调用 `paste_text`，剪切先 `prepare_cut`，系统写入成功才 `commit_cut`，失败便丢弃快照。旧文档、旧修订、已变更选区或只读状态都不会删除文字；复杂范围或超出撤销预算的剪切会在写剪贴板前拒绝。只支持纯文本，不写 HTML 或富文本格式。`Editor::select_all` 在源码和可视化编辑中均可用，独立预览使用 `VisualDocument::all_rendered_selection`；撤销和重做分别用 `undo`、`redo`，可通过 `can_undo`、`can_redo` 决定按钮状态。
- **视图事件**：可选的 `EditorViewUpdates` 由宿主在真实呈现后发布视图、独立只读状态、逻辑焦点及实际可见窗偏移；相同快照不重复通知。它不会改变正文、抢焦点或主动滚动。大纲 ID 属于当前解析文档，切换文档后应拒绝旧 ID。
- **统一样式**：阅读、预览和可视化用同一 `Renderer`、`FontConfig`、`Theme` 与 `ParseOptions`，换配置后重建布局。源码默认使用代码字体和文字行距，可以特意指定独立配置。可视化预编辑用当前标题／段落字号及实际粗斜体。正文和编辑器跟随 `Theme::body_weight`（Windows 默认请求 500，其它平台 400；字体没有对应字重时由系统选可用字重）。此设置不改变标题、粗体、代码的字重或抗锯齿方式。
- **工具栏**：`ToolbarConfig::default()` 选择默认图标布局；`ToolbarConfig::new` 接受按显示顺序排列的按钮和分组。自定义按钮使用稳定的 `CustomButtonId`，可指定可访问名称、说明、文字／图标及启用／勾选状态。宿主从 `layout_configured_toolbar` 拿到同一份测量结果来画、命中、导航、挂接无障碍，并处理返回的类型化 `ConfiguredToolbarAction`。`ToolbarConfig::new(vec![])` 高度是 0，不生成菜单、焦点或无障碍节点；不会关闭键盘快捷键或编辑能力。
- **右键菜单**：`ContextMenuRequested` 携带 Source/Visual 内容类型、独立的编辑能力与锁状态、触发方式、逻辑位置、选区和命中目标。双栏不是第三种内容类型：左侧是 Source，右侧是始终只读的 Visual。通过 `items()` 取得有类型的命令和可用状态；宿主可用 `ContextMenuRequests::set_handler` 仅观察并返回 `ShowDefault`，或返回 `Handled` 接管菜单，避免同时弹两份。激活前重新校验文档身份、修订和焦点，不对旧菜单执行操作。接口行为参考 [Electron context-menu](https://www.electronjs.org/docs/latest/api/web-contents#event-context-menu)，不依赖 Electron。
- **编辑器滚动条**：每个窗格可使用自己的 `EditorScrollbarStyle`，设置滑块宽度、手柄命中宽度、圆角、颜色和可选轨道。用 `style.measure(pane_bounds, scroll_y, max_scroll)` 取得同一份绘制／命中几何；宿主仍掌管滚动。默认外观不变；`EditorScrollbarStyle::hidden()` 不绘制、不拦截指针，也不占布局宽度。滚轮、键盘、大纲、双栏同步仍工作。只适用于编辑器的叠加式滚动条，不改变 Reader／Windows SDK 的系统滚动条。
- **接口范围**：编辑、工具栏配置和观察 API 是 Rust，Windows 示例已连接 Win32 原生菜单、系统光标、剪贴板、输入法和 UI Automation。Android、HarmonyOS、Apple 的编辑宿主和其它语言的编辑桥接还未交付。共享大纲另由现有 Rust Reader API 和 Windows Reader C SDK 提供。

Windows 回归用真实隐藏 HWND、Skia 和外部 UIA COM 客户端，覆盖三视图保位、独立锁、双栏同步、大纲跳转、代码复制事件、可配置／空工具栏及原始字节保存重开。未验证真人操作系统输入法的候选窗口或讲述人实际朗读；大文档编辑不沿用只读阅读器的性能结论。


## 编辑命令和文档快照

宿主可通过 `Editor::command_state` 读当前窗格的动作能力，并用 `Editor::execute_command` 执行。源码、可视化和预览不是同一个编辑面；预览的全选结果由宿主保留，不会改左侧编辑选区。复制只返回文本；剪切先返回计划，系统剪贴板写入成功后再调用 `commit_cut`。查找替换、文件、系统链接和实际剪贴板操作仍由各自接口或宿主管理。

异步菜单或工具栏操作保存 `EditorInteractionToken`，执行前还应校验宿主的焦点、窗格和预览选区。文档重开、内容变化、选区移走再移回或锁定状态切换都会让旧令牌过期。只读、输入法正在组词、受保护区域和未就绪投影分别返回错误，不会为拒绝的操作增加一笔撤销。

`Editor::set_change_observer` 提供文档令牌、顺序号和已知动作来源。不能确认原因的旧调用保留为 `Unspecified`，不猜测是输入法或键盘。宿主呈现之后可通过 `EditorViewUpdates::publish_scoped` 发出同一份文档的已呈现窗格、只读和待输入格式状态，不要求先排版整个文档。

大纲跳转用 `VisualDocument::editor_outline` 和 `EditorOutline::anchor`，可以校验旧大纲项并区分原始 UTF-8 字节与渲染锚点。HTML 标题可能只有可见锚点。可视命中用 `resolve_visual_hit`，其中布局的 UTF-16 位置不会被当成源码偏移；无法可靠编辑的对象可以给精确源码位置，再由宿主决定如何跳转。

使用 `EditorPresentation::preedit_style` 自定义输入法的**行内预编辑**样式：`EditorPreeditStyle` 的 `background`、`underline`、`marked_clause` 分别控制整段背景、底线和输入法标记子段的高亮，设为 `None` 可单独关闭。子段可分别指定背景和前景色，与正文选区 `Theme.selection` 独立。源码和可视化共用样式；不改变系统候选窗、组合字串提交行为或文档内容。

表格结构编辑使用 `VisualDocument::apply_table_edit(editor, position, action)`；菜单可用 `can_apply_table_edit` 探测，`position` 是当前投影中的表格单元格坐标。支持在表体上下插入行、删除表体行、左右插入列和删除列；表头只能在下方新增表体行，表头、分隔行和最后一列不会被删除。操作只接受每一行都显式写全单元格且有两端竖线的顶层 GFM 表格，不重排既有单元格、对齐标记或换行。操作只记一次撤销，过期投影、HTML 表格及有隐式单元格的表格不会被修改。只读和预览窗格由宿主禁用写操作。
