# Rune API 笔记（rev `8705dbe`）

源码位置：`/home/muyun/.cargo/git/checkouts/rune-c9b805e9ed8a3730/8705dbe`
依据：`crates/rune`、`crates/rune-core`、`crates/rune-image`、`crates/rune-text`、`crates/rune-motion`、`crates/rune-kit` 及 `examples/{hello,settings,launcher,frosted-bar,todo,shapes,fetch,drop-files,live-values,glass-card}`。
所有签名均以本 rev 源码为准；Rune 仍是 pre-release，升级 rev 后先重查。

---

## 1. 最小 app 结构

### `AppSpec<S>` 字段

```rust
pub struct AppSpec<S: 'static> {
    pub title: &'static str,
    pub size: (f32, f32),                      // 逻辑点（points）
    pub min_size: Option<(f32, f32)>,          // None => 默认 420×400
    pub init: fn() -> S,
    pub view: fn(&S, &mut Cx<S>) -> El,
    pub scenes: &'static [(&'static str, fn(&mut S))], // --scene / --list-scenes
    pub fonts: &'static [&'static [u8]],       // 空 => 内置 Inter；非空会“替换”内置 Inter
    pub families: (&'static str, &'static str),// (sans, mono)，CSS family list；默认 ("Inter","ui-monospace")
    pub setup: Option<fn(&mut S, Waker)>,      // 只调一次；拿到后台线程可用的 Waker
    pub poll: Option<fn(&mut S, f64, &mut Tx) -> bool>, // 每帧开始，参数为秒；返回 true 表示改了视图读的状态
    pub on_key: Option<fn(&mut S, &KeyEvent, &mut Tx) -> bool>, // 未被焦点控件消费的键
}

impl<S: 'static> AppSpec<S> {
    pub fn new(
        title: &'static str,
        size: (f32, f32),
        init: fn() -> S,
        view: fn(&S, &mut Cx<S>) -> El,
    ) -> Self;
}
```

### 最小可运行代码

```rust
use rune::tok::{self, motion, type_};
use rune::{AppSpec, Cx, El, col, el, text};

struct State { on: bool, count: u32 }

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let t = tok::theme(dark);
    let accent = cx.accent();
    let knob = el()
        .key("knob")
        .size(18.0, 18.0)
        .radius(9.0)
        .fill(t.knob)
        .absolute(if s.on { 18.0 } else { 2.0 }, 2.0);
    let switch = el()
        .key("switch")
        .role("switch")
        .label("Lights")
        .checked(s.on)
        .focusable(true)
        .size(38.0, 22.0)
        .radius(11.0)
        .fill(if s.on { accent } else { t.control_off })
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.on = !s.on)
        .child(knob);
    col()
        .w_full()
        .h_full()
        .center()
        .gap(16.0)
        .fill(t.bg)
        .child(text(format!("Count: {}", s.count)).font(type_::TITLE).color(t.text))
        .child(switch)
        .child(
            el()
                .key("inc")
                .role("button")
                .label("Increment")
                .focusable(true)
                .h(30.0)
                .px(12.0)
                .center()
                .radius(8.0)
                .fill(accent)
                .hover_fill(accent.alpha(0.9))
                .on_press(|s: &mut State| s.count += 1)
                .child(text("+1").font(type_::LABEL).color(t.knob)),
        )
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: &[("one", |s| s.count = 1)],
        ..AppSpec::new("Demo", (420.0, 280.0), || State { on: false, count: 0 }, view)
    });
}
```

### `App` 常用 builder

```rust
let app = rune::App::new(spec)
    .init(move || State::new())        // 替代 AppSpec::init，可捕获 handle / 服务
    .args(Vec::new())                  // 不从进程 argv 读 Rune flag
    .windowless()                      // 启动无窗口，隐含 keep_running
    .keep_running()                    // 关窗后进程/状态保留
    .release_gpu_when_closed()
    .titlebar(rune::Titlebar::new(40.0))
    .window_options(rune::WindowOptions { min_size: Some((420.0, 300.0)), ..Default::default() })
    .configured_options(rune::WindowOptions::launcher_panel())
    .macos_window(rune::MacWindowOptions::default())
    .windows_window(rune::WindowsWindowOptions::default())
    .color_scheme(rune::ColorScheme::Dark)
    .window_backdrop(rune::WindowBackdrop::None)
    .maximized(false)
    .full_screen(false)
    .fit_content_height()
    .font_smoothing(rune::FontSmoothing::Off)
    .prewarm_effects(rune::PrewarmEffects::BACKDROP_BLUR)
    .on_focus(|s: &mut State, focused: bool, _tx: &mut Tx| { /* ... */ })
    .on_ready(|_window: &rune::WindowHandle| { /* 首帧就绪，非 headless */ })
    .on_window(|_window: &rune::WindowHandle| { /* native 创建后 */ })
    .on_close(|s: &mut State, _tx: &mut Tx| { /* ... */ })
    .on_close_request(|s: &mut State, _tx: &mut Tx| rune::CloseResponse::Close) // 或 Defer
    .global_shortcut("cmd+space", |s: &mut State, _tx: &mut Tx| { /* ... */ });
let handle = app.handle(); // AppHandle<S>: Clone + Send + Sync，run 前也可用
app.run();                 // 或 app.try_run() -> Result<(), String>
```

初始化顺序：`init` 在 scene 之前；`setup` 在 `Runtime` 建好后、首帧前调用；`on_ready` 在首个原生帧呈现后调用（headless 默认不调用，`--realtime` 才调用）。

### `Cx<S>` 方法与视图约定

- `view` 每次提交重新执行；`on_press` / `on_drag` 等 handler 排队到帧之间执行，改 `&mut S`，随后重跑 `view`。hover/press 只改属性轨道，不重跑 `view`。
- 读取 `Cx::layout*` 首帧返回 `None`，布局确定后会再跑一次 view；放在 `memo` 内自动跟踪。

常用只读/声明方法：

```rust
cx.env() -> Env                         // Env { system_dark: bool, scale: f32 }
cx.system_dark() -> bool
cx.accent() -> Color
cx.focus_color() -> Color
cx.titlebar_inset() -> f32              // macOS 红绿灯占位
cx.chrome_insets() -> ChromeInsets      // { leading, trailing, height, top }
cx.full_screen_top_inset() -> f32
cx.is_maximized() -> bool
cx.is_full_screen() -> bool
cx.window_backdrop() -> WindowBackdrop
cx.window_backdrop_supported(WindowBackdrop) -> bool
cx.renderer_kind() -> RendererKind
cx.decoration_mode() -> DecorationMode  // 客户端/服务端装饰（Linux 等）
cx.tiled_edges() -> Option<TiledEdges>
cx.window_actions() -> WindowActions
cx.safe_area() -> [f32; 4]              // [top, right, bottom, left]
cx.keyboard_inset() -> f32
cx.system_languages() -> &[String]
cx.locale() -> Option<&str>
cx.scroll_bars() -> ScrollBars
cx.system_reduced_motion() / system_reduced_transparency()
cx.system_increased_contrast() / system_contrast()
cx.system_text_scale() -> f32
cx.pointer_locked() -> bool
cx.pointer_mode() -> PointerMode
cx.hover_none() / touch_controls() -> bool
cx.layout(key) -> Option<[f32; 4]>      // [x,y,w,h]，滚动前
cx.layout_with(key, f) / layout_size(key)
cx.window_layout(key) -> Option<[f32; 4]> // 滚动后
cx.anchor_placement(key) -> Option<(Side, Align)>
cx.caret(key) -> Option<[f32; 4]>
cx.selection_rects() -> Vec<[f32; 4]>
cx.field_selection_rects(key) -> Vec<[f32; 4]>

// 视图声明（每次 view 都设置）
cx.foreground(color)
cx.press_cursor(Cursor::Pointer)
cx.focus_ring(width, offset, color)
cx.web_focus()
cx.press_on_return()
cx.reduced_motion(bool)
cx.time_scale(f32)
cx.zoom(k)
cx.caption_color(color)                 // 自绘标题栏的 Windows 符号色
cx.titlebar_height(points)
cx.set_titlebar(Titlebar)
```

---

## 2. 多窗口

### `run_windows` 与 `WindowSpec`

```rust
pub fn run_windows<I: IntoIterator<Item: Into<AnyWindowSpec>>>(
    factory: impl FnOnce(&[Display]) -> I + 'static,
);
pub fn run_windows_with<I: IntoIterator<Item: Into<AnyWindowSpec>>>(
    options: RunOptions,
    factory: impl FnOnce(&[Display]) -> I + 'static,
);
pub fn run_windows_with_args<I: IntoIterator<Item: Into<AnyWindowSpec>>>(
    options: RunOptions,
    args: impl IntoIterator<Item = String>,
    factory: impl FnOnce(&[Display]) -> I + 'static,
);
pub fn try_run_windows_with(...) -> Result<(), String>;
pub fn try_run_windows_with_args(...) -> Result<(), String>;
```

