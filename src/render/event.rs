//! 操作事件与渲染通知。
use skia_safe::Rect;
use std::sync::Arc;

/// 回调由 `Renderer::with_event_handler` 注册，供 `Layout` 克隆复用。
pub(crate) type EventHandler = Arc<dyn Fn(&Event) + Send + Sync>;

/// 通知状态：成功、失败或错误。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeStatus {
    Success,
    Failure,
    Error,
}

/// 渲染器向宿主派发的操作事件与渲染通知。
#[derive(Clone, Debug)]
pub enum Event {
    /// 宿主点击了超链接（Markdown 或 HTML）。
    LinkClick { url: String, bounds: Rect },
    /// 宿主点击了图片。
    ImageClick {
        index: usize,
        dest: String,
        alt: String,
        bounds: Rect,
    },
    /// 宿主请求复制代码块。
    CodeCopy {
        index: usize,
        language: Option<String>,
        text: String,
    },
    /// 宿主点击了任务列表标记。
    TaskClick {
        index: usize,
        checked: bool,
        bounds: Rect,
    },
    /// 开始一次布局渲染。
    RenderStarted { width: f32 },
    /// 布局渲染成功完成。
    Rendered { width: f32, height: f32 },
    /// 渲染失败通知（可恢复，例如宽度非法或图片加载失败）。
    RenderFailed { message: String },
    /// 渲染错误通知（例如 SVG 导出错误）。
    RenderError { message: String },
    /// 图片加载成功。
    ImageLoaded { dest: String },
    /// 图片加载失败。
    ImageLoadFailed { dest: String },
    /// 宿主操作结果通知，携带成功、失败或错误信息。
    Notice { status: NoticeStatus, message: String },
    /// 可视区代码块的后台语法高亮已完成，宿主可重绘当前布局显示配色。
    HighlightUpdated { blocks: usize },
}