```rust
pub struct WindowSpec<S: 'static> {
    pub key: String,
    pub app: App<S>,
    pub options: WindowOptions,
    pub on_created: Option<Box<dyn FnOnce(WindowHandle)>>,
}

impl<S: 'static> WindowSpec<S> {
    pub fn new(key: impl Into<String>, app: AppSpec<S>) -> Self;
    pub fn from_app(key: impl Into<String>, app: App<S>) -> Self;
    pub fn state(self, state: S) -> Self;             // 替换初始状态
    pub fn options(self, options: WindowOptions) -> Self; // 会重置 macos/windows native options
    pub fn configured_options(self, options: ConfiguredWindowOptions) -> Self;
    pub fn map_app(self, f: impl FnOnce(App<S>) -> App<S>) -> Self;
    pub fn on_created(self, f: impl FnOnce(WindowHandle) + 'static) -> Self;
    pub fn boxed(self) -> AnyWindowSpec;              // 混合不同 S 类型
    // 转发标题栏、颜色、prewarm、on_focus、on_close、on_ready、on_rest 等
    pub fn titlebar(self, titlebar: crate::Titlebar) -> Self;
    pub fn chrome(self, chrome: crate::Chrome) -> Self;
    pub fn on_ready(self, f: impl FnMut(&WindowHandle) + 'static) -> Self;
}
```

每个窗口独立 retained tree、状态、焦点、动画时钟与重绘；共享 GPU device。`run_windows` 返回多个 `WindowSpec` 或 `AnyWindowSpec`（不同类型用 `.boxed()`）。用 `WindowSpec::from_app("key", App::new(spec).keep_running())` 让该窗口关闭后保留状态/可重开；默认窗口关闭即移除，最后一个窗口关闭时事件循环结束。

### `WindowOptions`

```rust
#[derive(Clone, Debug)]
pub struct WindowOptions {
    pub transparent: bool,             // 透明窗口（GPU / alpha surface）
    pub borderless: bool,              // 无系统边框标题栏
    pub click_through: bool,           // 点击穿透
    pub always_on_top: bool,
    pub visible: bool,                 // 默认 true；false 初始隐藏
    pub position: Option<(i32, i32)>,  // 物理桌面像素，可为负
    pub physical_size: Option<(u32, u32)>, // 物理像素，覆盖 AppSpec 的逻辑 size
    pub min_size: Option<(f32, f32)>,  // 逻辑点；None 继承 AppSpec::min_size
    pub max_size: Option<(f32, f32)>,  // 逻辑点
    pub resizable: bool,               // 默认 true
}
```

- `WindowOptions::default()` 全 false/None/visible=true/resizable=true。
- `WindowOptions::launcher_panel() -> ConfiguredWindowOptions`：隐藏、无边框、透明、不可 resize、min_size (0,0)，macOS 设为非激活 launcher panel。
- `WindowOptions::overlay(&Display) -> WindowOptions`：透明、无边框、置顶、点击穿透，铺满指定 display。
- `WindowOptions::macos(MacWindowOptions) -> ConfiguredWindowOptions`
- `WindowOptions::windows(WindowsWindowOptions) -> ConfiguredWindowOptions`
- `ConfiguredWindowOptions::macos(|m| ...)` / `.windows(|w| ...)` 可链式补充。
- 逻辑点 vs 物理像素：`AppSpec::size`、视图布局、`min_size/max_size` 用 points；`position`、`physical_size`、`Display.position/size` 用物理像素。

### 平台原生窗口选项

```rust
MacWindowOptions::default()
    .nonactivating_panel(true)
    .shadow(true)
    .level(3)
    .collection_behavior(bits)
    .corner_radius(16.0) / .corner_curve_circular()
    .accepts_first_mouse(false)
    .represented_file(path) / .title_from_file(true) / .document_edited(true)
    .show_title(true)
    .color_space(MacColorSpace::Srgb | MacColorSpace::Unmanaged)
    .exclude_from_capture(true);

WindowsWindowOptions::default()
    .exclude_from_capture(true)
    .no_activate(true)        // WS_EX_NOACTIVATE
    .tool_window(true)        // WS_EX_TOOLWINDOW，不进任务栏/Alt-Tab
    .undecorated_shadow(true);
```

### 打开 / 关闭 / 聚焦 / 多窗口通信

```rust
// 1) 主窗口内用 App::window 加一个次级窗口（同一事件循环）
let mut app = rune::App::new(main_spec);
let (settings, settings_window) = app.window(
    rune::WindowSpec::new("settings", settings_spec)
        .options(rune::WindowOptions { visible: false, ..Default::default() }),
);
let settings_in_state = settings.clone();
app = app.init(move || Main { settings: settings_in_state, ..Default::default() });
settings.update(|s: &mut Settings, _tx| s.reload());
settings_window.open();   // 或 settings.open()/show()/focus()
app.run();

// 2) 动态再开一个窗口（在 UI 线程：handler / update / on_ready；headless 不打开）
let handle: WindowHandle = rune::open_window(WindowSpec::new("doc-2", spec2));

// 3) 窗口 handle
// AppHandle<S>（App::handle / App::window 返回）：Clone + Send + Sync
handle.open();               // 显示 + 聚焦/激活（不存在则创建）
handle.show();               // 显示但不抢焦点
handle.hide();
handle.focus();              // 聚焦/激活已显示窗口
handle.activate(token);      // Wayland/X11 激活 token
handle.close();              // 如点击关闭按钮（on_close 运行）
handle.minimize();
handle.quit();               // 退出整个事件循环
handle.relaunch();
handle.wake();               // 唤醒事件循环以跑 poll
handle.update(|s, tx| { /* UI 线程执行，下一帧提交 */ });
handle.update_if(|s, tx| -> bool { true }); // 返回 false 则无状态变化不重绘
handle.is_visible() / window_error() / set_color_scheme() / set_dock_icon()

// WindowHandle（App::window / open_window / WindowSpec::on_created）
window.open() / show() / hide() / focus() / activate(token) / close();
window.resize((w, h)) / resize_instant();
window.set_size_limits(min, max) / set_aspect_ratio(ratio);
window.set_position((x, y)) / set_logical_position((x, y));
window.center() / set_visibility / set_color_scheme / set_window_backdrop;
window.set_always_on_top(bool) / set_click_through(bool) -> Result<(), String>;
window.set_exclude_from_capture(bool) / set_resize_anchor / set_taskbar / flash;
window.with_raw_handle(...) / with_raw_display_handle(...) / window_number();
```

当前窗口内，handler 通过 `Tx` 发请求：

```rust
tx.close_window();       // 关当前窗口；on_close 运行
tx.quit();               // 退出整个 app
tx.relaunch();
tx.minimize();
tx.toggle_maximized();
tx.toggle_full_screen();
tx.set_full_screen(bool);
tx.set_title("Draft — Notes");
tx.set_color_scheme(ColorScheme::Dark);
tx.set_window_backdrop(WindowBackdrop::Blur);
tx.resize_window((w, h)) / resize_window_instant((w, h));
tx.center_window();
tx.set_window_size_limits(min, max);
tx.set_window_aspect_ratio(Some((w, h)));
tx.drag_resize_window(ResizeEdge::SouthEast);
tx.focus("key", ring) / blur() / focus_when_shown("key", ring);
```

状态共享/消息：
- `run_windows` 的每个窗口是独立 `S`；可共享 `Live<T>` / `LiveText` / `Arc<Mutex<...>>` / 服务对象（`WindowSpec::state(state)` 给不同初值）。
- 跨窗口定向消息最直接：把一个窗口的 `AppHandle<OtherState>`（或 `WindowHandle`）存进另一个窗口的 `S`，在 handler 里 `handle.update(|other, tx| ...)` / `handle.focus()` / `handle.open()`；`AppHandle` 是 `Send + Sync`。
- 后台线程也可持有 `AppHandle` 调 `update` / `wake`；或 `Waker` + `AppSpec::poll`。
- `Live` 值变化会唤醒所有订阅它的可见窗口，适合高频共享（光标、计时、状态）。

### 自定义标题栏 / 窗口拖动 / 缩放 / 最小化 / 最大化 / 关闭

优先方案（推荐用于自绘标题栏）：`App::titlebar(Titlebar::new(height))`（或 `WindowSpec::titlebar`）。

```rust
Titlebar::new(height)
    .traffic_lights(x, y)   // macOS 红绿灯位置
    .controls(false)        // 隐藏系统绘制在标题栏上的控制按钮，自己画
```

- macOS：full-size content view + 透明标题栏，Rune 保留红绿灯；`Chrome { full_size_content, traffic_lights, drag_regions }` 进一步控制（`drag_regions: true` 时仅 `.window_drag()` 区域可拖）。
- Windows：去掉原生标题栏，但保留 resize 边缘、Aero Snap、Alt+Space 窗口菜单；Rune 在右侧画最小化/最大化/关闭按钮（除非 `controls(false)`）。
- Linux Wayland（GNOME 等无服务端 frame 的合成器）：Rune 画桌面 button-layout 指定的圆形按钮，窗口边缘内缩 5pt 区域可 resize；`.window_drag()` 可拖动/双击最大化/右键窗口菜单。X11、KDE、Sway、Hyprland 等保留原生 frame；`RUNE_LINUX_FRAME=0/1` 可覆盖。
- 视图中用 `cx.chrome_insets()` 的 `leading/trailing/height/top` 避开系统控件；`cx.set_titlebar(...)` / `cx.titlebar_height(...)` 可运行时调整。

```rust
fn my_titlebar(cx: &Cx<State>, t: &tok::Theme) -> El {
    let ins = cx.chrome_insets();
    let max_label = if cx.is_maximized() { "Restore" } else { "Maximize" };
    row()
        .key("titlebar")
        .h(ins.height.max(40.0))
        .w_full()
        .pl(ins.leading.max(12.0))
        .pr(ins.trailing.max(12.0))
        .center_y()
        .justify_between()
        .window_drag() // 按住此区域移动窗口；双击最大化/缩放
        .child(text("Launcher").font(type_::TITLE).color(t.text))
        .child(
            row().gap(4.0)
                .child(btn("min", "Minimize", |_, tx| tx.minimize()))
                .child(btn("max", max_label, |_, tx| tx.toggle_maximized()))
                .child(btn("close", "Close", |_, tx| tx.close_window())),
        )
}
```

无边框窗口 + 自绘拖动/缩放（launcher 用法）：

```rust
WindowOptions {
    visible: false,
    borderless: true,
    transparent: true,
    resizable: true,
    min_size: Some((360.0, 140.0)),
    ..Default::default()
}
// 拖动条：
row().h(56.0).w_full().px(18.0).center_y().window_drag()
// 8 向缩放握把（每个角/边一个）：
el().key("resize-se").pin(None, None, Some(0.0), Some(0.0))
    .size(12.0, 12.0).window_resize(rune::ResizeEdge::SouthEast)
```

注意：`WindowOptions { borderless: true }` 在 Windows 上不提供 OS resize 边框与 Aero Snap；需要这些功能时用 `App::titlebar`（或 `Titlebar::new(h).controls(false)`）。`El::window_resize` 在 macOS、overlay、headless 下无效；macOS 无边框窗口的一些系统行为（如最小化）也受限。

---

## 3. El 布局与样式

### 构造与布局

```rust
pub fn row() -> El;   // flex-direction: row
pub fn col() -> El;   // flex-direction: column
pub fn el() -> El;    // plain box，row 方向
pub fn text(content: impl Into<String>) -> El;
pub fn spacer() -> El;
pub fn rich(content: impl Into<String>, spans: Vec<Span>) -> El;
pub fn icon(i: &'static Icon, size: f32) -> El;
pub fn canvas(shape: Shape) -> El;
pub fn rule(width: f32, color: Color) -> El;
pub fn hairline(color: Color) -> El;
pub fn text_input(edit: &TextEdit, style: TextStyle) -> El;
```

没有 `stack()` / `z()` / `.position()` builder。Rune 默认 **display:flex, position:relative, flex-shrink:0, box-sizing:border-box**；层叠规则：

- 子元素按树顺序绘制/命中；后面盖前面。
- `.absolute(left, top)`：相对父元素 padding box 绝对定位（出流）。
- `.pin(left: Option<f32>, top: Option<f32>, right: Option<f32>, bottom: Option<f32>)`：`None` 表示该边自由；同时给左右/上下会拉伸。
- `.paint_order(i16)`：等价兄弟间 CSS `z-index`（同 order 按树序，仍在父级层内）。
- `.raise()`：把整个元素及其子树抬到窗口最上层（布局/焦点/Tab 顺序不变）。
- `.above(key, gutter)` / `.anchored(key, side, align, gap)` / `.anchored_fit(...)`：锚定浮层；`El::modal(click_outside, dismiss)` 陷阱焦点/Tab/Escape/背景 inert。

布局尺寸/间距/对齐：

```rust
El::w / h / size / w_full / h_full / w_frac / h_frac / w_fit / h_fit
    / aspect_ratio / aspect_fit
    / min_w / min_h / max_w / max_h
El::grow(f32)       // flex: g 1 0（basis 0）；占父剩余主轴空间
El::shrink()        // flex-shrink:1 且自动 min-width->0（不改 min-height）
El::padding / px / py / pt / pr / pb / pl
    / margin: ml / mr / mt / mb / mx / my / gaps(row, col) / gap(g)
El::center / center_y / items_start / items_end / items_center / items_stretch
    / justify_start / justify_center / justify_between / justify_end
    / justify_around / justify_evenly / flex_wrap
    / self_start / self_center / self_end / self_stretch / self_auto
El::equal_columns(n) / auto_fit_columns(min_w) / auto_fill_columns(min_w) / grid_cell(col)
El::scroll(ScrollSpec) / scroll_x() / scroll_xy()
    // ScrollSpec { stick_bottom: bool }; ScrollSpec::default() / ::stick_bottom()
El::on_scroll_offset(|pos: ScrollPos| ...)
    // ScrollPos { offset:[f32;2], max, viewport, drawn, direction, source: ScrollSource }
```

**布局坑（源码 README 明确警告）**：
1. `.grow(g)` 是 `flex: g 1 0`，basis=0；在 auto-height 的 column 里没有剩余空间，`.grow(1.0).scroll(...)` 会塌成 0 高。祖先必须有确定高度（`.h(...)`, `.h_full()`, 或父级 grow），或至少 `.min_h(...)`。
2. 嵌套纵向 flex column 默认 `min-height:auto` 会顶到内容高度导致内部 scroll 不滚动；从有界高度祖先到 scroll viewport 之间的每层 column 都要 `.min_h(0.0)`。
3. border 默认不占布局空间（绘制在 fill 上、盒子内侧）；需要 CSS 式占位时加 `.border_layout()`。
4. `.truncate()` 等单行截断会设置 `flex-shrink:1` 并将自动 `min-width` 置 0，但**不会**将 `min-height` 置 0。

### 视觉样式

```rust
El::fill(Color)
El::radius(f32) / corners([tl, tr, br, bl]) / continuous_corners()
El::border(width, Color) / border_sides([top, right, bottom, left], Color)
    / border_layout() / border_gradient(width, top, bottom)
    / border_dash(dash, gap) / border_dash_phase(phase)
El::shadow(y, blur, Color)          // blur = CSS blur = 2σ
El::box_shadow(Shadow)              // 支持 offset/spread/inset
El::outline(width, offset, Color)
El::gradient(top, bottom)           // 180deg 垂直线性渐变
El::linear_gradient(angle_rad, stops: impl AsRef<[(f32, Color)]>)
El::radial_gradient(center: [f32;2], radius: f32 | [f32;2], stops)
El::opacity(0.0..=1.0)
El::layer_opacity(alpha)            // 子树作为一层合成（类 CSS opacity）
El::dim(alpha)                      // 逐绘制叶降低 alpha，不做组层
El::blur(sigma)                     // 子树高斯模糊，sigma 点
El::clip_soft(fade)                 // 四边柔和裁剪/渐变边
El::clip_rounded(radius) / clip_corners([f32;4])
El::clip_fade(l, t, r, b) / clip_fade_linear(l, t, r, b)
El::cutout_circle(center, inner, outer) / cutout_circles(iter)
El::hover(Color) / press(Color)     // 叠加深色/浅色覆盖层
El::hover_fill(Color) / press_fill(Color)       // 替换 fill（transparent 是真覆盖）
El::hover_border(Color) / press_border(Color)
El::hover_group() / group_opacity(rest, hovered) / group_color(Color)
El::scale(k) / rotate(radians) / origin(x, y)   // origin 默认 (0.5, 0.5)
El::offset(x, y)                    // 视觉平移但不改布局
El::press_scale(0.97) / press_offset(x, y)
El::cache() / cache_key(u64)        // 子树离屏光栅缓存
El::pixel_snap(bool) / hairline()
El::backdrop_blur(sigma)            // 毛玻璃：模糊同窗口内该元素后面的内容
El::system_material(SystemMaterial::{Glass, Popover, Sidebar})
    / system_material_with(material, MaterialParams)
```

- **毛玻璃**：`El::backdrop_blur(8.0).fill(tint)` 在**所有平台**模糊同一窗口内元素后面的内容（`tint` 作为罩色）；`sigma=0` 关闭；系统“减少透明度”开启时跳过 blur 只画 fill。首次使用前可 `app.prewarm_effects(PrewarmEffects::BACKDROP_BLUR)`（`prewarm_effects(true)` 预热全部四类效果）。
- **`El::system_material`** 是窗口后的系统材质：macOS 原生视图；Linux Wayland 透明 GPU 窗口通过合成器 blur 协议（无 tint，需要 translucent fill 作为 tint）；Windows 11 需 opt-in feature `windows-system-material`；X11/其他/headless 回退到 fill 或中性 tint。
- **整窗背景材质**：`App::window_backdrop(WindowBackdrop::{Mica, MicaAlt, Acrylic, Blur})`，配 `WindowOptions { transparent: true, .. }`；`Blur` 仅 Linux Wayland，`Mica*`/`Acrylic` 仅 Windows 11。
- 渐变：`linear_gradient` 角度按 CSS 约定：`0.0` 向上、`PI/2` 向右、`PI` 向下；`stops` 最多 16 个 `(t, Color)`，`t` 在 `0.0..=1.0`；`border_gradient` 只支持 top->bottom。渐变画在 `.fill(..)` 之上、hover/press 覆盖与 border 之下，受 `radius`/`opacity`/`blur` 约束。

### 文字元素样式（详见第 5 节）

```rust
text("...").font(TextStyle::new(14.0, 500.0).lh(20.0))
    .color(t.text)
    .wrap() / .nowrap() / .wrap_anywhere()
    .truncate() / .truncate_middle() / .truncate_head() / .truncate_fade()
    .max_lines(n) / .elide_middle() / .elide_head()
    .align(Align::Start | Center | End) / .align_y(Align)
    .text_case(TextCase::Uppercase | ...)
    .selectable(true) / .selectable(false)
    .live_text(&live_text)
    .a11y_hidden()
```

### 命中、语义、光标、焦点

```rust
El::hit()                     // 标记绘制矩形为原生 overlay 输入区；不添加 handler
El::role("button" | "switch" | "slider" | "textbox" | "dialog" | ...)
El::label("Accessible name") / label_static("...")
El::checked(bool) / checked_mixed() / disabled(bool) / a11y_hidden()
El::range_value(value: f64, min: f64, max: f64) / range_step(step: f64)
El::focusable(bool) / tab_index(i32) / autofocus()
El::focus_group() / focus_selected(bool) / focus_follows()
El::focus_ring(width, offset, Color) / focus_ring_radius(r)
    / focus_fill(Color) / focus_border(Color)
El::default_button() / press_on_return()
El::on_focus_change(|s, focused, tx| ...) / on_focus_within_change(...)
El::cursor(Cursor::Pointer | Default | Text | Grab | Grabbing | AllScroll
    | NotAllowed | ResizeEw | ResizeNs | ResizeNwse | ResizeNesw
    | ResizeN | ResizeE | ResizeS | ResizeW | Alias | Copy | Wait ...)
    // Cursor::Image(CursorImage::png(include_bytes!("...png"), [hot_x, hot_y]))
El::inert()                   // 绘制但不接输入/焦点/指针
```

- 有 `on_press` / `on_drag` / `on_hover` / 文本 / `.hit()` 等的元素才作为命中目标；`on_press` 默认把默认 `group` role 提升为 `button`。
- `Cx::press_cursor(Cursor::Pointer)` 可给整个视图所有可点击控件统一手型光标。

### 图片 / Pixels / SVG / 像素风

```rust
El::pixels(&pixels: &Pixels)
El::pixels_fit(&pixels: &Pixels, fit: SurfaceFit::{Fit, Fill})
El::pixels_wrap(&pixels: &Pixels, rect: [f32; 4], wrap: PixelsWrap::{Repeat, Mirror, Extend})
El::pixels_tile(&pixels: &Pixels, tile: [f32; 2])
El::pixels_tint(Color)
El::image_filter(ImageFilter::{Linear, Nearest}) // 默认 Linear；像素画用 Nearest
```

- `.pixels(...)` 把图像拉伸/裁切到元素矩形；只设宽或只设高时，另一边按图像宽高比自动确定（解码完成后更新）。
- `.pixels_fit(..., SurfaceFit::Fit)` 保持比例完整放入（letterbox）；`Fill` 覆盖裁切。
- `.image_filter(ImageFilter::Nearest)` 从 mip 0 最近邻采样（等价 CSS `image-rendering: pixelated`），适合像素画/放大 sprite。
- `Pixels` 是底层可写像素句柄：`Pixels::new()`、`px.set(width, height, rgba8_vec)`、`px.signature()`；`Image::pixels()` 返回 `&Pixels`，也支持 `Pixels::replace` / `ImageCache::rgba_into` 在不重建 view 的情况下更新内容。
- SVG：`ImageCache::svg(bytes, size_pt, scale)` 或 `load_scaled`/`file`（`.svg`/`.svgz` 或内容嗅探）；`icon(&'static Icon, size)` 是预置图标目录的 SVG（`.color(...)` 着色）。

---

## 4. 交互与状态

### Handler 签名

```rust
El::on_press<S: 'static>(self, f: impl Fn(&mut S) + 'static) -> Self
El::on_press_tx<S: 'static>(self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self
El::on_press_tx_any(self, f: impl Fn(&mut Tx) + 'static) -> Self
El::on_double_press / on_double_press_tx
El::on_background_press / on_background_press_tx   // 不改变 role、不成为按钮
El::on_secondary_press(|s, p: PointerPress, tx| ...)
El::on_secondary_press_local(|s, p: PointerEvent, tx| ...)
El::on_drag<S: 'static>(self, f: impl Fn(&mut S, &mut Drag, &mut Tx) + 'static) -> Self
El::on_drag_any(self, f: impl Fn(&mut Drag, &mut Tx) + 'static) -> Self
El::on_key<S: 'static>(self, f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static) -> Self
El::on_key_preview<S: 'static>(self, f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static) -> Self
El::on_key_up / on_physical_input
El::on_hover(|s| ...) / on_hover_change(|s, inside: bool, tx| ...)
El::on_pointer_move(|s, p: PointerPress| ...)
El::on_pointer_move_local(|s, p: PointerEvent, tx| ...)
El::on_wheel(|s, e: WheelEvent, tx| -> bool)
El::on_scroll_offset(|pos: ScrollPos| ...)          // 没有 on_scroll；滚动用 scroll() + 此回调
El::on_layout / on_layout_tx / on_drawn_layout / on_drawn_layout_tx
El::on_visible(|s, bool, tx| ...) / on_mount(|s, tx| ...)
El::on_drop_files(|s, &[PathBuf], tx| ...) / on_drop_hover / accepts_drag / accepts_extensions
```

**重要**：`on_drag_start` / `on_drag_end` **只用于 `El::drag_out`（跨窗口/系统拖拽）**，不是普通 `on_drag` 的开始/结束回调。

```rust
El::on_drag_start<S: 'static>(self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self
El::on_drag_end<S: 'static>(self, f: impl Fn(&mut S, DragOutcome, &mut Tx) + 'static) -> Self
```

普通拖拽用 `on_drag` 的 `Phase::Down / Move / Up`；`Up` 时要检查 `Drag::cancelled()`。

```rust
pub enum Phase { Down, Move, Up }

pub struct Drag {
    pub phase: Phase,
    pub x: f32, pub y: f32,       // 元素本地布局点（左上角为原点）
    pub w: f32, pub h: f32,
    pub start_x: f32, pub start_y: f32,
    pub dx: f32, pub dy: f32,     // 相对按下的窗口点位移
    pub data: f32,                // 整个手势共享的 scratch（可存原始值）
    pub clicks: u32,
}
impl Drag {
    pub fn cancelled(&self) -> bool;
    pub fn window_point(&self) -> [f32; 2];
    pub fn screen_point(&self) -> Option<(i32, i32)>;
    pub fn direction(&self) -> Direction;
}
```

其他调整：`.drag_threshold(points)`、`.press_on_down()`、`.touch_drags_at_once()`、`.touch_drag_axis(horizontal)`、`.pointer_buttons([PointerButton::Middle | Secondary | ...])`。

### 滑块（自绘，`on_drag`）

```rust
fn slider(s: &S, cx: &mut Cx<S>, t: &tok::Theme, accent: Color) -> El {
    let w = 180.0;
    let knob = 16.0;
    let frac = s.value.clamp(0.0, 1.0);
    let x = frac * (w - knob);
    el()
        .key("volume")
        .role("slider")
        .label("Volume")
        .range_value(f64::from(s.value), 0.0, 1.0)
        .focusable(true)
        .size(w, 24.0)
        .on_drag(|s: &mut S, d: &mut Drag, tx: &mut Tx| {
            let travel = (d.w - knob).max(1.0);
            let value_at = |x: f32| ((x - knob * 0.5) / travel).clamp(0.0, 1.0);
            match d.phase {
                Phase::Down => {
                    d.data = s.value;              // 取消时恢复
                    s.value = value_at(d.x);
                }
                Phase::Move => {
                    s.value = value_at(d.x);
                    tx.instant();                  // 拖动即时跟手，不走弹簧
                }
                Phase::Up => {
                    if d.cancelled() {
                        s.value = d.data;
                    } else {
                        s.value = value_at(d.x);
                    }
                }
            }
        })
        .child(el().absolute(0.0, 10.0).size(w, 4.0).radius(2.0).fill(t.control_off))
        .child(el().absolute(0.0, 10.0).size(frac * (w - knob) + knob * 0.5, 4.0).radius(2.0).fill(accent))
        .child(el().absolute(x, 4.0).size(knob, knob).radius(knob / 2.0).fill(t.knob).shadow(1.0, 3.0, t.knob_shadow))
}
// 键盘/无障碍：再加 .on_step(|s, delta, _| s.value = (s.value + delta as f32 * 0.05).clamp(0.0, 1.0))
//              .on_step_limit(|s, max, _| s.value = if max { 1.0 } else { 0.0 })
//              .on_set_value(|s, v, _| s.value = v as f32)
```

### 开关（el + absolute + on_press，来自 settings/hello）

```rust
fn toggle(s: &S, t: &tok::Theme, accent: Color) -> El {
    let (w, h, k) = (38.0, 22.0, 18.0);
    let inset = (h - k) / 2.0;
    el()
        .key("switch")
        .role("switch")
        .label("Enabled")
        .checked(s.on)
        .focusable(true)
        .size(w, h)
        .radius(h / 2.0)
        .fill(if s.on { accent } else { t.control_off })
        .motion(rune::tok::motion::SNAPPY)
        .on_press(|s: &mut S| s.on = !s.on)
        .child(
            el()
                .key("knob")
                .size(k, k)
                .absolute(if s.on { w - k - inset } else { inset }, inset)
                .radius(k / 2.0)
                .fill(t.knob)
                .shadow(1.0, 3.0, t.knob_shadow),
        )
}
```

### 输入框 `text_input`

```rust
let field = text_input(&s.query, type_::BODY.lh(24.0))
    .key("query")
    .label("Search notes")
    .single_line()                 // 默认是多行；单行必须调用
    .grow(1.0)
    .color(t.text)
    .placeholder("Search notes", t.text_secondary)
    .caret(t.text, accent.alpha(0.25))
    .on_edit(|s: &mut S| &mut s.query)   // 绑定 TextEdit，编辑直接写回 s.query
    .on_input_change(|s: &mut S, _tx| { /* 文本已更新 */ })
    .on_input_key(|s: &mut S, ev: &KeyEvent, tx: &mut Tx| -> bool {
        match ev.key {
            Key::Escape => { tx.close_window(); true }
            Key::Down => { /* 选择下一项 */ true }
            _ => false,
        }
    })
    .on_submit(|s: &mut S, _tx| { /* 单行 Enter / 多行段落 Enter */ });
```

`TextEdit`（`rune::TextEdit`）：

```rust
pub struct TextEdit { pub text: String, pub focused: bool, ... }
TextEdit::new(text) / TextEdit::default()
edit.clear() / edit.replace_text(s) / edit.insert(s) / edit.set_caret(byte)
edit.set_selection(anchor, focus) / edit.set_single_line(bool)
edit.is_composing() / edit.preedit() -> Option<(&str, Option<(usize, usize)>)>
```

其他字段方法：`.secure()` / `.revealed(bool)`、`.spellcheck(bool)`、`.read_only(bool)`、`.input_mode(InputMode::...)`、`.autofill(Autofill::...)`、`.on_input_selection(...)`、`.on_input_paste(...)`、`.on_input_copy(...)`、`.clear_placeholder` 无；用 `.placeholder(text, color)` / `.placeholder_font(style)`。`auto_grow(field, min_lines, max_lines)` 可让多行输入框随内容长高并在内部滚动。

### 下拉框（rune-kit `Select` / `Combobox`，或自绘）

Rune core 没有内置 `select()` builder；项目可以引入 `rune-kit`（示例 `settings` 使用）：

```rust
use rune_kit::{Kit, Select, Combobox, ComboboxOption, ComboboxState};

let k = Kit::neutral(cx.system_dark());
let mut layer: Vec<El> = Vec::new();

let select = Select::new("theme", &["System", "Light", "Dark"])
    .current(Some(s.theme.as_str()))
    .open(s.theme_open)
    .label("Theme")
    .width(220.0)
    .placement(rune_kit::Placement::BottomEnd)
    .on_toggle(|s: &mut S| s.theme_open = !s.theme_open)
    .on_close(|s: &mut S| s.theme_open = false)
    .on_choose(|s: &mut S, value: &str, _tx| {
        s.theme = value.to_owned();
        s.theme_open = false;
    })
    .build(&k, &mut layer);

// 可搜索下拉：
let options = vec![ComboboxOption::new("a", "Alpha"), ComboboxOption::new("b", "Beta")];
let combo = Combobox::new("font", &s.combo, &options, |s: &mut S| &mut s.combo)
    .label("Font")
    .current(s.font.as_deref())
    .placeholder("Pick a font")
    .search_placeholder("Search…")
    .on_choose(|s: &mut S, id: &str, _tx| s.font = Some(id.to_owned()))
    .build(&k, &mut layer);

// view 根节点：把 overlay layer 放到 root 里（由 rune_kit::root 合并）
let root = col().child(select).child(combo).child(/* ... */);
rune_kit::root(root, layer)
```

`rune-kit` 其他控件 API（同一 `.build(&k)` 模式）：
- `Slider::new(key, value).range(a..=b).step(step).label(..).value_text(..).on_change(|s, v, done| ...).build(&k)`
- `Switch::new(checked).label(..).on_toggle(|s| ...).build(&k)` / `.on_toggle_tx(...)`
- `TextInput::new(&edit).on_edit(...).on_submit(...).build(&k)`、`TextField`、`TextArea`
- `Button::new(...)`、`Checkbox`、`SegmentedControl`、`Popover`、`Dialog`、`Menu` 等；都是 builder 返回 `El`，overlay 类 `build(&k, &mut layer)`。

如果不想引入 rune-kit，可用 `El::anchored` / `El::modal` + `on_press` 自绘菜单，用 `.absolute/.pin` 定位。

### 动画 API

```rust
// 弹簧参数：duration 感知秒，bounce ∈ (-1, 1)；0 临界阻尼，>0 回弹
Spring::new(duration: f32, bounce: f32)
Spring::from_response(response, damping_fraction)
Spring::NONE / SMOOTH / SNAPPY / BOUNCY / DEFAULT
tok::motion::{INSTANT, SNAP, SETTLE, REFLOW, GLIDE, MORPH, POP, DRIFT, CALM, SNAPPY, DEFAULT, ...}

// 任意曲线（Anim 可由 Spring / Curve / Anim::INSTANT 转换）
Curve::tween(duration, Easing::EASE_OUT)
Curve::linear(duration) / Curve::ease_in_out(duration)
Easing::{LINEAR, EASE, EASE_IN, EASE_OUT, EASE_IN_OUT, ENTER, EXIT, OVERSHOOT, ...}
Easing::cubic(x1, y1, x2, y2)

El::motion(Spring)                  // 子树布局/颜色变化继承的弹簧
El::token_motion(Spring)
El::frame_motion(Anim)              // 仅本元素布局 frame
El::opacity_motion(Anim)
El::offset_motion(Anim)
El::scale_motion(Anim) / rotate_motion(Anim) / blur_motion(Anim)
El::hover_motion(enter, exit) / press_motion(down, up)
El::transition(Transition)          // 挂载/卸载 presence
    // Transition::opacity() / scale(s) / offset(x, y) / slide() / push(Edge)
    // / blur_replace() / blur(sigma) / draw() / reveal(Edge) / none()
    // 组合: .combined(Transition), .springs(SpringPair), .asymmetric(ins, rem)
El::transition_motion(enter: impl Into<Anim>, exit: impl Into<Anim>)
El::enter_delay(seconds)
El::looping(LoopSpec::opacity(period, delay, low, high)
    | LoopSpec::rotation(period)
    | LoopSpec::slide(period, from: [f32;2], to: [f32;2])
    | LoopSpec::sequence(frames))
El::loop_times(n)
El::sequence(Sequence::new(...).repeating())
El::matched(id) / matched_motion(anim)
```

- 首次提交/首帧不做动画；无输入原因（poll/wake/后台更新）的提交默认瞬时落定（`Tx::animated()` 强制播放，`Tx::instant()`/`Tx::settle()` 强制瞬时）。
- `Tx::motion(Spring)` / `Tx::motion_curve(Anim)` 覆盖本次提交的布局弹簧；`Tx::color_motion(spring)` 覆盖颜色弹簧；`Tx::follow_edge()`、`Tx::live_only()`。
- 拖动中要即时跟手在 `on_drag` 里调 `tx.instant()`（或 `tx.settled`）；`Tx::live_only()` 用于只改 `Live` 值的 handler，跳过 view/layout 重建。
- `El::press_scale(0.97)` / `press_offset(x,y)` 给按钮按压反馈；Reduced Motion 自动关闭位移/缩放。

---

## 5. 字体与文本

### 注册字体

```rust
static INTER: &[u8] = include_bytes!("../assets/Inter-Regular.ttf");
static INTER_SB: &[u8] = include_bytes!("../assets/Inter-SemiBold.ttf");
static PIXEL: &[u8] = include_bytes!("../assets/Pixel.ttf");

let spec = AppSpec::<State> {
    fonts: &[INTER, INTER_SB, PIXEL],
    families: ("Inter", "ui-monospace"), // sans 槽 / mono 槽；也可是 CSS list，如 ("Inter, Noto Sans", "mono")
    ..AppSpec::new("Launcher", (900.0, 600.0), State::default, view)
};
```

- `AppSpec::fonts` 接收**字体文件原始字节**（`&'static [u8]`），支持 **TTF、OTF、TTC、可变字体**。**不支持 WOFF/WOFF2**（`add_font` 文档只列 TTF/OTF/TTC/variable；web `font_url` 也注明 TrueType/OpenType, not WOFF）——需先用工具转成 ttf/otf。
- `fonts` 非空时在 native 上会**替换内置 Inter**（不是追加）；内置 Inter 只在 `fonts` 为空时使用。要保留 Inter 作为回退，需要自己一并 `include_bytes!` Inter 字节。
- `fonts` 里的每个字体按字体内部 family name 注册，不是文件名。可用 `rune::text::add_font(bytes) -> Vec<String>`（或 `Tx::add_font(bytes)` / `Runtime::add_font(bytes)`）查看返回的 family 名并在运行时注册。
- `TextStyle` 选 family：`Family::Sans` / `Family::Mono` / `Family::Named("Family Name")` / `Family::SystemMono`。`Family::Named` 是字面 family 名（或逗号分隔 CSS 列表），找不到或缺字时回退到 sans 槽，再走系统 symbol/script fallback。
- 同一 family 的多个字重（Regular/Medium/SemiBold/Bold）都要分别放进 `fonts`；`TextStyle::weight`（100..=900）用于匹配。缺少字形时 Rune 会懒加载系统 fallback（Linux 经 fontconfig，CJK/emoji 等）；想要跨机器像素一致/无系统依赖，应把所需字体全部打包。
- 运行时切字体：`Tx::set_font_families(sans, mono)`（触发所有窗口重建排版）、`Tx::add_font(bytes)`、`rune::text::installed_families()`（列出系统字体）、`App::emoji_family("...")`、`rune::text::prewarm_system_fonts()`（Linux 预热 fontconfig fallback）。

### `TextStyle`

```rust
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: f32,             // 400 regular, 500 medium, 600 semibold, 700 bold, ...
    pub family: Family,
    pub line_height: f32,        // 0 => 1.25 * size
    pub tracking: f32,           // letter spacing, points
    pub variations: &'static str,// CSS OpenType, 如 "'wght' 500, 'opsz' 14"
    pub features: &'static str,  // 如 "'tnum' 1, 'ss01' 1"
    pub optical_size: OpticalSize, // Auto | FontDefault | Fixed(f32)
    pub italic: bool,
}
TextStyle::new(size, weight)
    .lh(line_height)
    .mono()
    .family(Family::Named("Pixel"))
    .italic()
    .tracking(points)
    .features("'tnum' 1")
    .variations("'wght' 500")
    .optical_size(points)
```

内置 token：

```rust
tok::type_::BODY / LABEL / SECTION / TITLE / MONO_CAPTION
// BODY = new(13.0, 400.0), LABEL = new(12.0, 500.0), TITLE = new(13.0, 600.0), ...
```

常用切分 token：`tok::space::{S1=4, S2=8, S3=12, S6=24}`，`tok::radius::{SM=6, MD=8, LG=12}`。

### 文本渲染与截断

- 文本高度默认 `exact_lines`（按实际行高，不向上取整到整像素）；`.rounded_lines()` 可把行高盒向上取整到设备像素。
- 布局会给文本尺寸做整设备像素向上取整，保证布局落在像素网格。
- 截断：`.truncate()`（单行末尾省略号）、`.truncate_middle()`、`.truncate_head()`、`.truncate_fade()`、`.max_lines(n)`（换行后限制行数）、`.elide_middle()/elide_head()`。
- 富文本：`rich(text, Vec<Span>)` / `.spans(...)` / `.strike(...)` / `.overline(...)` / `.line_fill(...)` / `Link::new(range, id)` + `.on_link(...)`。

### `FontSmoothing` 与像素字体注意点

```rust
App::new(spec).font_smoothing(FontSmoothing::Off) // 或 On / Windfoil / WindfoilChromium / ...
// CLI: --font-smoothing on|off|windfoil|windfoil-chromium|hinted|...
// 运行时: tx.set_font_smoothing(mode)
```

- 默认：macOS（及 Mac 浏览器）`On`；其他平台（含 Linux）`WindfoilChromium`。`Off` 是不做 font smoothing/dilation 的抗锯齿（类 `-webkit-font-smoothing: antialiased`）。
- Rune **没有位图/像素字体专用模式**，即使是像素 TTF 也走矢量轮廓栅格化（Parley + 轮廓覆盖/Windfoil）。实际使用建议：
  - 字号用整数，并显式设置整数 `lh()`；在高 DPI 下用 `size = 像素高度 / scale`，确保落在整设备像素上。
  - 避免非整数 `cx.zoom` / 分数缩放，或直接按目标 scale 用 `--snap --scale 1|2` 检查。
  - 可对比 `FontSmoothing::Off`、`WindfoilChromium`、`Hinted` 在 `1x/2x` 的渲染；像素字体通常 `Off`/`Hinted` 更锐。
  - 若像素字体仍发虚，可把字形/图标渲染成 PNG 精灵，用 `El::pixels(...).image_filter(ImageFilter::Nearest)` 显示（确保像素画锐利）。

---

## 6. 图片资源

### `ImageCache` / `Image` / `Pixels`

```rust
use std::sync::Arc;
use rune::{Image, ImageCache, Waker};

struct State { cache: Option<ImageCache>, logo: Option<Image> }

fn setup(s: &mut State, waker: Waker) {
    let cache = ImageCache::new(waker); // 后台线程解码，完成后 wake 窗口
    let png: &'static [u8] = include_bytes!("../assets/logo.png");
    s.logo = Some(cache.load_scaled(png, 48.0, 2.0));
    s.cache = Some(cache);              // 必须保存在 State 里保持 cache/handle 存活
}

// view（解码完成前 paints nothing，完成后下一帧自动显示最新像素）
if let Some(img) = &s.logo {
    el().size(48.0, 48.0).pixels_fit(img.pixels(), SurfaceFit::Fit)
}
```

`ImageCache` 方法（都需要先有 `Waker`；`AppSpec::setup` 提供，或 `AppHandle`/`Arc` 包装）：

```rust
ImageCache::new(waker: Waker) -> Self
cache.load(bytes: impl Into<Arc<[u8]>>) -> Image
    // PNG/APNG/JPEG/GIF/WebP/BMP/ICO/AVIF(+avif feature)/ICNS/SVG/SVGZ（内容嗅探）
cache.load_scaled(bytes, size_pt: f32, scale: f32) -> Image // 下采样/按尺寸栅格化，只取首帧
cache.svg(bytes, size_pt: f32, scale: f32) -> Image          // SVG 按绘制尺寸栅格化
cache.load_mime(bytes, mime: &str, size_pt, scale) -> Image
cache.file(path: impl AsRef<Path>, size_pt, scale) -> Image  // worker 读文件；.svg/.svgz 同 svg
cache.rgba(width, height, bytes: impl Into<Arc<[u8]>>) -> Image // straight-alpha sRGB RGBA8
cache.rgba_into(target: &Pixels, width, height, bytes)       // 原地更新 Pixels
cache.themed_icon(names: &[&str], theme: Option<&str>, size_pt, scale) -> Image // Linux freedesktop
cache.app_icon(path, size_pt) / app_icon_scaled(path, size_pt, scale)
```

```rust
impl Image {
    pub fn pixels(&self) -> &Pixels;
    pub fn size(&self) -> Option<[u32; 2]>;
    pub fn intrinsic_size(&self) -> Option<[f32; 2]>;
    pub fn is_ready(&self) -> bool;
    pub fn error(&self) -> Option<&ImageError>;
    pub fn is_not_found(&self) -> bool;
    pub fn wait(&self) -> Result<[u32; 2], &ImageError>; // 仅测试/确定性 headless fixture，别在 UI 线程阻塞
}
```

- `Image` 是共享句柄；`ImageCache` 按内容字节去重；所有 handle 都 drop 后释放解码像素。`include_bytes!` 推荐先声明 `let bytes: &'static [u8] = include_bytes!(...)`，再 `cache.load(bytes)` / `cache.load_scaled(bytes, pt, scale)`。
- 需要 headless 场景确定性：在 `AppSpec::scenes` 里构造 cache 并 `img.wait().ok()`，或直接在 `view` 前用 `Pixels::set(...)`。
- 低层 `Pixels`：`let px = Pixels::new(); px.set(w, h, rgba8);`，然后 `El::pixels(&px)`；`Pixels` 内容变化不需要重建 view。

### 在 `El` 中显示

```rust
el().size(64.0, 64.0).pixels(&px)                         // 拉伸填满
el().size(64.0, 64.0).pixels(&px).image_filter(ImageFilter::Nearest) // 像素画
el().size(64.0, 64.0).pixels_fit(img.pixels(), SurfaceFit::Fit)       // 保比例
el().size(64.0, 64.0).pixels_fit(img.pixels(), SurfaceFit::Fill)      // 覆盖裁切
el().size(64.0, 64.0).pixels_tile(&px, [24.0, 24.0]).image_filter(ImageFilter::Nearest)
el().size(64.0, 64.0).pixels_wrap(&px, [8.0, 8.0, 32.0, 32.0], PixelsWrap::Mirror)
el().pixels_fit(&icon_px, SurfaceFit::Fit).pixels_tint(Color::WHITE.alpha(0.7)) // alpha mask 着色
```

- `icon(&ICON, 18.0)` 画的是静态 `Icon` 目录里的矢量图标，颜色由 `.color(c)` 控制（或用 `.icon_one_color()` 单色化）。
- 图片也吃 `.radius(...)`、`.clip_rounded(...)`（裁切在圆角内）、`.opacity(...)`。

---

## 7. 后台任务 / 定时 / 更新

### 主线程每秒计时器（推荐，不卡 UI，不用 `thread::sleep`）

`poll` 每帧开头调用（参数是自启动以来的秒，headless 用虚拟时钟），`Tx::wake_after` 安排下一次 poll（没有定时器线程，所有到期 deadline 合并到一帧）：

```rust
struct State { ticks: u64, next_poll: f64 }

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    if s.next_poll == 0.0 {
        s.next_poll = t + 1.0;
    }
    let changed = t >= s.next_poll;
    if changed {
        s.ticks += 1;
        while s.next_poll <= t {
            s.next_poll += 1.0;
        }
    }
    tx.wake_after(std::time::Duration::from_secs_f64((s.next_poll - t).max(0.0)));
    changed
}

fn main() {
    rune::run(AppSpec::<State> {
        poll: Some(poll),
        ..AppSpec::new("Clock", (360.0, 200.0), || State { ticks: 0, next_poll: 0.0 }, view)
    });
}
```

- `poll` 返回 `true` 才重跑 view/重绘；计时展示改 `LiveText` 或返回 true 均可。`tx.wake_at(due_seconds)` 等价于按 `tx.clock()` 目标时间唤醒。
- 隐藏/最小化窗口仍运行 `poll`/`wake_after`/`on_close`/队列输入，但不绘制；重新显示时用最新状态重建一帧。
- headless 下 `--script` / `--frames` / `--at` 驱动虚拟时钟，`poll` 可确定地触发（`wake_after` 不依赖真实秒）。
- 若 poll 中修改了状态且希望播放动画/过渡，调用 `tx.animated()`；根据输入或计时想瞬时落定则 `tx.instant()` / `tx.settle()`。默认无用户输入原因的提交瞬时落定。

其他调度原语：

```rust
pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;
// AppSpec::setup(|s, waker| { ... })
// 后台线程持有 waker，数据就绪后调用 waker()，主线程 poll 运行并 take 数据。

// 后台线程（任务池/专用线程；在 UI 线程不要 sleep）：
rune::task::spawn("worker", move || { /* ... */ });
rune::task::spawn_after("tick", Duration::from_secs(1), move || { /* ... */ });
rune::task::sleep(duration);              // 仅在工作线程/任务里调用
rune::task::serve("name", rx, |msg| { ... }); // 消费 std::sync::mpsc::Receiver

// 线程安全 AppHandle：任意线程可调用
handle.wake();                               // 唤醒跑 poll
handle.update(|s, tx| { /* 下一帧提交 */ });   // FnOnce(&mut S, &mut Tx) + Send + 'static
handle.update_if(|s, tx| -> bool { true });  // false 时无状态变化不重绘
handle.close() / minimize() / open() / focus() / activate(token) / quit();

// Latest<T: Send + 'static>：latest-wins 后台请求（内置共享线程池，最多 4 线程）
let latest: Latest<Result<String, String>> = Latest::default();
// init 时可 .debounce(Duration::from_millis(60))
// setup: s.latest.set_waker(waker)
// 触发: s.latest.request(input, |input| do_blocking_work(input));
// 或 s.latest.request_if_changed(&key, |k| work(k));
// poll: if let Some(result) = s.latest.take() { ...; tx.instant(); true } else { false }
// s.latest.is_pending() / s.latest.cancel()
```

`Latest` 的答案只在 `poll` 里 `take()`（UI 线程），旧请求的结果自动丢弃；`request` 闭包运行在 worker 线程，可做阻塞 IO。

### `Live` / `LiveText` / `Tween`（高频、不重跑 view）

```rust
let opacity = rune::Live::new(0.0_f32);
let offset = rune::Live::new([0.0_f32, 0.0]);
let color = rune::Live::new(Color::WHITE);
let text = rune::LiveText::new("00:00");

// view：
el().live_opacity(&opacity)
el().live_offset(offset.smooth(rune::Spring::new(0.16, 0.0)))
el().live_fill(&color)
text("00:00").key("clock").font(type_::LABEL).live_text(&text)

// 任意线程（Clone 后 move 进线程）：
opacity.set(0.8);
offset.set([120.0, 64.0]);
color.set(Color::WHITE.alpha(0.5));
text.set("00:01");

// 可在 view 内直接创建的线性 Tween（不需要生产者线程/wake）：
let pulse = rune::Tween::linear(0.0_f32, 1.0, std::time::Duration::from_secs(1));
el().live_opacity(&pulse);
```

- `Live<T>` 只支持 `f32`、`[f32; 2]`、`[f32; 4]`、`Color`；原子发布、相等值不唤醒；`NaN` 忽略、`±inf` clamp；`Live::smooth(spring)` 做可中断弹簧；`snap` / `pulse` 可用。
- `Live` 绑定需要锁-free 128-bit 原子（桌面 CPU 一般满足；`Live::new` 会断言检查）。
- `El::live_*`：`live_opacity`, `live_offset`, `live_scale`, `live_rotation`, `live_rect`, `live_fill`, `live_text_color`, `live_border`, `live_shadow`, `live_gradient`, `live_blur`, `live_trim`。
- `memo(id, version, || build)`：缓存子树，只有 `version` 变化或读的 `Cx` 布局变化时重建；对长列表/复杂静态区域有用。

---

## 8. 无头工具与 `Runtime` 测试

### CLI flags（debug build 自动启用；release 需 feature `tooling`）

`run` / `App::run` / `run_windows` 都解析这些 flag（应用自定义参数通过 `rune::extra_args()` 获取；`App::args(argv)` 可用显式参数列表代替进程 argv）：

```sh
# 单帧 PNG（默认 --at 0；有 --script 且未给 --at 时为脚本最后时间 + 1s）
app --snap out.png --at 1.5 --size 900x600 --scale 2 --theme dark
app --snap out.png --scene dark --settle

# 场景
app --list-scenes
app --scene dark --snap out.png

# 树 / trace
app --tree tree.json --at 1.0
app --tree tree.json --tree-at 0,0.5,mark:end --settle
app --trace trace.jsonl --frames 120 --fps 60
app --strip strip.png --out frames --frames 120 --every 8 --cols 5 --crop 0,0,900,600

# 脚本回放（输入在虚拟时钟上）
app --script script.json --snap out.png --at mark:end
app --script script.json --frames 120 --fps 60 --out frames --video out.mp4

# 多窗口
app --list-windows
app --window settings --snap settings.png --scene dark

# 其他
app --help
app --desktop backdrop.png --script script.json --video demo.mp4   # 多窗口合成
app --realtime --script script.json    # 按真实时钟跑，on_ready 会执行
```

脚本 JSON 格式（数组或 `{"events":[...]}`；`t` 秒）：

```json
{
  "displays": [{"id": 1, "frame": [0, 0, 1280, 800], "scale": 2, "primary": true}],
  "events": [
    {"t": 0.1, "type": "tap", "key": "inc", "hold": 0.05},
    {"t": 0.3, "type": "move", "key": "btn"},
    {"t": 0.4, "type": "down", "key": "btn"},
    {"t": 0.5, "type": "up", "key": "btn"},
    {"t": 0.6, "type": "type", "text": "hello", "every": 0.04},
    {"t": 0.9, "type": "key", "name": "Enter"},
    {"t": 1.0, "type": "drag", "key": "slider", "dx": 40, "dur": 0.3},
    {"t": 1.5, "type": "scroll", "key": "list", "dy": -400, "dur": 0.6},
    {"t": 2.0, "type": "mark", "name": "end"}
  ]
}
```

事件定位可以用 `"key": "element-key"`（取元素中心/可见部分）或 `"x": ..., "y": ...`；`drag` 可 `"to": "key"` 或 `"dx"/"dy"`（`dur` 默认 0.3，带 easing 步进）。其他支持：`wheel`, `fling`, `magnify`, `rotate`, `paste`, `ime`, `double-click`, `triple-click`, `secondary-click`, `shortcut`, `focus`, `menu-pick`, `file-dialog`, `drop_files` 等。

- headless 默认创建 1920×1080 物理像素、2× scale 的虚拟显示器；不发生真实窗口/GPU surface 创建；`on_created` 不执行；`on_ready` 默认不执行（除 `--realtime`）；`--tree` 输出 JSON，包含 `title` 及元素布局/状态。
- `--snap` 默认 `--scale 2`；`--theme` 默认 dark，可 `light`。
- 注意 release 未开 `tooling` 时，`run` 不解析这些参数，所有参数会进 `extra_args`；显式 `App::args` 的 headless run 会报错提示缺 `tooling`。

### `Runtime` 测试辅助

```rust
use rune::{Env, Key, KeyEvent, Mods, Runtime};

let mut rt = Runtime::new(
    State::default(),
    view,
    (420.0, 280.0),
    Env::new(true, 2.0), // system_dark, scale
);
// 自定义字体：Runtime::with_text(state, view, (w,h), env, TextSystem::new(&fonts, families))
rt.frame(0.0); // 推进一帧（dt 秒）：跑 handler、按需重跑 view/layout、生成绘制实例；返回 bool
let (x, y) = rt.find("inc").unwrap();
rt.pointer_move(x, y);
rt.pointer_down(x, y);
rt.pointer_up(x, y);
rt.frame(1.0 / 60.0);
assert_eq!(rt.state.count, 1);

rt.update(|s, tx| { s.on = true; tx.instant(); });
rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
rt.wheel(x, y, -120.0);
rt.pointer_leave();
rt.window_focus(true);
rt.set_maximized(true);
rt.set_full_screen(true);
rt.set_system_dark(false);
rt.set_viewport((w, h), scale);
rt.live_pending();
```

常用只读/断言接口：

```rust
rt.find(key) -> Option<(f32, f32)>            // 元素中心（布局坐标）
rt.presented(key) -> Option<([f32; 4], f32)> // [x,y,w,h] + opacity，实际呈现值
rt.elements() -> Vec<ElementInfo>             // 目标布局/状态
rt.contains(key, x, y) -> bool
rt.element_at(x, y) -> Option<Picked>
rt.cursor() -> Cursor
rt.has_focus() / presented_focus_key()
rt.instances / rt.animating / rt.stats
rt.take_resize_action() / take_titlebar_action()
rt.accessibility_tree() / accessibility_action(key, action, data)
rt.set_maximized(bool) / set_full_screen(bool) / set_titlebar_inset(f32)
rt.set_window_backdrop(...) / set_window_backdrop_supported(...)
rt.set_system_reduced_motion(bool) / set_system_reduced_transparency(bool)
```

`Env { system_dark: bool, scale: f32 }` 可直接结构体字面量；`Runtime::new` 用默认内置字体，`Runtime::with_text` 可传 `TextSystem::new(fonts, families)` 测自定义字体。

---

## 9. 颜色与渐变

```rust
pub struct Color { pub r: f32, pub g: f32, pub b: f32, pub a: f32 } // 线性 sRGB + 直通 alpha

pub fn oklch(l: f32, c: f32, h: f32) -> Color;
pub fn oklcha(l: f32, c: f32, h: f32, a: f32) -> Color;
pub fn oklch_wide(l: f32, c: f32, h: f32) -> Color;
pub fn oklcha_wide(l: f32, c: f32, h: f32, a: f32) -> Color;
pub fn rune::color::hex(s: &str) -> Option<Color>; // "#rgb" / "#rrggbb" / "#rrggbbaa"（sRGB 解码到线性）
```

```rust
impl Color {
    pub const TRANSPARENT / WHITE / BLACK: Color;
    pub fn alpha(self, a: f32) -> Color;
    pub fn mix(self, other: Color, t: f32) -> Color; // 线性光混合
    pub fn p3(r, g, b) / p3a(r, g, b, a) -> Color;
    pub fn to_p3(self) -> [f32; 4];
    pub fn luminance(self) -> f32;
    pub fn hex(self) -> String; // 输出 "#rrggbbaa"（sRGB）
}
```

**关键坑**：`Color { r, g, b, a }` 是**线性 sRGB**（不是 0..255 sRGB 字节）。从 CSS/设计稿的 hex 取色用 `rune::color::hex("#1b1d22").unwrap()`；从 OKLCH 用 `oklch(l, c, h)`（l 通常 0.0..1.0，h 0..360）。不要直接抄 CSS 的 sRGB 浮点值到 `Color { r: ... }`，会偏亮/偏灰。`oklch` 会 clamp 到 sRGB；需要 P3 宽色域（macOS 且 `App::wide_color(true)`）用 `oklch_wide` / `Color::p3`。

```rust
// 主题与 token
let t = tok::theme(dark);              // Theme { bg, card, card_border, text, text_secondary, separator,
                                        // control_track, control_off, indicator, knob, hover, press,
                                        // shadow, shadow_soft, edge, knob_shadow }
let accent = tok::accent(0, dark);     // 0..5: blue, purple, pink, orange, green, graphite

// 渐变
el().gradient(top, bottom)             // 垂直线性渐变
el().linear_gradient(angle_rad, [(0.0, c0), (1.0, c1)])
el().radial_gradient([0.5, 0.5], 120.0, [(0.0, c0), (1.0, Color::TRANSPARENT)])
el().radial_gradient([0.5, 0.5], [120.0, 60.0], stops) // 椭圆
el().border_gradient(1.0, top, bottom)
```

- `linear_gradient` 角度：`0.0` 向上、`PI/2` 向右、`PI` 向下（CSS 角约定）；`stops` 最多 16 个 `(t, Color)`，`t` 在 `0.0..=1.0`，首 8 个 stop 变色带 Oklab 弹簧。
- 渐变覆盖在 `.fill` 上，受 `.radius`/`.clip_rounded` 裁切；hover/press 替换 fill 时渐变会淡出。
- 主题 JSON：`rune::Theme::from_json(src, dark)` 可读自己的 token（hex/rgba/引用/数字）；`rune_kit::Kit::neutral(dark)` / 主题 crate 提供组件语义 token。

---

## 10. 平台差异与常见坑

### Linux 编译/运行依赖

- 源码 `rune-cli/src/doctor.rs` 与 README 明确要求：安装 `libxkbcommon-dev`、`libwayland-dev`（提供 `pkg-config` 的 `xkbcommon`、`wayland-client`；Debian/Ubuntu 名称，其他发行版装等效开发包）。
- 运行/渲染：显式 GPU 需要 Vulkan loader + 驱动（Mesa/厂商 ICD）；没有 Vulkan 时，`CpuFirst::Auto` 的**不透明**窗口会留在 `CpuPainter`，透明窗口若 GPU surface 启动失败也可回退 CPU alpha buffer（X11 32-bit visual / Wayland wl_shm）。Wayland 透明系统 blur 依赖合成器是否支持 `ext_background_effect_v1` / `org_kde_kwin_blur_manager`；X11 无此协议。
- 字体 fallback 在 Linux 走 fontconfig（`fontique` 通过 `dlopen` 调 fontconfig，所以编译不需要 fontconfig 头文件，但运行环境要有字体/字体配置）；headless/跨机器渲染一致请打包字体。
- `dbus` 默认 feature 提供 Linux 外观检测/托盘/全局快捷键/门户；关掉后对应 API 返回 `Unsupported`。
- 本仓库开发工具链在 `rust-toolchain.toml` 中是 `1.99.1`（含 wasm32 target）；作为依赖使用时按项目自身 toolchain 即可，但需满足 Rune 的 edition/MSRV。

### Features（`crates/rune/Cargo.toml`）

默认开启：`accessibility`, `dbus`, `embedded-fonts`, `hunspell`, `metal-backend`, `ogg-audio`, `png`, `svg`, `wayland-csd-title`, 以及若干内部 default。
需要关注：

- `tooling`：release build 启用 `--snap/--tree/--script/--trace/--strip/--video/--html/--desktop/--list-windows/...`；debug build 恒定开启。
- `keys-overlay`：release 中 `--keys` / `--pointer` 叠加渲染。
- `png` / `svg`：图片编解码（默认开；`default-features = false` 时 `ImageCache` 对 PNG/SVG 会报错，除非重新加）。
- `windows-system-material`：Windows 11 透明 DirectComposition 窗口的 `El::system_material`；默认关。
- `native-file-dialog`：`rfd` / Linux portal 文件对话框。
- `hot`：热补丁；`frame-profile`：性能剖析；`avif`：AVIF 静态图。
- `default-features = false` 时需自行确认字体/图像/无障碍/DBus 等依赖是否要补回；最小构建可参考 `examples/launch-floor/Cargo.toml`。

### 平台/窗口陷阱

- **物理像素 vs 逻辑点**：`WindowOptions.position` / `physical_size` / `Display.position` 是物理像素；`AppSpec.size`、布局、`min_size`/`max_size`、pointer 输入给视图的是逻辑点。高 DPI 用 `cx.env().scale` 或 `rt.scale`/`tx.scale()` 换算位图尺寸。
- **Wayland**：不能由应用设置窗口位置/`set_position`；`focus()` 只能请求注意，需 `activate(token)`；隐藏会销毁 toplevel，重开重建（状态/场景保留）；无 `WindowBackdrop` 的 Mica 等；X11 也拿不到屏幕绝对坐标。
- **多窗口 close 语义**：默认 `run_windows` 窗口关闭即销毁；`App::window` 的次级窗口关闭是隐藏并保留状态，且不会单独维持 app 存活；`Tx::quit` / `AppHandle::quit` 退整个进程；macOS 关闭隐藏、Wayland 关闭销毁。
- **无边框窗口**：`WindowOptions { borderless: true }` 不含系统标题栏/边框，Windows 不提供 OS resize/Aero Snap；用 `App::titlebar` 获取这些。Linux GNOME Wayland 下 `App::titlebar` 会自绘标题栏按钮与边缘 resize；X11/KDE/Sway/Hyprland 保留原生 frame。`El::window_resize` 在 macOS 无效；`El::window_drag` 在 Wayland layer-shell overlay 无效。
- **`Titlebar` vs `Chrome`**：`App::titlebar` 在所有平台替换标题栏（按平台能力）；`Chrome` 的 `full_size_content`/`traffic_lights`/`drag_regions` 仅 macOS 生效，Windows/Linux 上 `Chrome` 无效。`App::titlebar` 下用 `cx.chrome_insets()` 避让原生控件；要自己画全部按钮用 `.controls(false)`。
- **字体**：`AppSpec::fonts` 非空会替换内置 Inter；字体家族名取字体内部名，不是文件名；`fonts` 不含的字重/字形会走系统 fallback；不打包字体时 Linux 上 `Family::Named` 可能找不到而回退到 sans。WOFF2 不支持，转 ttf/otf。
- **图片**：`ImageCache::new(waker)` 后必须把 `ImageCache` 和 `Image` handle 存在 state 中；pending 图片不画，解码完成后由 waker 唤醒并自动画最新像素；不要在 UI 线程调 `Image::wait()`。SVG 用 `cache.svg(bytes, size_pt, scale)` 或 `load_scaled`，`cache.load` 对 SVG 默认 2× 自尺寸栅格化。
- **布局**：`grow(1.0)` basis 0；scroll viewport 必须处在有界高度容器中，且中间 flex column 加 `.min_h(0.0)`；否则 scroll 高度 0 或不滚动。border 默认不占布局，需要 `border_layout()`。`truncate()` 只把 min-width 降 0，不降 min-height。
- **Handler/动画**：hover/press 不重跑 view，只改 paint track；所有 state handler 排队在帧间执行；每次 handler 后 view 重跑。首次提交无动画；poll/后台更新默认即时落定，需要动画调用 `tx.animated()`。`on_drag_start/end` 仅属于 `drag_out`，不是普通拖拽。`on_drag` 中拖动即时跟手用 `tx.instant()`，Up 必须检查 `d.cancelled()` 并恢复。
- **`system_material` / 毛玻璃**：`El::backdrop_blur` 跨平台但只模糊**同一窗口内**、该元素之前绘制的内容；`El::system_material` 在 X11/headless/不支持的 Wayland 下回退为 fill；`WindowBackdrop::Blur` 仅 Wayland，Windows 11 需 `windows-system-material` 且仅前台窗口生效。先 `App::prewarm_effects(PrewarmEffects::BACKDROP_BLUR)` 避免首次显示毛玻璃时编译管线卡顿。
- **headless 与 on_ready**：`--snap/--tree/--list-scenes/--list-windows` 等 headless 模式不创建原生窗口、不跑 `on_created`/`on_ready`（除非 `--realtime`）；依赖 `on_ready` 做的初始化（如 `fetch` 示例）在 `--snap` 下不会自动发生，应放到 `scenes` / `init` / `setup` 或显式测试。`--snap` 默认在 t=0；带 `--script` 默认抓脚本最后事件后 1 秒，可用 `--at 1.5` / `--at mark:end` 指定。
- **`--scale`**：headless 默认 2；截图分析像素字体/像素画时可用 `--scale 1` 和 `--scale 2` 对比；`El::image_filter(Nearest)` 只影响图片采样，不影响文字栅格化（文字看 `FontSmoothing`）。
