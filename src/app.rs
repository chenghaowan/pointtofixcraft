//! 应用主体:待机(小工具条)⇄ 标注(全屏)两态切换;
//! 待机时窗口就是一个无边框小面板,激活时把同一个窗口拉成全屏,
//! 并铺上进入瞬间冻结的显示器画面(不依赖窗口透明合成)。

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{
    Align2, Color32, ColorImage, Context, CursorIcon, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Id, Key, LayerId, Order, PointerButton, Pos2, Rect, Stroke, TextureOptions,
    Vec2, ViewportCommand,
};
use image::ImageEncoder;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sha2::Digest;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE,
};

use crate::bgremove::{self, BgEngine, BgIssue, BgMethod};
use crate::capture;
use crate::download::{self, ModelKind, Source};
use crate::gallery;
use crate::i18n::{self, Lang};
use crate::icons::{self, Icon};
use crate::ink::{freehand, with_alpha, Canvas, Ink, Spec, Tool};
use crate::isnet;
use crate::ocr::{self, OcrError};
use crate::tray::{self, TrayEvent};
use crate::update::{self, UiState};

/// 待机面板逻辑尺寸。高度 = 原有内容(标题行 + 两个按钮,内容底边在 115pt)
/// 再加 6pt 间距、底部版本行 20pt(egui 0.37 给水平行的最小高度 interact_size.y)
/// 和 5pt 底边距,合计 146。原来的 134 放不下版本行(实测贴底,带 ↑ 徽标还超 2pt)。
/// 尺寸守卫(enforce_standby_size)和进出标注的窗口尺寸都从这一个常量推导;
/// 真机量版本行实际矩形:POINTTOFIX_GEOM_LOG=1 看 `[geom] standby version_row=`
pub const STANDBY_SIZE: Vec2 = Vec2::new(132.0, 146.0);
const BAR_WIDTH: f32 = 96.0;
/// 当前版本号(Cargo.toml 的 version;面板版本行 / 托盘提示 / 「关于」共用)
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// 启动后多久做第一次自动版本检查
const UPDATE_CHECK_DELAY: Duration = Duration::from_secs(2);
/// 自动版本检查间隔:程序常驻托盘几天不退出,新版本要能自己冒出来
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// 升级重启后的「已升级到」确认在面板版本行上停留的时间
const UPDATE_NOTE_FOR: Duration = Duration::from_secs(6);
/// 面板版本行里「有新版本」↑ 徽标的底色(画笔蓝)
const UPGRADE_ACCENT: Color32 = Color32::from_rgb(30, 136, 229);
/// 升级重启后的确认文案颜色(盖勾章的绿)
const UPGRADE_DONE: Color32 = Color32::from_rgb(34, 197, 94);
/// 进程启动时刻(诊断日志的时间戳基准,见 App::uplog)
static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// 左列画笔色 / 右列荧光笔色(对齐原版 5×2 布局)
const PEN_COLORS: [Color32; 5] = [
    Color32::from_rgb(229, 57, 53),   // 红
    Color32::from_rgb(253, 216, 53),  // 黄
    Color32::from_rgb(67, 160, 71),   // 绿
    Color32::from_rgb(30, 136, 229),  // 蓝
    Color32::from_rgb(255, 255, 255), // 白
];
const HL_COLORS: [Color32; 5] = [
    Color32::from_rgb(255, 82, 82),   // 亮红
    Color32::from_rgb(255, 238, 88),  // 亮黄
    Color32::from_rgb(105, 240, 174), // 亮绿
    Color32::from_rgb(64, 196, 255),  // 亮蓝
    Color32::from_rgb(33, 33, 33),    // 黑
];

const TOOLBAR_BG: (u8, u8, u8, u8) = (238, 238, 240, 250);
const STROKE_GRAY: Color32 = Color32::from_rgb(176, 176, 176);
const DARK_TEXT: Color32 = Color32::from_rgb(55, 71, 79);
const RED: Color32 = Color32::from_rgb(211, 47, 47);
const SELECT_FILL: Color32 = Color32::from_rgb(144, 202, 249);
const HOVER_FILL: Color32 = Color32::from_rgb(224, 231, 240);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Standby,
    Active,
}

/// 截图任务
#[derive(Clone, Copy, PartialEq, Debug)]
enum ShotJob {
    Save,
    Copy,
    /// OCR 标注内容:捕获帧隐藏底图,帧缓冲里只有墨迹,铺白底后交给 OCR
    OcrInk,
    /// 保存的第二帧:与 OcrInk 同款白底墨迹帧,落盘为画廊侧车 gallery/ink/<stem>.png
    /// (画廊"识别文字"只识别标注,见 gallery.rs)
    SaveInk,
}

/// 截图状态机:Idle → NeedFrame(下一帧渲染时决定是否隐藏工具条) → Sent(已请求帧缓冲截图)
#[derive(Clone, Copy, PartialEq)]
enum ShotPhase {
    Idle,
    NeedFrame,
    Sent,
}

/// 存图格式(WebP 体积明显小于 PNG;PNG 兼容性最好)
#[derive(Clone, Copy, PartialEq, Eq)]
enum ShotFormat {
    Webp,
    Png,
}

impl ShotFormat {
    /// 同一份取值既当文件扩展名,也写进 ui.txt
    fn code(self) -> &'static str {
        match self {
            ShotFormat::Webp => "webp",
            ShotFormat::Png => "png",
        }
    }

    fn from_code(code: &str) -> Option<ShotFormat> {
        match code {
            "webp" => Some(ShotFormat::Webp),
            "png" => Some(ShotFormat::Png),
            _ => None,
        }
    }
}

/// 存图编码设置(设置面板可调,持久化到 ui.txt)
#[derive(Clone, Copy, PartialEq)]
struct ShotSettings {
    format: ShotFormat,
    /// 清晰度 1-100:WebP 有损编码的质量,越高越清晰、文件越大
    quality: u8,
    /// WebP 无损压缩:画质与原图完全一致,体积仍小于 PNG
    lossless: bool,
}

impl Default for ShotSettings {
    fn default() -> Self {
        Self {
            format: ShotFormat::Webp,
            quality: 85,
            lossless: false,
        }
    }
}

pub struct App {
    mode: Mode,
    canvas: Canvas,
    tool: Tool,
    color: Color32,
    /// 左列选中=不透明,右列选中=透明(马克笔)
    opaque: bool,
    width: f32,
    drawing: bool,
    text_edit: Option<TextEditor>,
    /// 覆盖层 IME 关联的当前状态(None=未干预,沿用系统默认)
    overlay_ime: Option<bool>,
    /// 入场后巡检千问语音条的剩余帧数(0=不巡检)
    pill_guard: u32,
    /// POINTTOFIX_AUTOTEST 自检:待机帧计数
    autotest_frames: u32,
    toast: Option<(String, Instant)>,
    placed: bool,
    // 框选截图
    region_armed: bool,
    region_sel: Option<RegionSel>,
    /// 选框区域缩放倍率(1=原始,2/4/8/10)
    region_zoom: f32,
    zoom_base: Option<egui::TextureHandle>,
    zoom_dirty: bool,
    /// 选区去背方式(键控 / ISNet / 自动)
    bg_method: BgMethod,
    /// 键控去背时把深底上的浅色文字反相压暗(白底可读性)
    dark_light: bool,
    /// 后台去背任务 id(等待结果;结果回来后才替换选区显示)
    bg_pending: Option<u64>,
    /// 发起任务时的选区:等待期间选区变了就丢弃这份结果
    bg_pending_sel: Option<RegionSel>,
    /// 任务开始时间(处理中提示显示已等待秒数)
    bg_pending_since: Option<Instant>,
    /// 选区去背后的白底画面(替换选区显示;存图/复制/打印直接生效)
    region_clean: Option<egui::TextureHandle>,
    /// 进入标注时冻结的桌面画面(不透明底图)。
    /// 原版 Pointofix 进入标注时也是冻结当前画面;更重要的是,
    /// wgpu 的透明窗口在部分 AMD/NVIDIA 驱动和远程桌面下会整体渲染成黑色,
    /// 铺一张底图就不依赖窗口透明合成了。
    backdrop: Option<egui::TextureHandle>,
    /// 已点击「开始标注」:窗口已藏起来,等下一帧 DWM 合成完再抓底图
    pending_entry: bool,
    // 放大镜
    magnifier: bool,
    zoom: f32,
    mag_tex: Option<egui::TextureHandle>,
    /// 待机面板标题前的 logo(内嵌 assets/pointtofixcraft.png,首次待机帧解码)
    logo: Option<egui::TextureHandle>,
    /// 应用内升级状态机(待机面板版本行 + 设置 → 关于)
    upd: UiState,
    /// 当前这次检查是不是自动检查(启动 / 定时;自动检查失败保持沉默)
    upd_auto: bool,
    /// 下一次自动检查的触发时刻(启动后 2 秒第一次,之后每隔 6 小时复查)
    upd_auto_at: Option<Instant>,
    /// 升级重启完成后的确认文案 + 出现时刻(版本行上显示几秒)
    upd_note: Option<(String, Instant)>,
    /// 已发出替换重启、正等着进程退出:之后不再重复触发
    restarting: bool,
    /// 自检:POINTTOFIX_UPDATETEST=1 时,发现新版本后自动点一次 ↑(只点一次)
    updtest_fired: bool,
    // 设置(语言 + 关于)
    show_settings: bool,
    lang: Lang,
    /// 签名章文字(设置面板可改,跨启动保留)
    signature: String,
    /// 存图格式 / 清晰度(设置面板)
    shot: ShotSettings,
    // 橡皮
    eraser_last: Option<Pos2>,
    // 可拖动位置(逻辑坐标,跨启动保留)
    bar_pos: Option<Pos2>,
    /// 待机面板位置(物理像素,跨启动保留;换显示器/DPI 都不漂移)
    standby_px: Option<Pos2>,
    /// 待机面板物理尺寸与 STANDBY_SIZE × egui_ppp 连续不一致的帧数(尺寸守卫用)
    standby_size_mismatch: u32,
    /// 待机面板拖拽中:光标相对窗口左上角的抓取偏移(物理像素)。
    /// Some = 正在拖,按住期间每帧把窗口挪到「光标 - 偏移」
    standby_drag_offset: Option<(i32, i32)>,
    /// 覆盖层窗口句柄:按物理像素精确铺到目标显示器上
    hwnd: Option<HWND>,
    /// 标注目标显示器(「开始标注」按钮所在的那块屏)的物理矩形;待机时为主屏。
    /// 覆盖层只铺这一块屏,窗口内坐标 = 这块屏内的坐标。
    screen: (i32, i32, i32, i32),
    /// 本次标注锁定的显示器句柄(显示器改分辨率时按它重新取矩形)
    active_mon: Option<HMONITOR>,
    /// 虚拟桌面(所有显示器拼合)物理矩形,用于发现显示器布局变化
    virtual_rect: (i32, i32, i32, i32),
    /// 各显示器物理矩形(虚拟桌面坐标),用于把待机面板吸附到真实屏幕上
    monitors: Vec<(i32, i32, i32, i32)>,
    /// 上次铺屏时的窗口 DPI:DPI 变化后需要重新铺满(winit 会按逻辑尺寸缩放窗口)
    layout_ppp: f32,
    /// 工具条在缩放 1.0 时的自然高度(logical),由上一帧实测得到
    bar_unit_h: f32,
    /// 工具条缩放:显示器太矮装不下整条工具条时按比例缩小
    bar_scale: f32,
    /// POINTTOFIX_GEOM_LOG 时的日志节流计数
    geom_log_frames: u32,
    /// 自检:进入标注模式 N 帧后自动触发去背(模拟点击 ⊠)
    selftest_countdown: u32,
    /// 自检:POINTTOFIX_TEXTTEST=1 时,激活后 N 帧自动用文字工具打开编辑(验证文字输入/Esc 链路)
    texttest_frames: u32,
    /// 自检:POINTTOFIX_GALLERYTEST=1 时,激活后 N 帧自动打开画廊(配合 AUTOSAVE 导出帧验证画廊渲染)
    gallerytest_frames: u32,
    // 截图合成管线(DWM 透明窗口不在 BitBlt 里,需合入 egui 帧缓冲)
    shot_job: Option<ShotJob>,
    shot_phase: ShotPhase,
    shot_slot: Arc<Mutex<Option<(ShotJob, Arc<ColorImage>)>>>,
    shot_skip_chrome: bool,
    /// 去背抓图帧:隐藏标注层(标注是独立矢量层,不进背景处理)
    shot_skip_ink: bool,
    /// OCR 标注捕获帧:隐藏桌面底图与 region_clean,帧缓冲里只留墨迹
    shot_skip_backdrop: bool,
    /// 保存主图成功后待捕获的画廊侧车目标路径(Some = 还差一帧白底墨迹帧)
    ink_sidecar: Option<std::path::PathBuf>,
    /// 待机面板 / 工具条位置
    shot_sent_wait: u32,
    /// 去背进行中:隐藏覆盖层,等干净画面真正合成上屏后再抓屏(抓屏会连带覆盖层一起抓)
    debak_started: Option<Instant>,
    /// 去背至少还要再画几帧干净画面,保证有完整帧被呈现
    debak_frames: u32,
    /// 调试模式:截图包含工具条/选框等界面元素
    debug_shot: bool,
    /// 自检:进入标注模式 N 帧后自动存一张图(验证截图合成管线)
    autosave_frames: u32,
    /// 自检:进入标注模式 N 帧后自动 Ctrl+C(验证剪贴板链路)
    autocopy_frames: u32,
    /// 自检:POINTTOFIX_STAMPTEST=1 时,激活后 N 帧自动盖勾/叉章(验证盖章链路)
    stamp_frames: u32,
    // ---------- 托盘 ----------
    tray: Option<tray::Tray>,
    /// × 之后待机面板藏进托盘(真退出走托盘菜单)
    hidden: bool,
    // ---------- 画廊 ----------
    show_gallery: bool,
    gallery: gallery::GalleryUi,
    /// 主画双击的全屏查看(独立视口,开启时主窗口输入全让位)
    viewer_open: bool,
    /// 进入标注那一刻的来源软件标题(画廊 app_name 列,RAG 的"来源"维度)
    source_app: Option<String>,
    /// 进入标注时冻结的原始屏幕画面(OCR 直接从内存裁选区,不再抓屏)
    backdrop_shot: Option<capture::Shot>,
    // ---------- OCR(手动触发,识别标注内容 + 序号圆标) ----------
    ocr_pending: Option<u64>,
    /// 序号圆标(逻辑坐标 + 编号),烙进导出图
    ocr_badges: Vec<(Rect, u32)>,
    /// 最近一次识别的文本行(结果窗口 + 入库)
    ocr_lines: Vec<ocr::OcrLine>,
    ocr_failed: bool,
    /// 模型缺失只提示一次(避免每张截图都弹)
    ocr_missing_notified: bool,
    show_ocr: bool,
    // ---------- 模型下载 ----------
    /// 已 toast 过终态的下载项(完成/失败只提示一次)
    dl_seen: Vec<ModelKind>,
    dl_source: Source,
    // ---------- 手绘签名 ----------
    /// 归一化笔画模板(设置里手绘;None = 还没画过)
    hand_signature: Option<Vec<Vec<Pos2>>>,
    sig_editor: Option<SigEditor>,
}

/// 手绘签名编辑器状态
struct SigEditor {
    /// 画布坐标的笔画
    strokes: Vec<Vec<Pos2>>,
    drawing: bool,
}

pub struct TextEditor {
    pos: Pos2,
    buf: String,
    /// 输入法组词中的临时文本(None = 不在组词;空串视为已取消)
    preedit: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
struct RegionSel {
    start: Pos2,
    cur: Pos2,
}

/// 待机面板底部版本行的内容,由升级状态推导(见 [`status_line`])
#[derive(Clone, Debug, PartialEq)]
enum StatusLine {
    /// 只有当前版本
    Version,
    /// 发现新版本:↑ 一键升级徽标 + 新版本号
    Upgrade(String),
    /// 升级包下载中:徽标 + 百分比(总长未知时为 None)
    Downloading(String, Option<u8>),
    /// 升级失败:红字,点击重新检查(悬停看原因)
    Failed(String),
    /// 刚升级重启完:绿字「已升级到 vX」
    Updated(String),
}

/// 升级状态 → 面板版本行。`progress` 是 update::snapshot() 的下载进度;
/// `note` 是重启后的确认文案(没过期才传,优先于一切)。
///
/// Ready(下载完、等回到待机自动重启)在待机下只存在一帧,不单列:按普通版本行画。
fn status_line(upd: &UiState, progress: &download::Progress, note: Option<&str>) -> StatusLine {
    if let Some(msg) = note {
        return StatusLine::Updated(msg.to_string());
    }
    match upd {
        UiState::Available(info) => match progress.phase {
            download::Phase::Connecting => StatusLine::Downloading(info.version.clone(), None),
            download::Phase::Downloading => {
                let percent = (progress.total > 0).then(|| {
                    ((progress.received as f64 / progress.total as f64) * 100.0)
                        .round()
                        .clamp(0.0, 100.0) as u8
                });
                StatusLine::Downloading(info.version.clone(), percent)
            }
            // 其余(还没开始下载,或上次下载 Done/Failed/Cancelled 的残留):都是待点击的 ↑
            _ => StatusLine::Upgrade(info.version.clone()),
        },
        UiState::Failed(msg) => StatusLine::Failed(msg.clone()),
        _ => StatusLine::Version,
    }
}

/// 托盘悬停提示:「PointToFix v0.3.4」,发现新版本时追加「 · 有新版本 v0.3.5」。
/// 面板藏进托盘后,这里是唯一还能看到版本和升级提醒的地方。
fn tray_tooltip_text(version: &str, new: Option<&str>, tr: &i18n::Strings) -> String {
    let mut s = format!("PointToFix v{version}");
    if let Some(v) = new {
        s.push_str(" · ");
        s.push_str(&i18n::fill(tr.upd_tray_new, &[v]));
    }
    s
}

/// 版本行里的 ↑ 徽标:圆形底 + 白色向上箭头。`clickable=false` 时只是个进度指示(下载中)。
/// 命中区比图形大一圈:100% 缩放的副屏上面板只有 132px 宽,光秃秃的 13px 圆不好点。
fn upgrade_badge(ui: &mut egui::Ui, clickable: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(18.0, 15.0),
        if clickable { egui::Sense::click() } else { egui::Sense::hover() },
    );
    let bg = match (clickable, resp.hovered()) {
        (false, _) => UPGRADE_ACCENT.gamma_multiply(0.45),
        (true, true) => UPGRADE_ACCENT.gamma_multiply(0.8),
        (true, false) => UPGRADE_ACCENT,
    };
    let d = 13.0;
    let circle = Rect::from_center_size(rect.center(), egui::vec2(d, d));
    ui.painter().circle_filled(circle.center(), d / 2.0, bg);
    icons::draw(ui.painter(), Icon::Upgrade, circle.shrink(2.6), Color32::WHITE, bg);
    if clickable {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

impl App {
    /// `start_hidden`:升级重启前面板藏在托盘的,新进程也藏着启动(见 update.rs)
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool) -> Self {
        // 诊断日志的时间戳基准(见 uplog):越早初始化越准
        let _ = PROCESS_START.set(Instant::now());
        cc.egui_ctx.set_visuals(egui::Visuals::light());
        load_cjk_font(&cc.egui_ctx);
        let (standby_px, bar_pos, debug_shot, lang, shot, bg_method, dark_light, signature) =
            load_ui_state();
        let tr = lang.strings();
        let tray = tray::init(
            &cc.egui_ctx,
            tr.tray_show,
            tr.tray_exit,
            &tray_tooltip_text(VERSION, None, tr),
        );
        if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
            eprintln!("[geom] startup: tray.is_some()={}", tray.is_some());
        }
        // 铺满虚拟屏要按物理像素精确定位,egui 的视口命令只有逻辑坐标(要经过窗口 DPI 换算),
        // 跨不同 DPI 的显示器会偏,所以这里留一份 HWND 直接 SetWindowPos
        let hwnd = cc.window_handle().ok().and_then(|handle| match handle.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        });
        Self {
            mode: Mode::Standby,
            canvas: Canvas::default(),
            tool: Tool::Pen,
            color: PEN_COLORS[0],
            opaque: true,
            width: 4.0,
            drawing: false,
            text_edit: None,
            overlay_ime: None,
            pill_guard: 0,
            autotest_frames: 0,
            toast: None,
            placed: false,
            region_armed: false,
            region_sel: None,
            region_zoom: 1.0,
            zoom_base: None,
            zoom_dirty: false,
            bg_method,
            dark_light,
            bg_pending: None,
            bg_pending_sel: None,
            bg_pending_since: None,
            region_clean: None,
            backdrop: None,
            pending_entry: false,
            magnifier: false,
            zoom: 2.5,
            mag_tex: None,
            logo: None,
            upd: UiState::Idle,
            upd_auto: false,
            // 直入标注模式(START_ACTIVE)不自动检查:全屏演示中不弹提醒
            upd_auto_at: (std::env::var("POINTTOFIX_START_ACTIVE").is_err())
                .then(|| Instant::now() + UPDATE_CHECK_DELAY),
            // 升级重启拉起的新进程:版本行上确认一句「已升级到 vX」
            upd_note: update::is_post_restart()
                .then(|| (i18n::fill(tr.upd_done, &[&format!("v{VERSION}")]), Instant::now())),
            restarting: false,
            updtest_fired: false,
            show_settings: false,
            lang,
            signature,
            shot,
            eraser_last: None,
            bar_pos,
            standby_px,
            standby_size_mismatch: 0,
            standby_drag_offset: None,
            hwnd,
            screen: capture::primary_monitor_rect(),
            active_mon: None,
            virtual_rect: capture::virtual_screen(),
            monitors: capture::monitor_rects(),
            layout_ppp: 1.0,
            bar_unit_h: 620.0,
            bar_scale: 1.0,
            geom_log_frames: 0,
            selftest_countdown: 0,
            shot_job: None,
            shot_phase: ShotPhase::Idle,
            shot_slot: Arc::new(Mutex::new(None)),
            shot_skip_chrome: false,
            shot_skip_ink: false,
            shot_skip_backdrop: false,
            ink_sidecar: None,
            shot_sent_wait: 0,
            debak_started: None,
            debak_frames: 0,
            debug_shot,
            autosave_frames: 0,
            autocopy_frames: 0,
            stamp_frames: 0,
            texttest_frames: 0,
            gallerytest_frames: 0,
            tray,
            hidden: start_hidden,
            show_gallery: false,
            gallery: gallery::GalleryUi::default(),
            viewer_open: false,
            source_app: None,
            backdrop_shot: None,
            ocr_pending: None,
            ocr_badges: Vec::new(),
            ocr_lines: Vec::new(),
            ocr_failed: false,
            ocr_missing_notified: false,
            show_ocr: false,
            dl_seen: Vec::new(),
            dl_source: Source::ModelScope,
            hand_signature: load_hand_signature(),
            sig_editor: None,
        }
    }

    // ---------- 窗口几何(多显示器) ----------

    /// 当前标注显示器的逻辑尺寸(egui 坐标)= 物理像素 ÷ 窗口 DPI。
    /// 覆盖层只铺这一块屏,所以它同时也是窗口内可用的全部范围。
    fn screen_logical(&self, ctx: &Context) -> Vec2 {
        let (_, _, w, h) = self.screen;
        let ppp = ctx.pixels_per_point().max(0.1);
        Vec2::new(w as f32 / ppp, h as f32 / ppp)
    }

    /// 把标注层铺到目标显示器上(只铺这一块屏,不跨屏)。
    /// 直接对 HWND 按物理像素 SetWindowPos:窗口无边框,客户区即窗口区,
    /// 不受"逻辑坐标 × 窗口 DPI"换算影响。目标矩形由 `self.screen` 给出。
    fn fit_overlay_to_monitor(&mut self, ctx: &Context) {
        let (vx, vy, vw, vh) = self.screen;
        self.layout_ppp = ctx.pixels_per_point();
        if let Some(hwnd) = self.hwnd {
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    vx,
                    vy,
                    vw,
                    vh,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                )
            };
        } else {
            // 极端情况下拿不到 HWND(窗口尚未创建):退回视口命令,精度差一点但能用
            let ppp = self.layout_ppp.max(0.1);
            let logical = |v: i32| v as f32 / ppp;
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(Pos2::new(
                logical(vx),
                logical(vy),
            )));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(logical(vw), logical(vh))));
        }
        // 多显示器排查用:POINTTOFIX_GEOM_LOG=1 打印每次铺屏后的真实窗口矩形
        if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
            let actual = self.hwnd.and_then(|h| {
                let mut r = windows::Win32::Foundation::RECT::default();
                unsafe { GetWindowRect(h, &mut r).ok()? };
                Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
            });
            eprintln!(
                "[geom] target=({vx},{vy},{vw},{vh}) ppp={} window={actual:?}",
                ctx.pixels_per_point()
            );
        }
    }

    /// 抓当前目标显示器的画面,作为标注的不透明底图。
    /// 抓之前先隐藏窗口(并且等 DWM 合成完),否则待机面板会一起被拍进去、
    /// 重铺显示器时还会把工具栏/标注拍进去。
    fn grab_backdrop(&self) -> Option<capture::Shot> {
        let hwnd = self.hwnd?; // 拿不到 HWND 就没法先隐藏窗口,放弃底图(退回透明覆盖)
        let (x, y, w, h) = self.screen;
        if w <= 0 || h <= 0 {
            return None;
        }
        disable_transitions(hwnd);
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        capture::flush_composition();
        capture::capture_region_px(x, y, w, h, self.lang).ok()
    }

    /// grab_backdrop 把窗口藏起来了,铺好屏幕后要重新显示
    fn show_overlay(&self) {
        if let Some(hwnd) = self.hwnd {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    /// 按物理像素移动窗口:egui 的位置命令会乘当前窗口 DPI,先除回去即可精确落位,
    /// 于是待机面板从小 DPI 屏挪到大 DPI 屏时位置也不会漂
    fn move_window_px(&self, ctx: &Context, p: Pos2) {
        let ppp = ctx.pixels_per_point().max(0.1);
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(Pos2::new(p.x / ppp, p.y / ppp)));
    }

    /// 把物理像素矩形 [p, p+size] 吸附到某台显示器内。
    /// 只夹到虚拟桌面矩形是不够的:多屏之间有空隙(上方副屏比主屏窄时,
    /// 虚拟屏右上角就不属于任何显示器),UI 摆进去会整块看不见。
    /// 优先取包含中心的显示器,否则取最近的一台,再夹到它的范围内。
    fn snap_px_to_monitor(&self, p: Pos2, size: Vec2) -> Pos2 {
        let monitors = &self.monitors;
        let center = Pos2::new(p.x + size.x / 2.0, p.y + size.y / 2.0);
        let inside = |m: &(i32, i32, i32, i32)| {
            center.x >= m.0 as f32
                && center.x <= (m.0 + m.2) as f32
                && center.y >= m.1 as f32
                && center.y <= (m.1 + m.3) as f32
        };
        let idx = monitors.iter().position(inside).unwrap_or_else(|| {
            monitors
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    let d = |m: &(i32, i32, i32, i32)| {
                        let cx = m.0 as f32 + m.2 as f32 / 2.0 - center.x;
                        let cy = m.1 as f32 + m.3 as f32 / 2.0 - center.y;
                        cx * cx + cy * cy
                    };
                    d(a).total_cmp(&d(b))
                })
                .map(|(i, _)| i)
                .unwrap_or(0)
        });
        let (mx, my, mw, mh) = monitors[idx];
        let max_x = ((mx + mw) as f32 - size.x).max(mx as f32);
        let max_y = ((my + mh) as f32 - size.y).max(my as f32);
        Pos2::new(p.x.clamp(mx as f32, max_x), p.y.clamp(my as f32, max_y))
    }

    /// 待机面板的物理坐标限制在某台显示器内(拔显示器/改分辨率后不会跑到屏幕外或空隙里)
    fn clamp_standby_px(&self, p: Pos2, ppp: f32) -> Pos2 {
        let margin = 8.0 * ppp;
        let size = Vec2::new(
            STANDBY_SIZE.x * ppp + margin,
            STANDBY_SIZE.y * ppp + margin,
        );
        self.snap_px_to_monitor(p, size)
    }

    /// 没有保存位置时待机面板的默认摆放:主屏右上角
    fn default_standby_px(&self, ppp: f32) -> Pos2 {
        let (w, _) = capture::screen_size();
        Pos2::new(
            (w as f32 - (STANDBY_SIZE.x + 8.0) * ppp).max(8.0 * ppp),
            8.0 * ppp,
        )
    }

    /// 跟随显示器变化(热插拔 / 改分辨率 / 改缩放):
    /// 待机时刷新显示器列表(面板吸附用);标注时按锁定的显示器重新取矩形并铺满
    /// (DPI 变化时 winit 会按逻辑尺寸缩放窗口,必须再按物理像素铺一次)
    fn sync_screen_layout(&mut self, ctx: &Context) {
        let vrect = capture::virtual_screen();
        let layout_changed = vrect != self.virtual_rect;
        if layout_changed {
            self.virtual_rect = vrect;
            self.monitors = capture::monitor_rects();
            // 待机面板可能正停在「旧布局里合法、新布局里够不着」的位置(比如
            // 停靠的那台屏被拔了):钳回最近的显示器,否则右上角 × 点不到,
            // 面板整块看不见,只能重启。拖拽中不动手(standby_drag_follow 自己会钳)。
            if self.mode == Mode::Standby
                && !self.pending_entry
                && self.standby_drag_offset.is_none()
            {
                if let Some(hwnd) = self.hwnd {
                    let mut r = RECT::default();
                    if unsafe { GetWindowRect(hwnd, &mut r) }.is_ok() {
                        let p = Pos2::new(r.left as f32, r.top as f32);
                        let ppp = ctx.pixels_per_point().max(0.1);
                        let clamped = self.clamp_standby_px(p, ppp);
                        if (clamped.x - p.x).abs() > 0.5 || (clamped.y - p.y).abs() > 0.5 {
                            self.move_window_px(ctx, clamped);
                        }
                    }
                }
            }
        }
        if self.mode != Mode::Active {
            return;
        }
        let rect = self.active_mon.and_then(capture::monitor_rect);
        if rect.is_none() {
            self.active_mon = None; // 目标显示器被拔掉了:退回主屏
        }
        let rect = rect.unwrap_or_else(capture::primary_monitor_rect);
        let ppp = ctx.pixels_per_point();
        if layout_changed || rect != self.screen || (ppp - self.layout_ppp).abs() > 0.001 {
            self.screen = rect;
            // 显示器/分辨率/DPI 变了:旧底图作废,重新冻结当前画面
            let grabbed = self.grab_backdrop();
            self.backdrop_shot = grabbed.clone();
            self.backdrop = grabbed.map(|shot| {
                let image = ColorImage::from_rgba_unmultiplied(
                    [shot.width as usize, shot.height as usize],
                    &shot.rgba,
                );
                ctx.load_texture("backdrop", image, TextureOptions::LINEAR)
            });
            self.fit_overlay_to_monitor(ctx);
            self.show_overlay();
        }
    }

    /// 待机面板尺寸守卫:把窗口物理尺寸钉回 STANDBY_SIZE × egui 倍率。
    ///
    /// 为什么基准是 egui 的 ppp(winit 的窗口 scale)而不是 GetDpiForWindow:
    /// 输入链路按 winit 的 scale 把物理坐标除成逻辑坐标,渲染布局也用同一个
    /// scale——所以窗口物理尺寸必须等于 STANDBY_SIZE × egui_ppp,画面与命中才
    /// 对得上。实测这台机器(主屏 2560×1600@200% + 上方副屏 1920×1080@100%)会
    /// 向这个无边框常驻顶窗发虚假的 WM_DPICHANGED(96):winit 按建议矩形把窗口
    /// 砍半(264×268 → 132×134)、位置也减半,却不更新 scale,egui 仍按 2× 渲染
    /// ——「2× 渲染进一半大小的窗口」(画廊独立视口注释同款坑):帧缓冲被缩小
    /// 塞回窗口看着正常,输入坐标却被砍半,面板右半/下半的控件(右上角 ×)
    /// 永远点不到——「点 × 没反应」就是这个。以 egui_ppp 为基准把尺寸钉回去,
    /// 渲染与输入重新一致;若 winit 真换了 DPI(面板被拖到 100% 副屏),scale
    /// 跟着变,钉出的尺寸也随之正确。
    ///
    /// 连续 2 帧不一致才动手:虚假 DPICHANGED 常带 winit 自愈(实测窗口会在
    /// 132×134 与 264×268 之间乒乓后自己回到正确尺寸),立刻 SetWindowPos 会跟
    /// 它打架;稳定的不一致才钉。位置保持左上角不动(拖拽中 winit 自己跟随
    /// 光标,这里只纠正尺寸),尺寸一致时什么都不做。
    fn enforce_standby_size(&mut self, ctx: &Context) {
        if self.mode != Mode::Standby || self.pending_entry {
            self.standby_size_mismatch = 0;
            return;
        }
        let Some(hwnd) = self.hwnd else { return };
        let ppp = ctx.pixels_per_point().max(0.1);
        let mut r = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
            return;
        }
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let want_w = (STANDBY_SIZE.x * ppp).round() as i32;
        let want_h = (STANDBY_SIZE.y * ppp).round() as i32;
        if (w - want_w).abs() <= 1 && (h - want_h).abs() <= 1 {
            self.standby_size_mismatch = 0;
            return;
        }
        self.standby_size_mismatch += 1;
        if self.standby_size_mismatch < 3 {
            return;
        }
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                want_w,
                want_h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
        // 多显示器排查用:同时打出 win32 侧 DPI,便于对照 egui ppp 是否被 winit 报错
        if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            eprintln!(
                "[geom] standby size pinned: {w}x{h} -> {want_w}x{want_h} (egui ppp {ppp}, winDpi {dpi})"
            );
        }
    }

    /// 拖拽开始:记录光标到窗口左上角的物理偏移(拖动全程窗口与光标保持这个相对位置)
    fn begin_standby_drag(&self) -> Option<(i32, i32)> {
        let hwnd = self.hwnd?;
        let mut pt = POINT::default();
        unsafe { GetCursorPos(&mut pt).ok()? };
        let mut r = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut r).ok()? };
        Some((pt.x - r.left, pt.y - r.top))
    }

    /// 拖拽跟随:把窗口挪到「当前光标 - 抓取偏移」。物理像素直达 HWND,
    /// 不经过 egui 的逻辑坐标换算,跨 DPI 边界也不会漂。
    ///
    /// 目标点必须再钳回最近显示器:跟随是 1:1 的,不钳的话面板能被推进多屏
    /// 死区(比如本机主屏右侧 x>2560 的空隙),右上角 × 悬在光标够不着的区域,
    /// 「拖过之后 × 失灵」就是这么来的。
    fn standby_drag_follow(&self) {
        let Some((ox, oy)) = self.standby_drag_offset else { return };
        let Some(hwnd) = self.hwnd else { return };
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        let mut r = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
            return;
        }
        let size = Vec2::new((r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let p = self
            .snap_px_to_monitor(Pos2::new((pt.x - ox) as f32, (pt.y - oy) as f32), size);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                p.x as i32,
                p.y as i32,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    // ---------- 状态切换 ----------

    /// 点击「开始标注」:锁定目标显示器,藏起待机面板,推迟到下一帧再抓底图和铺屏。
    /// 中间隔一帧是必要的:ShowWindow(SW_HIDE) 后 DWM 要下一次合成才把面板
    /// 从屏幕上抹掉,立刻 BitBlt 抓到的画面里还会留着面板残影。
    fn begin_enter_active(&mut self, ctx: &Context) {
        self.region_zoom = 1.0;
        // 进入标注:关掉待机打开的画廊/全屏查看视口(独立视口随 show_gallery 消亡)
        self.show_gallery = false;
        self.viewer_open = false;
        // 设置面板同理:待机的独立视口随 show_settings 消亡,标注态也不弹窗
        self.show_settings = false;
        // 只标注「开始标注」按钮所在的那块显示器。按钮在待机面板上,
        // 用面板中心的物理坐标找显示器;拿不到就退鼠标位置,再退主屏。
        let ppp = ctx.pixels_per_point();
        let anchor = self
            .standby_px
            .map(|p| {
                (
                    (p.x + STANDBY_SIZE.x * ppp / 2.0) as i32,
                    (p.y + STANDBY_SIZE.y * ppp / 2.0) as i32,
                )
            })
            .or_else(capture::cursor_point)
            .unwrap_or((0, 0));
        self.active_mon = capture::monitor_from_point(anchor.0, anchor.1);
        self.screen = self
            .active_mon
            .and_then(capture::monitor_rect)
            .unwrap_or_else(capture::primary_monitor_rect);
        self.pending_entry = true;
        if let Some(hwnd) = self.hwnd {
            disable_transitions(hwnd);
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        ctx.request_repaint();
    }

    fn enter_active(&mut self, ctx: &Context) {
        if std::env::var("POINTTOFIX_KEY_LOG").is_ok() {
            eprintln!("[mode] enter_active");
        }
        self.pending_entry = false;
        self.mode = Mode::Active;
        self.region_zoom = 1.0;
        // 底图:窗口已经藏了整整一帧,画面里不会带待机面板。
        // 这张底图让标注层不再依赖窗口透明:部分 AMD/NVIDIA 驱动和远程桌面
        // 会把透明 wgpu 窗口合成成纯黑,铺上底图后最坏也只是"冻结的画面"。
        let grabbed = self.grab_backdrop();
        // 同一份原始画面留给 OCR:框选完成后直接从内存裁区域,
        // 不用再抓屏(抓屏会连带覆盖层,还要等 DWM 合成)
        self.backdrop_shot = grabbed.clone();
        self.backdrop = grabbed.map(|shot| {
            let image = ColorImage::from_rgba_unmultiplied(
                [shot.width as usize, shot.height as usize],
                &shot.rgba,
            );
            ctx.load_texture("backdrop", image, TextureOptions::LINEAR)
        });
        // 来源软件:进入标注瞬间沿 Z 序找刚被切走的应用(画廊 app_name 列)
        self.source_app = capture::previous_app_title();
        self.ocr_pending = None;
        self.ocr_badges.clear();
        self.ocr_lines.clear();
        self.ocr_failed = false;
        self.ocr_missing_notified = false;
        self.fit_overlay_to_monitor(ctx);
        self.show_overlay();
        // 恢复上次的选框区域(默认显示选框,不进入拖拽定义模式);超出当前屏幕的部分裁掉
        let ls = self.screen_logical(ctx);
        let (lw, lh) = (ls.x, ls.y);
        if let Some((x, y, rw, rh)) = load_saved_region(ctx.pixels_per_point()) {
            let x = x.clamp(0.0, (lw - 8.0).max(0.0));
            let y = y.clamp(0.0, (lh - 8.0).max(0.0));
            let rw = rw.min(lw - x);
            let rh = rh.min(lh - y);
            if rw > 4.0 && rh > 4.0 {
                self.region_sel = Some(RegionSel {
                    start: Pos2::new(x, y),
                    cur: Pos2::new(x + rw, y + rh),
                });
            }
        }
        // 抢焦点前先摘掉本窗口的 IME 关联:纯标注不需要输入法,
        // 微软拼音的浮动工具栏不再被焦点唤出。
        // 文字工具、设置面板的签名输入需要打字,active_ui 每帧按需恢复。
        if let Some(hwnd) = self.hwnd {
            capture::ime_set(hwnd, false);
            self.overlay_ime = Some(false);
        }
        // 通义千问在监听前台窗口切换:覆盖层一全屏,它的语音输入条约 0.7s 后弹出
        // (取证:差分窗口扫描 2026-11-08)。入场先收一次,再巡检约 3 秒兜住延迟弹出
        capture::dismiss_voice_pill();
        self.pill_guard = 180;
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        // 调试:POINTTOFIX_DEBACK=1 启动即对恢复的选区执行去背(自动化测试用)
        if std::env::var("POINTTOFIX_DEBACK").is_ok() {
            self.toggle_region_clean(ctx);
        }
        // 自检:POINTTOFIX_CLICKTEST=1 时,激活后第 10 帧调用 ⊠ 按钮同一处理函数
        if std::env::var("POINTTOFIX_CLICKTEST").is_ok() {
            self.selftest_countdown = 10;
        }
        // 自检:POINTTOFIX_AUTOSAVE=1 时,激活后约 2 秒自动执行一次「存图」
        if std::env::var("POINTTOFIX_AUTOSAVE").is_ok() {
            self.autosave_frames = 80;
        }
        // 自检:POINTTOFIX_AUTOCOPY=1 时,激活后约 2 秒自动执行一次 Ctrl+C
        if std::env::var("POINTTOFIX_AUTOCOPY").is_ok() {
            self.autocopy_frames = 100;
        }
        // 自检:POINTTOFIX_STAMPTEST=1 时,激活后自动盖勾/叉章并自动存图(验证盖章链路)
        if std::env::var("POINTTOFIX_STAMPTEST").is_ok() {
            self.stamp_frames = 40;
            self.autosave_frames = 100;
        }
        // 自检:POINTTOFIX_TEXTTEST=1 时,激活后约 5 秒自动用文字工具打开编辑
        // (验证文字输入 / Esc 退出链路;输入与 Esc 由外部真实按键注入)
        if std::env::var("POINTTOFIX_TEXTTEST").is_ok() {
            self.texttest_frames = 300;
        }
        // 自检:POINTTOFIX_GALLERYTEST=1 时,激活后约 0.5s 打开画廊(与 AUTOSAVE 组合可导出画廊渲染帧)
        if std::env::var("POINTTOFIX_GALLERYTEST").is_ok() {
            self.gallerytest_frames = 40;
        }
    }

    fn exit_active(&mut self, ctx: &Context, reason: &str) {
        // 诊断:模式退出埋点(POINTTOFIX_KEY_LOG 开启时输出)
        if std::env::var("POINTTOFIX_KEY_LOG").is_ok() {
            eprintln!("[mode] exit_active: {reason}");
        }
        // 保存选区供下次启动恢复
        save_region_state(self.region_sel, ctx.pixels_per_point());
        self.canvas.clear();
        self.text_edit = None;
        self.drawing = false;
        self.region_armed = false;
        self.region_sel = None;
        self.region_zoom = 1.0;
        self.zoom_base = None;
        self.zoom_dirty = false;
        self.region_clean = None;
        self.bg_pending = None;
        self.bg_pending_sel = None;
        self.bg_pending_since = None;
        self.backdrop = None;
        self.debak_started = None;
        self.debak_frames = 0;
        self.magnifier = false;
        self.show_settings = false;
        self.show_gallery = false;
        self.show_ocr = false;
        self.sig_editor = None;
        self.ocr_pending = None;
        self.ocr_badges.clear();
        self.ocr_lines.clear();
        self.ocr_failed = false;
        self.backdrop_shot = None;
        self.mode = Mode::Standby;
        self.active_mon = None;
        // 退出标注:恢复窗口默认 IME(待机面板的画廊搜索框要打中文)
        if let Some(hwnd) = self.hwnd {
            capture::ime_set(hwnd, true);
        }
        self.overlay_ime = None;
        // 退出同样是焦点切换,千问语音条会再弹一次,当场收掉;巡检只属于标注态,清零
        capture::dismiss_voice_pill();
        self.pill_guard = 0;
        self.screen = capture::primary_monitor_rect();
        // 回到进入标注前的位置(多显示器时不会莫名其妙跳回主屏);没有记录才放主屏右上角
        let ppp = ctx.pixels_per_point();
        let pos_px = self.standby_px.unwrap_or_else(|| self.default_standby_px(ppp));
        self.move_window_px(ctx, self.clamp_standby_px(pos_px, ppp));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(STANDBY_SIZE));
    }

    // ---------- 待机界面 ----------

    fn standby_ui(&mut self, ctx: &Context, ui: &mut egui::Ui) {
        let tr = self.lang.strings();
        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(240, 240, 242, 248))
                    .corner_radius(egui::epaint::CornerRadius::same(8)),
            )
            .show(ui, |ui| {
                // 顶部拖动条:按住可移动小面板
                let grip = ui.allocate_response(
                    egui::vec2(ui.available_width(), 12.0),
                    egui::Sense::drag(),
                );
                if grip.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::Grab);
                }
                // 拖动不用 ViewportCommand::StartDrag(OS 模态拖拽循环):那条路有两道坑——
                // egui-winit 要求窗口持有焦点才执行 drag_window(刚点过别的窗口就静默失效),
                // 且 winit 处理 WM_NCLBUTTONDOWN 时会补发一条 dummy WM_MOUSEMOVE 把刚开的
                // 模态循环立刻取消,面板根本拖不动、更别说跨屏。改成画廊视口同款思路:
                // 记下抓取偏移,按住期间每帧把窗口直接 SetWindowPos 到「光标 - 偏移」,
                // 全程物理像素,不依赖焦点,跨 DPI 显示器也没有模态循环踩踏问题。
                if grip.drag_started() {
                    self.standby_drag_offset = self.begin_standby_drag();
                }
                if grip.drag_stopped() {
                    self.standby_drag_offset = None;
                }
                if grip.dragged() {
                    self.standby_drag_follow();
                }
                // 顶行:标题 + 右上角关闭(×)
                // 标题前的 logo:内嵌 PNG,首帧解码成纹理,尺寸对齐 12pt 标题
                if self.logo.is_none() {
                    if let Ok(img) = image::load_from_memory(include_bytes!("../assets/pointtofixcraft.png")) {
                        let img = img.into_rgba8();
                        let (w, h) = img.dimensions();
                        self.logo = Some(ctx.load_texture(
                            "logo",
                            ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &img.into_raw()),
                            TextureOptions::LINEAR,
                        ));
                    }
                }
                // 标题文字的左边缘:底部版本行按它缩进,上下两行左对齐
                let mut title_left = 0.0;
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    if let Some(tex) = self.logo.as_ref() {
                        ui.add(
                            egui::Image::new(tex).fit_to_exact_size(egui::vec2(14.0, 14.0)),
                        );
                    }
                    let title = ui.label(egui::RichText::new("PointToFix").strong().size(12.0));
                    title_left = title.rect.left();
                    // 标题旁的齿轮:直接打开设置面板(与 Ctrl+I / 工具条按钮共用 show_settings)
                    let (gear_rect, gear) =
                        ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                    let gear_bg = if gear.hovered() { HOVER_FILL } else { Color32::TRANSPARENT };
                    if gear.hovered() {
                        ui.painter().rect_filled(gear_rect, 4.0, gear_bg);
                    }
                    icons::draw(
                        ui.painter(),
                        Icon::Settings,
                        gear_rect.shrink(2.5),
                        DARK_TEXT,
                        gear_bg,
                    );
                    let gear = gear.on_hover_text(tr.tool_settings);
                    if gear.clicked() {
                        // 再点一下收起(设置视口自身也有 ×),与工具条设置按钮的开关行为一致
                        self.show_settings = !self.show_settings;
                        // 输入排查:齿轮点击回执(GEOM_LOG)
                        if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                            eprintln!(
                                "[geom] gear clicked rect={gear_rect:?} -> show_settings={}",
                                self.show_settings
                            );
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(2.0);
                        let close = ui.add_sized(
                            [20.0, 20.0],
                            egui::Button::new(egui::RichText::new("×").size(15.0)),
                        );
                        // 输入排查:指针在窗口内时打印 × 的命中状态(GEOM_LOG)
                        if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                            let in_window = ui.input(|i| {
                                i.pointer.latest_pos().is_some_and(|p| {
                                    p.x >= 0.0 && p.y >= 0.0
                                        && p.x <= STANDBY_SIZE.x
                                        && p.y <= STANDBY_SIZE.y
                                })
                            });
                            let any_down = ui.input(|i| i.pointer.any_down());
                            if in_window && (any_down || close.hovered() || grip.hovered()) {
                                let p = ui.input(|i| i.pointer.latest_pos());
                                eprintln!(
                                    "[geom] standby pointer={p:?} down={any_down} close.rect={:?} close.hovered={} close.clicked={} grip.rect={:?} gear.rect={:?} gear.hovered={} gear.clicked={}",
                                    close.rect,
                                    close.hovered(),
                                    close.clicked(),
                                    grip.rect,
                                    gear.rect,
                                    gear.hovered(),
                                    gear.clicked(),
                                );
                            }
                        }
                        if close.on_hover_text(tr.exit_program_tip).clicked() {
                            // 关闭 = 藏进托盘(真退出在托盘菜单);托盘建失败时保持旧行为
                            if self.tray.is_some() {
                                self.hidden = true;
                                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                            } else {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    // egui 0.37 默认把可点控件悬停光标设成手型;这里要正常箭头
                    if ui
                        .add_sized([104.0, 34.0], egui::Button::new(tr.start_annotate))
                        .on_hover_cursor(egui::CursorIcon::Default)
                        .clicked()
                    {
                        self.begin_enter_active(ctx);
                    }
                    ui.add_space(4.0);
                    if ui
                        .add_sized(
                            [104.0, 26.0],
                            egui::Button::new(
                                egui::RichText::new(tr.gallery_title).size(12.0),
                            ),
                        )
                        .on_hover_text(tr.tool_gallery)
                        .on_hover_cursor(egui::CursorIcon::Default)
                        .clicked()
                    {
                        self.show_gallery = true;
                    }
                });
                // 底部版本行:常显当前版本;有新版本时变成 ↑ 一键升级入口
                ui.add_space(6.0);
                self.version_line_ui(ui, title_left);
            });
        // 记录待机面板位置(拖动后跨启动保留)。存物理像素:面板挪到不同 DPI 的屏幕后
        // 逻辑坐标会随窗口 DPI 缩放,存逻辑值下次启动就会漂。
        // pending_entry 帧面板已经藏起来、正要去标注,这一帧的窗口位置没有意义
        // (POINTTOFIX_START_ACTIVE 时还是创建时的默认位置),不要覆盖已保存的位置。
        if !self.pending_entry {
            if let Some(outer) = ctx.input(|i| i.viewport().outer_rect) {
                let ppp = ctx.pixels_per_point();
                let p = Pos2::new(outer.min.x * ppp, outer.min.y * ppp);
                if self.standby_px.is_none_or(|q| q.distance(p) > 0.5) {
                    self.standby_px = Some(p);
                    self.save_state();
                }
            }
        }
    }

    /// 待机面板底部版本行,左边缘对齐到标题文字(`title_left`)。内容按 [`status_line`]
    /// 推导:平时只有版本号;发现新版本后出现 ↑ 徽标,点一下就下载 → 回到待机自动
    /// 替换重启(一键升级);下载中显示百分比;失败显示红字,点击重新检查。
    fn version_line_ui(&mut self, ui: &mut egui::Ui, title_left: f32) {
        let tr = self.lang.strings();
        let geom_log = std::env::var("POINTTOFIX_GEOM_LOG").is_ok();
        // 重启后的确认文案到点要自己消失:待机帧率很低(~2s/帧),期间补一个心跳
        let note = self
            .upd_note
            .as_ref()
            .filter(|(_, at)| at.elapsed() < UPDATE_NOTE_FOR)
            .map(|(msg, _)| msg.clone());
        if note.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        }
        let line = status_line(&self.upd, &update::snapshot(), note.as_deref());
        let current = format!("v{VERSION}");
        let text = |s: String, color: Color32| egui::RichText::new(s).size(9.5).color(color);
        let mut activate = false;
        // 版本行里各控件矩形的并集(埋点用):每个控件的 Response 过一遍记下矩形
        let mut row_rect = Rect::NOTHING;
        let mut track = |resp: egui::Response| -> egui::Response {
            row_rect = row_rect.union(resp.rect);
            resp
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            // egui 0.37 的水平布局没有「水平居中」(horizontal_centered 只是垂直居中),
            // 所以按标题文字的起始 x 手动缩进,让版本行和顶部的 "PointToFix" 左对齐
            ui.add_space((title_left - ui.cursor().left()).max(0.0));
            match line {
                StatusLine::Version => {
                    track(ui.label(egui::RichText::new(current).size(9.5).weak()));
                }
                StatusLine::Updated(msg) => {
                    track(ui.label(text(msg, UPGRADE_DONE)));
                }
                StatusLine::Upgrade(version) => {
                    track(ui.label(egui::RichText::new(current).size(9.5).weak()));
                    let tip = i18n::fill(tr.upd_arrow_tip, &[&version]);
                    if track(upgrade_badge(ui, true)).on_hover_text(tip).clicked() {
                        activate = true;
                    }
                    track(ui.label(text(version, UPGRADE_ACCENT).strong()));
                }
                StatusLine::Downloading(_version, percent) => {
                    track(ui.label(egui::RichText::new(current).size(9.5).weak()));
                    track(upgrade_badge(ui, false)).on_hover_text(tr.upd_downloading_tip);
                    let pct = percent.map_or_else(|| "…".to_string(), |p| format!("{p}%"));
                    track(ui.label(text(pct, UPGRADE_ACCENT)));
                }
                StatusLine::Failed(err) => {
                    let resp = track(
                        ui.label(text(tr.upd_retry.to_string(), RED)).on_hover_text(err),
                    );
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.upd_auto = false;
                        self.upd = UiState::Checking;
                        update::start_check();
                    }
                }
            }
        });
        if activate {
            self.start_upgrade();
        }
        // 版本行挤在面板底部(高度是算好的,见 STANDBY_SIZE):留个埋点量版本行
        // 实际矩形和内容底边,改了面板布局时能马上看出有没有超出
        if geom_log && (self.geom_log_frames <= 40 || self.geom_log_frames % 120 == 1) {
            eprintln!(
                "[geom] standby version_row={:?} content_bottom={:.1}/{:.0} note_shown={} upd={:?}",
                row_rect,
                ui.cursor().top(),
                STANDBY_SIZE.y,
                note.is_some(),
                self.upd
            );
        }
    }

    // ---------- 标注界面 ----------

    fn active_ui(&mut self, ctx: &Context) {
        let tr = self.lang.strings();
        // IME 联动:进入标注时已挂起输入法(见 enter_active),这里按需恢复——
        // 文字工具开着编辑器、或设置面板有签名输入框时要打字;其余状态保持挂起,
        // 输入法工具栏/候选窗不跟着焦点回来
        let want_ime = self.tool == Tool::Text || self.text_edit.is_some() || self.show_settings;
        if self.overlay_ime != Some(want_ime) {
            if let Some(hwnd) = self.hwnd {
                capture::ime_set(hwnd, want_ime);
                self.overlay_ime = Some(want_ime);
            }
        }
        // 入场巡检窗口:纯标注阶段每半秒再收一次千问语音条(焦点切换可能延迟弹出);
        // 进入打字状态(文字工具/设置面板)后不再打扰——那时弹语音条是用户自己开的
        if self.pill_guard > 0 {
            self.pill_guard -= 1;
            if !want_ime && self.pill_guard % 30 == 0 {
                capture::dismiss_voice_pill();
            }
        }
        // 画廊全屏查看打开时输入全归查看器(Esc/点击由 gallery_ui 关闭),
        // 不能让画布/热键/Esc 退出链同时响应
        if self.viewer_open {
            return;
        }
        // 文字编辑:先处理本帧的字符/输入法/退格/回车事件,再响应鼠标点击
        // (点击任意处都会提交;文字工具点到画布会在下方 begin_stroke 重新开编)
        if self.text_edit.is_some() {
            self.text_editor_input(ctx);
        }
        if ctx.input(|i| i.pointer.button_pressed(PointerButton::Primary)) && self.text_edit.is_some()
        {
            self.commit_text_edit();
        }
        // 画布画在背景层,工具条等 egui 浮窗在其上
        let canvas_painter = ctx.layer_painter(LayerId::new(Order::Background, Id::unique("canvas")));
        // 冻结的桌面底图:最底层,不随 shot_skip_ink/chrome 隐藏
        // (去背抓图、存图时它必须留在画面上,否则会抓到黑色/透明);
        // OCR 标注捕获帧除外——那一刻帧缓冲里只该有墨迹
        if !self.shot_skip_backdrop {
            if let Some(tex) = &self.backdrop {
                canvas_painter.image(
                    tex.id(),
                    Rect::from_min_size(Pos2::ZERO, self.screen_logical(ctx)),
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        if !self.shot_skip_ink {
            // 去背后的白底画面垫在墨迹下面:去背完成后显示,之后画的标注浮在白底之上。
            // 必须与墨迹画在同一层(且先画),否则 Middle 层的白底会盖住 Background 层的标注。
            // (OCR 标注捕获帧同样隐藏:去背结果属于截图内容,不算标注)
            if !self.shot_skip_backdrop {
                if let (Some(sel), Some(tex)) = (self.region_sel, self.region_clean.as_ref()) {
                    let r = Rect::from_two_pos(sel.start, sel.cur);
                    canvas_painter.image(
                        tex.id(),
                        r,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            }
            // 后台去背进行中:在选区中央显示进度(截图帧隐藏,不会进导出图)
            if !self.shot_skip_chrome {
                if let (Some(sel), true) = (self.region_sel, self.bg_pending.is_some()) {
                    let r = Rect::from_two_pos(sel.start, sel.cur);
                    let secs = self
                        .bg_pending_since
                        .map(|t| t.elapsed().as_secs())
                        .unwrap_or(0);
                    let label = if secs > 0 {
                        format!("{} ({}s)", tr.debak_processing, secs)
                    } else {
                        tr.debak_processing.to_string()
                    };
                    let painter =
                        ctx.layer_painter(LayerId::new(Order::Middle, Id::unique("bg_processing")));
                    let galley = painter.layout_no_wrap(
                        label,
                        FontId::proportional(15.0),
                        Color32::WHITE,
                    );
                    let box_rect = Rect::from_center_size(
                        r.center(),
                        galley.size() + egui::vec2(24.0, 14.0),
                    );
                    painter.rect_filled(box_rect, 6.0, Color32::from_black_alpha(150));
                    painter.galley(
                        box_rect.center() - galley.size() * 0.5,
                        galley,
                        Color32::WHITE,
                    );
                }
            }
            // OCR 进行中:选区左上角小状态(截图帧隐藏,不进导出图)
            if !self.shot_skip_chrome {
                if let (Some(sel), true) = (self.region_sel, self.ocr_pending.is_some()) {
                    let r = Rect::from_two_pos(sel.start, sel.cur);
                    let painter = ctx.layer_painter(LayerId::new(Order::Middle, Id::unique("ocr_indicator")));
                    let galley = painter.layout_no_wrap(
                        tr.ocr_running.to_string(),
                        FontId::proportional(12.0),
                        Color32::WHITE,
                    );
                    let box_rect = Rect::from_min_size(
                        r.left_top() + egui::vec2(8.0, 8.0),
                        galley.size() + egui::vec2(14.0, 8.0),
                    );
                    painter.rect_filled(box_rect, 4.0, Color32::from_black_alpha(150));
                    painter.galley(
                        box_rect.min + egui::vec2(7.0, 4.0),
                        galley,
                        Color32::WHITE,
                    );
                }
            }
            // 有选区时墨迹裁剪到选框内:超出选框的标注部分不显示(与导出画面一致)
            if let Some(sel) = self.region_sel {
                let r = Rect::from_two_pos(sel.start, sel.cur);
                self.canvas.paint(&canvas_painter.with_clip_rect(r));
            } else {
                self.canvas.paint(&canvas_painter);
            }
            // OCR 序号圆标:与墨迹同层(烙进导出图),选区存在时同样裁剪
            if !self.ocr_badges.is_empty() {
                let p = match self.region_sel {
                    Some(sel) => canvas_painter.with_clip_rect(Rect::from_two_pos(sel.start, sel.cur)),
                    None => canvas_painter.clone(),
                };
                draw_badges(&p, &self.ocr_badges);
            }
        }
        // 光标:文字编辑时用输入光标;悬停在画布上且当前是文字工具时也用输入光标
        // (预览"点击这里开始输入");其余保持十字光标。
        // 注意在 shot_skip_chrome 帧(截图/去背)不能改光标,避免光标进导出图
        let text_tool_hover = !self.shot_skip_chrome
            && self.text_edit.is_none()
            && self.tool == Tool::Text
            && !ctx.is_pointer_over_egui();
        if self.text_edit.is_some() || text_tool_hover {
            ctx.set_cursor_icon(CursorIcon::Text);
        } else {
            ctx.set_cursor_icon(CursorIcon::Crosshair);
        }

        // 框选矩形可视化(白线 + 外圈黑线;已有选区时标注尺寸)——截图帧隐藏
        if !self.shot_skip_chrome {
            if let Some(sel) = &self.region_sel {
                let r = Rect::from_two_pos(sel.start, sel.cur);
                canvas_painter.rect_stroke(r, 0.0, Stroke::new(2.0, Color32::BLACK), egui::epaint::StrokeKind::Outside);
                canvas_painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::WHITE), egui::epaint::StrokeKind::Inside);
                let ppp = ctx.pixels_per_point();
                let label = format!("{} × {} px", (r.width() * ppp) as i32, (r.height() * ppp) as i32);
                let pos = r.left_top() + egui::vec2(1.0, -6.0);
                canvas_painter.text(pos + egui::vec2(1.0, 1.0), Align2::LEFT_BOTTOM, &label, FontId::proportional(13.0), Color32::BLACK);
                canvas_painter.text(pos, Align2::LEFT_BOTTOM, &label, FontId::proportional(13.0), Color32::WHITE);
            }
        }

        if !self.shot_skip_chrome {
            self.toolbar_ui(ctx);
            self.draw_live_text(ctx, &canvas_painter);
            self.settings_ui(ctx);
        }

        // 橡皮擦圆形光标:圈出实际擦除范围(导出/截图帧隐藏,普通屏幕截图可见)
        if !self.shot_skip_chrome && self.tool == Tool::Eraser && !ctx.is_pointer_over_egui() {
            if let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) {
                let r = self.eraser_radius();
                canvas_painter.circle_stroke(
                    pos,
                    r + 0.5,
                    Stroke::new(3.0, Color32::from_black_alpha(90)),
                );
                canvas_painter.circle_stroke(pos, r, Stroke::new(1.5, Color32::WHITE));
            }
        }

        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        // 诊断:主键按下埋点(定位幽灵点击的坐标)
        if std::env::var("POINTTOFIX_KEY_LOG").is_ok()
            && ctx.input(|i| i.pointer.primary_pressed())
        {
            let p = ctx.input(|i| i.pointer.interact_pos());
            eprintln!("[ptr] click at {p:?} over_egui={}", ctx.is_pointer_over_egui());
        }
        let over_ui = ctx.is_pointer_over_egui();
        let editing = self.text_edit.is_some();
        let down = ctx.input(|i| i.pointer.button_down(PointerButton::Primary));
        let pos = ctx.input(|i| i.pointer.interact_pos());
        let shift = ctx.input(|i| i.modifiers.shift);

        if esc {
            // 优先级:正在框选拖拽 > 文字编辑 > 已有选区 > 放大镜 > 退出标注
            // (正在写字时 Esc 必须先退出文字;否则上次会话恢复的选区会把
            //  第一次 Esc 吃掉,用户看起来就是"Esc 退不出")
            if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                eprintln!(
                    "[esc] region_armed={} has_sel={} editing={}",
                    self.region_armed,
                    self.region_sel.is_some(),
                    editing
                );
            }
            if self.region_armed {
                self.region_armed = false;
                self.region_sel = None;
            } else if self.text_edit.take().is_some() {
                // 取消文字编辑
                if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                    eprintln!("[esc] text edit cancelled");
                }
            } else if self.region_sel.take().is_some() {
                // 清除选区,恢复全屏保存/复制
                self.region_zoom = 1.0;
                self.zoom_base = None;
                self.region_clean = None;
                self.bg_pending = None;
                self.bg_pending_sel = None;
                self.bg_pending_since = None;
                self.debak_started = None;
                self.debak_frames = 0;
                self.clear_ocr();
            } else if self.magnifier {
                self.magnifier = false;
            } else {
                self.canvas.current = None;
                self.drawing = false;
                self.exit_active(ctx, "esc");
            }
            return;
        }

        // 工具热键(文字编辑时不触发):Ctrl+R 框选 / Ctrl+M 放大镜 / Ctrl+I 设置
        // Ctrl+S 保存 / Ctrl+C 复制(有选区时只作用于选区)
        // 必须用 Ctrl 组合键:中文 IME 开启时裸字母键会被输入法组合输入吃掉
        //
        // 文字编辑与热键的两条放行通道(否则"刚写完字 Ctrl+C"会失效):
        // 1. 编辑器有内容且组词已结束时,Ctrl+C = 提交文字并复制——打完字直接复制;
        // 2. 空编辑器(写完字点画布提交后,文字工具会立刻自动重开一个)不能吞热键,
        //    出现 Ctrl 组合键或复制事件就先丢弃它;空编辑器提交本来就是空操作。
        let ghost_edit = self
            .text_edit
            .as_ref()
            .is_some_and(|te| te.buf.is_empty() && te.preedit.is_none());
        if editing && !ghost_edit {
            let editing_copy = ctx.input(|i| {
                i.events.iter().any(|e| matches!(e, egui::Event::Copy))
                    && self
                        .text_edit
                        .as_ref()
                        .is_some_and(|te| !te.buf.is_empty() && te.preedit.is_none())
            });
            if editing_copy {
                self.commit_text_edit();
                self.do_copy(ctx);
            }
        }
        if !editing || ghost_edit {
            let mut save_now = false;
            let mut copy_now = false;
            let mut undo_now = false;
            let mut redo_now = false;
            let mut clean_now = false;
            ctx.input(|i| {
                if std::env::var("POINTTOFIX_KEY_LOG").is_ok() {
                    let keys: Vec<_> = i
                        .events
                        .iter()
                        .filter_map(|e| match e {
                            egui::Event::Key {
                                key,
                                pressed: true,
                                modifiers,
                                ..
                            } => Some((*key, modifiers.ctrl, modifiers.command)),
                            egui::Event::Copy => Some((Key::C, true, true)),
                            _ => None,
                        })
                        .collect();
                    if !keys.is_empty() {
                        eprintln!("[key] {keys:?}");
                    }
                }
                // Ctrl+C / Ctrl+X 会被 egui-winit 转成 Copy/Cut 事件,不再有 Key::C;
                // 所以复制快捷键必须同时看 Event::Copy(非空编辑器在上方已单独放行)
                let copy_event = i
                    .events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Copy));
                if copy_event {
                    copy_now = true;
                }
                // 幽灵空编辑器:出现 Ctrl 组合键或复制事件就先丢弃,再照常执行热键
                if ghost_edit {
                    let ctrl_key = i.events.iter().any(|e| {
                        matches!(e, egui::Event::Key { pressed: true, modifiers, .. } if modifiers.ctrl)
                    });
                    if copy_event || ctrl_key {
                        self.text_edit = None;
                    }
                }
                if !i.modifiers.ctrl {
                    return;
                }
                if i.key_pressed(Key::R) {
                    self.region_armed = !self.region_armed;
                    self.region_sel = None;
                    self.clear_ocr();
                }
                if i.key_pressed(Key::M) {
                    self.magnifier = !self.magnifier;
                }
                if i.key_pressed(Key::I) {
                    self.show_settings = !self.show_settings;
                }
                if i.key_pressed(Key::S) {
                    save_now = true;
                }
                if i.key_pressed(Key::C) {
                    copy_now = true;
                }
                if i.key_pressed(Key::Z) {
                    undo_now = true;
                }
                if i.key_pressed(Key::Y) {
                    redo_now = true;
                }
                if i.key_pressed(Key::D) {
                    clean_now = true;
                }
            });
            if save_now {
                self.do_save(ctx);
            }
            if copy_now {
                self.do_copy(ctx);
            }
            if undo_now {
                self.canvas.undo();
            }
            if redo_now {
                self.canvas.redo();
            }
            if clean_now {
                self.toggle_region_clean(ctx);
            }
        }

        if self.region_armed {
            self.region_input(ctx, over_ui, down, pos);
        } else {
            if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() && down {
                eprintln!(
                    "[input] down={down} over_ui={over_ui} editing={editing} pos={pos:?} drawing={} tool={:?}",
                    self.drawing, self.tool
                );
            }
            // 注意不再用 editing 挡点击:编辑中点击=提交(帧首已提交),文字工具
            // 点画布会接着打开新编辑;拖拽期间 current 为 None,不会误画。
            if !down || over_ui {
                if self.drawing {
                    self.drawing = false;
                    self.eraser_last = None;
                    self.canvas.commit();
                }
            } else if let Some(pos) = pos {
                if self.tool == Tool::Eraser {
                    // 橡皮擦:沿拖动路径擦除(自由笔切断,其它图形命中即删除)
                    if !self.drawing {
                        self.drawing = true;
                        self.eraser_last = Some(pos);
                        self.canvas.erase(pos, pos, self.eraser_radius());
                    } else {
                        let from = self.eraser_last.unwrap_or(pos);
                        self.canvas.erase(from, pos, self.eraser_radius());
                        self.eraser_last = Some(pos);
                    }
                } else if !self.drawing {
                    self.drawing = true;
                    self.begin_stroke(pos);
                } else if self.canvas.current.is_some() {
                    self.drag_stroke(pos, shift);
                }
            }
        }

        if self.magnifier && !self.shot_skip_chrome {
            self.magnifier_ui(ctx, over_ui, pos);
        }
        if !self.shot_skip_chrome {
            self.region_zoom_ui(ctx);
        }

        // 自检倒计时:到达 0 时调用 ⊠ 去背的同一入口(验证按钮处理路径,不依赖鼠标)
        if self.selftest_countdown > 0 {
            self.selftest_countdown -= 1;
            ctx.request_repaint();
            if self.selftest_countdown == 0 {
                self.toggle_region_clean(ctx);
            }
        }
        // 自检倒计时:自动存图
        if self.autosave_frames > 0 {
            self.autosave_frames -= 1;
            ctx.request_repaint();
            if self.autosave_frames == 0 {
                if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                    eprintln!("[autosave] firing, shapes={}", self.canvas.shapes.len());
                }
                self.start_shot(ShotJob::Save, ctx);
            }
        }
        // 自检倒计时:自动盖勾/叉章(屏幕中央,验证盖章显示与导出)
        if self.stamp_frames > 0 {
            self.stamp_frames -= 1;
            ctx.request_repaint();
            if self.stamp_frames == 0 {
                let ls = self.screen_logical(ctx);
                let c = Pos2::new(ls.x * 0.5, ls.y * 0.5);
                self.tool = Tool::CheckStamp;
                self.width = 4.0;
                self.begin_stroke(c);
                self.tool = Tool::CrossStamp;
                self.begin_stroke(c + egui::vec2(150.0, 0.0));
                self.tool = Tool::Time;
                self.begin_stroke(c + egui::vec2(-80.0, 110.0));
                // 签名章:没设置时用默认文本,保证自检一定能盖出来
                if self.signature.trim().is_empty() {
                    self.signature = "PointToFix".to_string();
                }
                self.tool = Tool::Signature;
                self.begin_stroke(c + egui::vec2(-80.0, -120.0));
                // 手绘签名章:无模板时注入一条折线模板,自检无人值守也能盖出
                if self.hand_signature.is_none() {
                    self.hand_signature = Some(vec![vec![
                        Pos2::new(0.05, 0.85),
                        Pos2::new(0.2, 0.1),
                        Pos2::new(0.35, 0.7),
                        Pos2::new(0.5, 0.05),
                        Pos2::new(0.65, 0.8),
                        Pos2::new(0.95, 0.15),
                    ]]);
                }
                self.tool = Tool::HandSignature;
                self.begin_stroke(c + egui::vec2(-80.0, -240.0));
                if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                    eprintln!("[stamp] placed, shapes={}", self.canvas.shapes.len());
                }
            }
        }
        // 自检倒计时:自动用文字工具打开编辑(与真实点击同一入口 begin_stroke)
        if self.texttest_frames > 0 {
            self.texttest_frames -= 1;
            ctx.request_repaint();
            if self.texttest_frames == 0 {
                let ls = self.screen_logical(ctx);
                self.tool = Tool::Text;
                self.begin_stroke(Pos2::new(ls.x * 0.3, ls.y * 0.3));
                if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                    eprintln!("[texttest] editor opened, editing={}", self.text_edit.is_some());
                }
            }
        }
        // 自检倒计时:自动打开画廊
        if self.gallerytest_frames > 0 {
            self.gallerytest_frames -= 1;
            ctx.request_repaint();
            if self.gallerytest_frames == 0 {
                self.show_gallery = true;
                if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                    eprintln!("[gallerytest] opened, items={}", self.gallery.items_len());
                }
            }
        }
        // 自检倒计时:自动复制
        if self.autocopy_frames > 0 {
            self.autocopy_frames -= 1;
            ctx.request_repaint();
            if self.autocopy_frames == 0 {
                self.start_shot(ShotJob::Copy, ctx);
            }
        }
    }

    fn begin_stroke(&mut self, pos: Pos2) {
        let spec = Spec { color: self.effective_color(), width: self.width };
        self.canvas.current = match self.tool {
            Tool::Pen => Some(freehand(spec, pos)),
            Tool::Eraser => None, // 橡皮不走图形管线
            Tool::Line => Some(Ink::Line { a: pos, b: pos, spec }),
            Tool::Arrow => Some(Ink::Arrow { a: pos, b: pos, spec, double: false }),
            Tool::DoubleArrow => Some(Ink::Arrow { a: pos, b: pos, spec, double: true }),
            Tool::Rect => Some(Ink::Rect { a: pos, b: pos, spec, filled: false }),
            Tool::RectFilled => Some(Ink::Rect { a: pos, b: pos, spec, filled: true }),
            Tool::Ellipse => Some(Ink::Ellipse { a: pos, b: pos, spec, filled: false }),
            Tool::EllipseFilled => Some(Ink::Ellipse { a: pos, b: pos, spec, filled: true }),
            Tool::Text => {
                self.text_edit = Some(TextEditor { pos, buf: String::new(), preedit: None });
                None
            }
            Tool::CheckStamp => {
                // 绿勾盖章:大小跟随笔宽档位
                let size = (self.width * 9.0).clamp(24.0, 140.0);
                self.canvas.push_instant(Ink::Stamp {
                    pos,
                    size,
                    color: Color32::from_rgb(34, 197, 94),
                    check: true,
                });
                None
            }
            Tool::CrossStamp => {
                // 红叉盖章:大小跟随笔宽档位
                let size = (self.width * 9.0).clamp(24.0, 140.0);
                self.canvas.push_instant(Ink::Stamp {
                    pos,
                    size,
                    color: Color32::from_rgb(220, 38, 38),
                    check: false,
                });
                None
            }
            Tool::Time => {
                // 时间章:点击那刻的日期+整点,字号跟随笔宽档位
                let size = (self.width * 4.5).clamp(15.0, 44.0);
                self.canvas.push_instant(Ink::Seal {
                    pos,
                    size,
                    color: Color32::from_rgb(220, 38, 38),
                    text: local_time_stamp_text(self.lang),
                });
                None
            }
            Tool::Signature => {
                // 签名章:文字来自设置;没填就提示,不盖空白章
                let text = self.signature.trim().to_string();
                if text.is_empty() {
                    let tr = self.lang.strings();
                    self.set_toast(Err(tr.signature_empty_tip.to_string()));
                    None
                } else {
                    let size = (self.width * 4.5).clamp(15.0, 44.0);
                    self.canvas.push_instant(Ink::Seal {
                        pos,
                        size,
                        color: Color32::from_rgb(220, 38, 38),
                        text,
                    });
                    None
                }
            }
            Tool::HandSignature => {
                // 手绘签名章:矢量笔画模板;没有模板时直接打开编辑器引导绘制
                match self.hand_signature.clone() {
                    Some(strokes) => {
                        let size = (self.width * 9.0).clamp(28.0, 160.0);
                        self.canvas.push_instant(Ink::Signature {
                            pos: pos - egui::vec2(size / 2.0, size / 2.0),
                            size,
                            color: self.effective_color(),
                            strokes,
                        });
                    }
                    None => {
                        let tr = self.lang.strings();
                        self.set_toast(Err(tr.sig_missing.to_string()));
                        self.sig_editor = Some(SigEditor { strokes: Vec::new(), drawing: false });
                    }
                }
                None
            }
        };
    }

    fn effective_color(&self) -> Color32 {
        // 右列(透明色)= 马克笔效果,对所有绘图工具生效
        if self.opaque {
            self.color
        } else {
            with_alpha(self.color, 110)
        }
    }

    fn eraser_radius(&self) -> f32 {
        (self.width * 4.0).max(12.0)
    }

    fn drag_stroke(&mut self, pos: Pos2, shift: bool) {
        match &mut self.canvas.current {
            Some(Ink::Freehand { pts, .. }) => {
                if pts.last() != Some(&pos) {
                    pts.push(pos);
                }
            }
            Some(Ink::Line { a, b, .. } | Ink::Arrow { a, b, .. }) => {
                *b = snap_45(*a, pos, shift);
            }
            Some(Ink::Rect { a, b, .. } | Ink::Ellipse { a, b, .. }) => {
                *b = square_constrain(*a, pos, shift);
            }
            _ => {}
        }
    }

    // ---------- 框选截图 ----------

    fn region_input(&mut self, ctx: &Context, over_ui: bool, down: bool, pos: Option<Pos2>) {
        if over_ui {
            return; // 指针在工具条上,不打断当前选区
        }
        if down {
            if let Some(p) = pos {
                self.region_sel = Some(match self.region_sel.take() {
                    Some(mut s) => {
                        s.cur = p;
                        s
                    }
                    None => RegionSel { start: p, cur: p },
                });
            }
            } else if let Some(sel) = self.region_sel.take() {
                // 松开:只保留选区,不立即保存;之后「存图/复制」只作用于选区
                self.region_armed = false;
                let r = Rect::from_two_pos(sel.start, sel.cur);
                if r.width() >= 4.0 && r.height() >= 4.0 {
                    self.region_sel = Some(RegionSel { start: r.min, cur: r.max });
                    self.region_zoom = 1.0;
                    self.zoom_base = None;
                    self.region_clean = None;
                    self.bg_pending = None;
                    self.bg_pending_sel = None;
                    self.bg_pending_since = None;
                    self.debak_started = None;
                    self.debak_frames = 0;
                    save_region_state(self.region_sel, ctx.pixels_per_point());
                    self.toast = Some((
                        self.lang.strings().region_selected.to_string(),
                        Instant::now(),
                    ));
                }
            }
    }

    /// 当前选区换算成**窗口内**物理像素矩形(无选区返回 None)。
    /// 覆盖层铺满虚拟桌面,所以窗口内坐标 + 虚拟桌面原点 = 桌面物理坐标。
    fn target_region(&self, ctx: &Context) -> Option<Rect> {
        let sel = self.region_sel?;
        let ppp = ctx.pixels_per_point();
        let r = Rect::from_two_pos(sel.start, sel.cur);
        let (_, _, vw, vh) = self.screen;
        let x = (r.min.x * ppp).floor().max(0.0) as i32;
        let y = (r.min.y * ppp).floor().max(0.0) as i32;
        let w = ((r.width() * ppp).ceil() as i32).clamp(1, (vw - x).max(1));
        let h = ((r.height() * ppp).ceil() as i32).clamp(1, (vh - y).max(1));
        Some(Rect::from_min_size(
            Pos2::new(x as f32, y as f32),
            Vec2::new(w as f32, h as f32),
        ))
    }

    /// 窗口内物理像素矩形 → 虚拟桌面物理像素坐标(截屏用)
    fn to_desktop_px(&self, r: Rect) -> (i32, i32, i32, i32) {
        let (vx, vy, _, _) = self.screen;
        (
            r.left() as i32 + vx,
            r.top() as i32 + vy,
            r.width() as i32,
            r.height() as i32,
        )
    }

    // ---------- 放大镜 ----------

    fn magnifier_ui(&mut self, ctx: &Context, over_ui: bool, pos: Option<Pos2>) {
        ctx.request_repaint_after(Duration::from_millis(50));
        let Some(pos) = pos else { return };
        if over_ui {
            return; // 在工具条上时不显示,避免遮挡操作
        }

        // 滚轮调倍率
        let scroll = ctx.input(|i| i.smooth_scroll_delta().y);
        if scroll != 0.0 {
            self.zoom = (self.zoom + if scroll > 0.0 { 0.25 } else { -0.25 }).clamp(1.5, 6.0);
        }

        let ppp = ctx.pixels_per_point();
        let (vx, vy, vw, vh) = self.screen;
        let sample_w = ((140.0 * ppp).round() as i32).clamp(1, vw);
        let sample_h = ((105.0 * ppp).round() as i32).clamp(1, vh);
        // 指针是窗口内逻辑坐标 → 虚拟桌面物理坐标
        let cx = vx + (pos.x * ppp) as i32;
        let cy = vy + (pos.y * ppp) as i32;
        let sx = (cx - sample_w / 2).clamp(vx, (vx + vw - sample_w).max(vx));
        let sy = (cy - sample_h / 2).clamp(vy, (vy + vh - sample_h).max(vy));
        let Ok(shot) = capture::capture_region_px(sx, sy, sample_w, sample_h, self.lang) else {
            return;
        };
        let img = ColorImage::from_rgba_unmultiplied(
            [sample_w as usize, sample_h as usize],
            &shot.rgba,
        );
        let handle = match &mut self.mag_tex {
            Some(t) => {
                t.set(img, TextureOptions::NEAREST);
                t.clone()
            }
            None => {
                let t = ctx.load_texture("magnifier", img, TextureOptions::NEAREST);
                self.mag_tex = Some(t.clone());
                t
            }
        };

        let size = Vec2::new(140.0 * self.zoom, 105.0 * self.zoom);
        let screen = self.screen_logical(ctx);
        let (lw, lh) = (screen.x, screen.y);
        let mut min = pos + egui::vec2(90.0, 90.0);
        if min.x + size.x > lw - 4.0 {
            min.x = pos.x - 90.0 - size.x;
        }
        if min.y + size.y > lh - 4.0 {
            min.y = pos.y - 90.0 - size.y;
        }
        let rect = Rect::from_min_size(min, size);

        let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::unique("magnifier")));
        painter.image(
            handle.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        painter.rect_stroke(rect, 0.0, Stroke::new(2.0, Color32::WHITE), egui::epaint::StrokeKind::Inside);
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, Color32::BLACK), egui::epaint::StrokeKind::Outside);
        painter.text(
            rect.left_bottom() + egui::vec2(0.0, 16.0),
            Align2::LEFT_CENTER,
            format!("×{:.1}", self.zoom),
            FontId::proportional(13.0),
            Color32::WHITE,
        );
    }

    // ---------- 设置(语言 / 存图格式与清晰度 / 关于) ----------

    /// 设置面板内容:语言 / 存图格式与清晰度 / 去背 / OCR / 模型下载 / 签名章 / 关于。
    /// 标注态的 egui::Window 与待机态的独立视口两条路共用;
    /// 返回(关闭请求, 语言已变, 调试开关已变)。
    fn settings_panel(&mut self, ui: &mut egui::Ui) -> (bool, bool, bool) {
        let tr = self.lang.strings();
        let mut close = false;
        let mut lang_changed = false;
        let mut debug_changed = false;
        // 语言:选中后立即生效并持久化
        ui.horizontal(|ui| {
            ui.label(tr.language_label);
            egui::ComboBox::from_id_salt("settings_lang")
                .selected_text(self.lang.native_name())
                .show_ui(ui, |ui| {
                    for lang in Lang::ALL {
                        if ui
                            .selectable_value(&mut self.lang, lang, lang.native_name())
                            .changed()
                        {
                            lang_changed = true;
                        }
                    }
                });
        });
        ui.separator();
        // 存图格式与清晰度:改动即持久化(下次启动沿用)
        ui.label(egui::RichText::new(tr.shot_heading).strong());
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(tr.format_label);
            egui::ComboBox::from_id_salt("settings_format")
                .selected_text(match self.shot.format {
                    ShotFormat::Webp => tr.format_webp,
                    ShotFormat::Png => tr.format_png,
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.shot.format, ShotFormat::Webp, tr.format_webp);
                    ui.selectable_value(&mut self.shot.format, ShotFormat::Png, tr.format_png);
                });
        });
        // 清晰度只对 WebP 有损编码有意义;PNG 与 WebP 无损都是画质不变的压缩
        let webp = self.shot.format == ShotFormat::Webp;
        let quality_enabled = webp && !self.shot.lossless;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(quality_enabled, |ui| {
                ui.label(tr.quality_label);
                ui.add(egui::Slider::new(&mut self.shot.quality, 1..=100));
            });
            ui.add_enabled_ui(webp, |ui| {
                ui.checkbox(&mut self.shot.lossless, tr.lossless_checkbox);
            });
        });
        ui.label(egui::RichText::new(tr.quality_tip).weak());
        ui.separator();
        // 选区去背:键控 / ISNet ONNX 模型 / 自动回退
        ui.label(egui::RichText::new(tr.bg_heading).strong());
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(tr.bg_method_label);
            egui::ComboBox::from_id_salt("settings_bg_method")
                .selected_text(match self.bg_method {
                    BgMethod::Auto => tr.bg_method_auto,
                    BgMethod::Keying => tr.bg_method_keying,
                    BgMethod::Isnet => tr.bg_method_isnet,
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.bg_method,
                        BgMethod::Auto,
                        tr.bg_method_auto,
                    );
                    ui.selectable_value(
                        &mut self.bg_method,
                        BgMethod::Keying,
                        tr.bg_method_keying,
                    );
                    ui.selectable_value(
                        &mut self.bg_method,
                        BgMethod::Isnet,
                        tr.bg_method_isnet,
                    );
                });
        });
        // 推理全部在进程内完成:去背 ISNet、OCR PP-OCRv5,随程序退出释放
        match isnet::find_model() {
            Some(path) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("isnet.onnx");
                ui.label(
                    egui::RichText::new(i18n::fill(tr.bg_model_found, &[name]))
                        .weak(),
                )
                .on_hover_text(path.display().to_string());
            }
            None => {
                ui.label(egui::RichText::new(tr.bg_model_missing).color(RED));
            }
        }
        match isnet::find_dll() {
            Some(_) => {
                ui.label(egui::RichText::new(tr.bg_runtime_found).weak());
            }
            None => {
                ui.label(egui::RichText::new(tr.bg_runtime_missing).color(RED));
            }
        }
        ui.label(egui::RichText::new(tr.bg_model_tip).weak());
        let mut dark = self.dark_light;
        if ui.checkbox(&mut dark, tr.bg_dark_light_checkbox).changed() {
            self.dark_light = dark;
        }
        ui.separator();
        // OCR 文字识别:模型状态(识别由工具条按钮手动触发,只认标注内容)
        ui.label(egui::RichText::new(tr.ocr_heading).strong());
        ui.add_space(2.0);
        match ocr::find_det() {
            Some(p) => ui.label(egui::RichText::new(i18n::fill(
                tr.ocr_det_found,
                &[p.file_name().and_then(|n| n.to_str()).unwrap_or("det.onnx")],
            ))
            .weak()),
            None => ui.label(egui::RichText::new(tr.ocr_det_missing).color(RED)),
        };
        match ocr::find_rec() {
            Some(p) => ui.label(egui::RichText::new(i18n::fill(
                tr.ocr_rec_found,
                &[p.file_name().and_then(|n| n.to_str()).unwrap_or("rec.onnx")],
            ))
            .weak()),
            None => ui.label(egui::RichText::new(tr.ocr_rec_missing).color(RED)),
        };
        match ocr::find_dict() {
            Some(p) => ui.label(egui::RichText::new(i18n::fill(
                tr.ocr_dict_found,
                &[p.file_name().and_then(|n| n.to_str()).unwrap_or("dict.txt")],
            ))
            .weak()),
            None => ui.label(egui::RichText::new(tr.ocr_dict_missing).color(RED)),
        };
        // OCR 与去背共用同一个 onnxruntime.dll:缺失时这里也要亮红灯,
        // 否则用户只会在框选后收到一句报错 toast,不知道缺的是什么
        match isnet::find_dll() {
            Some(_) => ui.label(egui::RichText::new(tr.bg_runtime_found).weak()),
            None => ui.label(egui::RichText::new(tr.bg_runtime_missing).color(RED)),
        };
        ui.separator();
        // 模型下载:魔搭(默认,国内直连)/ HuggingFace;完成自动被发现
        ui.label(egui::RichText::new(tr.dl_heading).strong());
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(tr.dl_source_label);
            egui::ComboBox::from_id_salt("settings_dl_source")
                .selected_text(match self.dl_source {
                    Source::ModelScope => tr.dl_source_ms,
                    Source::HuggingFace => tr.dl_source_hf,
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.dl_source, Source::ModelScope, tr.dl_source_ms);
                    ui.selectable_value(&mut self.dl_source, Source::HuggingFace, tr.dl_source_hf);
                });
        });
        let snap = download::snapshot();
        for (kind, name) in [
            (ModelKind::IsnetFp16, tr.dl_name_isnet),
            (ModelKind::IsnetFp32, tr.dl_name_isnet32),
            (ModelKind::OcrDet, tr.dl_name_ocr_det),
            (ModelKind::OcrRec, tr.dl_name_ocr_rec),
            (ModelKind::OcrDict, tr.dl_name_ocr_dict),
        ] {
            let prog = snap
                .iter()
                .find(|(k, _)| *k == kind)
                .map(|(_, p)| p.clone());
            // 该文件已在搜索路径里就绪:不显示下载按钮,只在行尾标注
            let ready = match kind {
                ModelKind::IsnetFp16 | ModelKind::IsnetFp32 => {
                    isnet::find_in_dirs(kind.file_name()).is_some()
                }
                ModelKind::OcrDet => ocr::find_det().is_some(),
                ModelKind::OcrRec => ocr::find_rec().is_some(),
                ModelKind::OcrDict => ocr::find_dict().is_some(),
            };
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(name).weak().small());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ready {
                        ui.label(egui::RichText::new(tr.dl_ready).weak().small());
                    } else {
                        let busy = matches!(
                            prog.as_ref().map(|p| p.phase),
                            Some(download::Phase::Queued | download::Phase::Connecting | download::Phase::Downloading)
                        );
                        if busy {
                            if ui.small_button(tr.dl_cancel).clicked() {
                                download::cancel(kind);
                            }
                        } else if ui.small_button(tr.dl_download).clicked() {
                            self.dl_seen.retain(|k| *k != kind);
                            download::start(kind, self.dl_source);
                        }
                    }
                });
            });
            if let Some(p) = prog {
                match p.phase {
                    download::Phase::Downloading => {
                        let frac = if p.total > 0 {
                            p.received as f32 / p.total as f32
                        } else {
                            0.0
                        };
                        let label = format!(
                            "{:.1} / {:.1} MB",
                            p.received as f64 / 1e6,
                            p.total as f64 / 1e6
                        );
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .show_percentage()
                                .text(label),
                        );
                    }
                    download::Phase::Connecting | download::Phase::Queued => {
                        ui.label(egui::RichText::new(tr.dl_connecting).weak().small());
                    }
                    download::Phase::Done => {
                        ui.label(egui::RichText::new(i18n::fill(tr.dl_done, &[kind.file_name()])).small());
                    }
                    download::Phase::Failed => {
                        ui.label(egui::RichText::new(i18n::fill(
                            tr.dl_failed,
                            &[p.error.as_deref().unwrap_or("?")],
                        ))
                        .small()
                        .color(RED));
                    }
                    download::Phase::Cancelled => {
                        ui.label(egui::RichText::new(tr.dl_cancelled).weak().small());
                    }
                }
            }
        }
        ui.label(egui::RichText::new(tr.dl_dll_tip).weak().small());
        ui.separator();
        // 签名章:改动即持久化(下次启动沿用)
        ui.label(egui::RichText::new(tr.signature_heading).strong());
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(tr.signature_label);
            let resp = ui.add_sized(
                [360.0, 24.0],
                egui::TextEdit::singleline(&mut self.signature),
            );
            if resp.changed() {
                self.signature = self.signature.replace('\n', " ");
                self.save_state();
            }
        });
        ui.label(
            egui::RichText::new(tr.tool_signature).weak(),
        );
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            if ui.button(tr.sig_draw_btn).clicked() {
                self.sig_editor = Some(SigEditor { strokes: Vec::new(), drawing: false });
            }
            if self.hand_signature.is_some() {
                ui.label(egui::RichText::new(tr.tool_hand_signature).weak());
            }
        });
        ui.add_space(4.0);
        let mut dbg = self.debug_shot;
        if ui.checkbox(&mut dbg, tr.debug_checkbox).changed() {
            self.debug_shot = dbg;
            debug_changed = true;
        }
        ui.separator();
        ui.label(egui::RichText::new(tr.about_heading).strong());
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(format!("PointToFix v{VERSION}"))
                .strong()
                .size(18.0),
        );
        ui.label(tr.app_desc);
        ui.add_space(4.0);
        // 应用内升级:检查更新按钮 + 状态/进度(照模型下载行的样式)
        ui.horizontal(|ui| {
            let state = self.upd.clone();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match state {
                    UiState::Checking => {
                        ui.spinner();
                        ui.label(egui::RichText::new(tr.upd_checking).weak().small());
                    }
                    UiState::Available(info) => {
                        let version = info.version.clone();
                        let p = update::snapshot();
                        match p.phase {
                            download::Phase::Downloading
                            | download::Phase::Connecting => {
                                if ui.small_button(tr.dl_cancel).clicked() {
                                    update::cancel_download();
                                }
                                let frac = if p.total > 0 {
                                    p.received as f32 / p.total as f32
                                } else {
                                    0.0
                                };
                                let label = format!(
                                    "{:.1} / {:.1} MB",
                                    p.received as f64 / 1e6,
                                    p.total as f64 / 1e6
                                );
                                ui.add(
                                    egui::ProgressBar::new(frac)
                                        .desired_width(150.0)
                                        .show_percentage()
                                        .text(label),
                                );
                            }
                            _ => {
                                // 一键升级:下载完自动替换重启(还在标注中就等回到待机)
                                let tip = tr.upd_apply_tip;
                                if ui
                                    .small_button(tr.upd_download_btn)
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    self.start_upgrade();
                                }
                                ui.label(egui::RichText::new(i18n::fill(
                                    tr.upd_new_found,
                                    &[&version],
                                ))
                                .strong());
                            }
                        }
                    }
                    UiState::Ready(info) => {
                        // 升级包已下载好。待机下 poll_update 会自动替换重启,这个按钮是给
                        // 还在标注中、不想等回到待机的人准备的(点了当前标注就不在了)
                        let version = info.version;
                        if ui
                            .small_button(tr.upd_apply_btn)
                            .on_hover_text(tr.upd_ready)
                            .clicked()
                        {
                            self.restart_now(ui.ctx());
                        }
                        ui.label(
                            egui::RichText::new(i18n::fill(tr.upd_new_found, &[&version])).strong(),
                        );
                    }
                    state_rest => {
                        // Idle / UpToDate / Failed:按钮 + 附加状态文本
                        if ui.small_button(tr.upd_check_btn).clicked() {
                            self.upd_auto = false;
                            self.upd = UiState::Checking;
                            update::start_check();
                        }
                        match state_rest {
                            UiState::UpToDate => {
                                ui.label(
                                    egui::RichText::new(tr.upd_uptodate).weak().small(),
                                );
                            }
                            UiState::Failed(msg) => {
                                ui.label(
                                    egui::RichText::new(msg).small().color(RED),
                                );
                            }
                            _ => {}
                        }
                    }
                }
            });
        });
        ui.label(egui::RichText::new(tr.shortcuts).weak());
        ui.add_space(2.0);
        ui.label(egui::RichText::new(tr.tips).weak());
        ui.add_space(6.0);
        if ui
            .add_sized([ui.available_width(), 26.0], egui::Button::new(tr.close))
            .clicked()
        {
            close = true;
        }
        (close, lang_changed, debug_changed)
    }

    /// 标注模式:设置面板是全屏覆盖视口里的 egui::Window 浮窗。
    fn settings_ui(&mut self, ctx: &Context) {
        if !self.show_settings {
            return;
        }
        let tr = self.lang.strings();
        let screen = self.screen_logical(ctx);
        let (lw, lh) = (screen.x, screen.y);
        let mut open = true;
        // 窗口关闭后再比对,判断存图/去背设置是否需要落盘
        let shot_before = self.shot;
        let bg_before = self.bg_method;
        let dark_before = self.dark_light;
        let mut panel = (false, false, false);
        egui::Window::new(tr.settings_title)
            // 标题随语言变化,固定 Id 让窗口位置/状态不因切语言重置
            .id(Id::unique("settings"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            // 模型下载区加进来后内容变长:小屏幕上允许滚动
            .vscroll(true)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(Pos2::new(lw / 2.0, lh / 2.0))
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.set_min_width(500.0);
                ui.set_max_width(500.0);
                panel = self.settings_panel(ui);
            });
        let (close, lang_changed, debug_changed) = panel;
        if close || !open {
            self.show_settings = false;
        }
        self.settings_persist(lang_changed, debug_changed, shot_before, bg_before, dark_before);
    }

    /// 待机模式开设置:主视口只有 132×146,egui::Window 会被裁得只剩一角——
    /// 照画廊的做法开独立原生视口:所在显示器居中、置顶、无边框自绘标题栏。
    fn settings_viewport_ui(&mut self, ctx: &Context) {
        if !self.show_settings {
            return;
        }
        let tr = self.lang.strings();
        let (mx, my, mw, mh) = self.gallery_host_monitor(ctx);
        let ppp = ctx.pixels_per_point();
        let sw = 540.0_f32.min(mw as f32 / ppp);
        let sh = 680.0_f32.min(mh as f32 / ppp);
        let pos = Pos2::new(
            mx as f32 / ppp + (mw as f32 / ppp - sw) / 2.0,
            my as f32 / ppp + (mh as f32 / ppp - sh) / 2.0,
        );
        // 窗口关闭后再比对,判断存图/去背设置是否需要落盘
        let shot_before = self.shot;
        let bg_before = self.bg_method;
        let dark_before = self.dark_light;
        let mut panel = (false, false, false);
        let mut title_close = false;
        ctx.show_viewport_immediate(
            egui::ViewportId(egui::Id::unique("settings-standby")),
            egui::ViewportBuilder::default()
                .with_title(tr.settings_title)
                .with_decorations(false)
                .with_window_level(egui::WindowLevel::AlwaysOnTop)
                .with_position(pos)
                .with_inner_size(Vec2::new(sw, sh)),
            |ui, _class| {
                // 自绘标题栏:标题 + 右上角 ×(视口无边框)
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tr.settings_title).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").clicked() {
                            title_close = true;
                        }
                    });
                });
                ui.separator();
                // 模型下载区加进来后内容变长:视口高度不够时允许滚动
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_min_width(sw - 32.0);
                    ui.set_max_width(sw - 32.0);
                    panel = self.settings_panel(ui);
                });
            },
        );
        let (close, lang_changed, debug_changed) = panel;
        if close || title_close {
            self.show_settings = false;
        }
        self.settings_persist(lang_changed, debug_changed, shot_before, bg_before, dark_before);
    }

    /// 设置项有改动就落盘:语言/调试开关直接比,存图格式/去背方法/明暗比快照。
    fn settings_persist(
        &mut self,
        lang_changed: bool,
        debug_changed: bool,
        shot_before: ShotSettings,
        bg_before: BgMethod,
        dark_before: bool,
    ) {
        // 切了语言:托盘悬停提示里的「有新版本」提醒跟着换语言
        if lang_changed {
            self.sync_tray_tooltip();
        }
        if lang_changed
            || debug_changed
            || self.shot != shot_before
            || self.bg_method != bg_before
            || self.dark_light != dark_before
        {
            self.save_state();
        }
    }

    // ---------- 工具条 ----------

    fn toolbar_ui(&mut self, ctx: &Context) {
        let tr = self.lang.strings();
        // 覆盖层就是当前显示器,所以这里的逻辑尺寸既是窗口范围也是这块屏的范围
        let screen = self.screen_logical(ctx);
        let (lw, lh) = (screen.x, screen.y);
        // 屏幕太矮装不下整条工具条时等比缩小(尺寸随屏幕自适应,永远不跨屏)
        let scale = std::env::var("POINTTOFIX_BAR_SCALE")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or_else(|| ((lh - 10.0) / self.bar_unit_h.max(1.0)).clamp(0.4, 1.0));
        self.bar_scale = scale;
        let bar_w = BAR_WIDTH * scale;
        let bar_h = self.bar_unit_h * scale;
        let mut pos = self
            .bar_pos
            .unwrap_or_else(|| Pos2::new((lw - bar_w - 6.0).max(6.0), 6.0));
        // 位置整体限制在这块屏内(窗口不会跨屏,所以夹到窗口范围即可)
        pos.x = pos.x.clamp(4.0, (lw - bar_w - 4.0).max(4.0));
        pos.y = pos.y.clamp(4.0, (lh - bar_h - 4.0).max(4.0));
        let mut moved = false;
        let geom_log = std::env::var("POINTTOFIX_GEOM_LOG").is_ok();
        let win = egui::Window::new("toolbar")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .fixed_pos(pos)
            .frame(
                Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(
                        TOOLBAR_BG.0, TOOLBAR_BG.1, TOOLBAR_BG.2, TOOLBAR_BG.3,
                    ))
                    .corner_radius(egui::epaint::CornerRadius::same((6.0 * scale).round() as u8))
                    .inner_margin(egui::Margin::same((5.0 * scale).round() as i8))
                    .stroke(Stroke::new(1.0, STROKE_GRAY)),
            )
            .show(ctx, |ui| {
                ui.set_min_width((BAR_WIDTH - 10.0) * scale);
                ui.set_max_width((BAR_WIDTH - 10.0) * scale);
                // 文字与行距跟着缩放,否则缩小时文字会撑破按钮
                let style = ui.style_mut();
                for font in style.text_styles.values_mut() {
                    font.size *= scale;
                }
                style.spacing.item_spacing.y = 4.0 * scale;

                // 顶部拖动条:按住可移动工具条
                let grip = ui.allocate_response(
                    egui::vec2(ui.available_width(), 10.0 * scale),
                    egui::Sense::drag(),
                );
                if grip.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::Grab);
                }
                if grip.dragged() {
                    let d = grip.drag_delta();
                    pos.x = (pos.x + d.x).clamp(4.0, (lw - bar_w - 4.0).max(4.0));
                    pos.y = (pos.y + d.y).clamp(4.0, (lh - bar_h - 4.0).max(4.0));
                    moved = true;
                }
                let gp = ui.painter();
                let center = grip.rect.center();
                for dx in [-8.0f32, 0.0, 8.0] {
                    gp.circle_filled(
                        center + egui::vec2(dx * scale, 0.0),
                        1.5 * scale,
                        Color32::from_rgb(150, 150, 155),
                    );
                }

                // 完成(原版 Fertig)
                if ui
                    .add_sized(
                        [ui.available_width(), 26.0 * scale],
                        egui::Button::new(egui::RichText::new(tr.done).color(DARK_TEXT))
                            .fill(Color32::WHITE)
                            .stroke(Stroke::new(1.0, STROKE_GRAY)),
                    )
                    .clicked()
                {
                    self.exit_active(ctx, "done-btn");
                }
                ui.add_space(2.0 * scale);

                // 笔宽:4 档圆点(原版样式)
                Self::icon_grid(ui, "row_width", scale, |ui| {
                    let sizes = [2.0f32, 4.0, 8.0, 12.0];
                    for (i, w) in sizes.iter().enumerate() {
                        let tip = i18n::fill(tr.pen_width_tip, &[&(*w as i32).to_string()]);
                        if self
                            .icon_btn(ui, Icon::Dot((i + 1) as u8), &tip, self.width == *w, false)
                            .clicked()
                        {
                            self.width = *w;
                        }
                        if i % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });

                ui.separator();

                // 双色卡:左列画笔色,右列荧光笔色,点击即切换工具(原版 5×2)
                egui::Grid::new("colors")
                    .num_columns(2)
                    .min_col_width(38.0 * scale)
                    .spacing([4.0 * scale, 4.0 * scale])
                    .show(ui, |ui| {
                        for i in 0..5 {
                            self.color_swatch(ui, PEN_COLORS[i], false);
                            self.color_swatch(ui, HL_COLORS[i], true);
                            ui.end_row();
                        }
                    });

                ui.separator();

                // 工具与功能(每行两个,对应原版排布)
                Self::icon_grid(ui, "tools", scale, |ui| {
                    self.tool_icon(ui, Icon::Pen, tr.tool_pen, Tool::Pen);
                    self.tool_icon(ui, Icon::Eraser, tr.tool_eraser, Tool::Eraser);
                    ui.end_row();
                    self.tool_icon(ui, Icon::Line, tr.tool_line, Tool::Line);
                    self.tool_icon(ui, Icon::Arrow, tr.tool_arrow, Tool::Arrow);
                    ui.end_row();
                    self.tool_icon(ui, Icon::Rect, tr.tool_rect, Tool::Rect);
                    self.tool_icon(ui, Icon::RectFilled, tr.tool_rect_filled, Tool::RectFilled);
                    ui.end_row();
                    self.tool_icon(ui, Icon::Ellipse, tr.tool_ellipse, Tool::Ellipse);
                    self.tool_icon(ui, Icon::EllipseFilled, tr.tool_ellipse_filled, Tool::EllipseFilled);
                    ui.end_row();
                    self.tool_icon(ui, Icon::DoubleArrow, tr.tool_double_arrow, Tool::DoubleArrow);
                    self.tool_icon(ui, Icon::Text, tr.tool_text, Tool::Text);
                    ui.end_row();
                    self.tool_icon(ui, Icon::CheckStamp, tr.tool_check_stamp, Tool::CheckStamp);
                    self.tool_icon(ui, Icon::CrossStamp, tr.tool_cross_stamp, Tool::CrossStamp);
                    ui.end_row();
                    self.tool_icon(ui, Icon::TimeStamp, tr.tool_time_stamp, Tool::Time);
                    self.tool_icon(ui, Icon::Signature, tr.tool_signature, Tool::Signature);
                    ui.end_row();
                    if self
                        .icon_btn(ui, Icon::Region, tr.tool_region, self.region_armed, false)
                        .clicked()
                    {
                        self.region_armed = !self.region_armed;
                        self.region_sel = None;
                    }
                    if self
                        .icon_btn(
                            ui,
                            Icon::Debak,
                            tr.tool_debak,
                            self.region_clean.is_some(),
                            false,
                        )
                        .clicked()
                    {
                        self.toggle_region_clean(ctx);
                    }
                    ui.end_row();
                    if self
                        .icon_btn(ui, Icon::ZoomIn, tr.tool_zoom_in, false, false)
                        .clicked()
                    {
                        self.region_zoom_step(true);
                    }
                    if self
                        .icon_btn(ui, Icon::ZoomOut, tr.tool_zoom_out, false, false)
                        .clicked()
                    {
                        self.region_zoom_step(false);
                    }
                    ui.end_row();
                    if self.icon_btn(ui, Icon::UndoArrow, tr.tool_undo, false, false).clicked() {
                        self.canvas.undo();
                    }
                    if self
                        .icon_btn(ui, Icon::ClearAll, tr.tool_clear_all, false, true)
                        .clicked()
                    {
                        self.canvas.clear();
                    }
                    ui.end_row();
                    // 画廊入口已移到待机首页,标注工具栏不再提供
                    if self
                        .icon_btn(ui, Icon::Ocr, tr.tool_ocr, self.show_ocr, false)
                        .clicked()
                    {
                        self.start_ocr_manual(ctx);
                    }
                    ui.end_row();
                    if self
                        .icon_btn(ui, Icon::Save, tr.tool_save, false, false)
                        .clicked()
                    {
                        self.do_save(ctx);
                    }
                    if self
                        .icon_btn(ui, Icon::Copy, tr.tool_copy, false, false)
                        .clicked()
                    {
                        self.do_copy(ctx);
                    }
                    ui.end_row();
                    self.tool_icon(ui, Icon::HandSignature, tr.tool_hand_signature, Tool::HandSignature);
                    if self
                        .icon_btn(ui, Icon::Settings, tr.tool_settings, self.show_settings, false)
                        .clicked()
                    {
                        self.show_settings = !self.show_settings;
                    }
                    ui.end_row();
                });
            });
        // 实测本帧工具条高度,换算回缩放 1.0 供下一帧决定缩放与位置(线性缩放假设)
        if let Some(win) = &win {
            let unit_h = win.response.rect.height() / self.bar_scale.max(0.01);
            if unit_h.is_finite() && unit_h > 1.0 {
                self.bar_unit_h = unit_h;
            }
        }
        if geom_log && (self.geom_log_frames <= 10 || self.geom_log_frames % 120 == 1) {
            if let Some(win) = &win {
                eprintln!(
                    "[toolbar] pos={:?} rect={:?} scale={:.2} unit_h={:.1} viewport={:?}",
                    pos,
                    win.response.rect,
                    self.bar_scale,
                    self.bar_unit_h,
                    ctx.input(|i| i.viewport_rect()),
                );
            }
        }
        if moved {
            self.bar_pos = Some(pos);
            self.save_state();
        }
    }

    fn icon_grid(ui: &mut egui::Ui, id: &str, scale: f32, add_row: impl FnOnce(&mut egui::Ui)) {
        egui::Grid::new(id)
            .num_columns(2)
            .min_col_width(38.0 * scale)
            .spacing([4.0 * scale, 4.0 * scale])
            .show(ui, |ui| add_row(ui));
    }

    fn icon_btn(
        &self,
        ui: &mut egui::Ui,
        icon: Icon,
        tip: &str,
        selected: bool,
        danger: bool,
    ) -> egui::Response {
        let s = self.bar_scale;
        let radius = egui::epaint::CornerRadius::same((4.0 * s).round().max(1.0) as u8);
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(38.0 * s, 28.0 * s), egui::Sense::click());
        let p = ui.painter();
        let bg = if selected {
            SELECT_FILL
        } else if resp.hovered() {
            HOVER_FILL
        } else {
            Color32::WHITE
        };
        p.rect_filled(rect, radius, bg);
        p.rect_stroke(rect, radius, Stroke::new(1.0, STROKE_GRAY), egui::epaint::StrokeKind::Inside);
        icons::draw(
            p,
            icon,
            rect.shrink(4.5 * s),
            if danger { RED } else { DARK_TEXT },
            bg,
        );
        resp.on_hover_text(tip)
    }

    fn tool_icon(&mut self, ui: &mut egui::Ui, icon: Icon, tip: &str, tool: Tool) {
        if self.icon_btn(ui, icon, tip, self.tool == tool, false).clicked() {
            self.tool = tool;
        }
    }

    fn color_swatch(&mut self, ui: &mut egui::Ui, color: Color32, transparent: bool) {
        let tr = self.lang.strings();
        let s = self.bar_scale;
        let radius = egui::epaint::CornerRadius::same((3.0 * s).round().max(1.0) as u8);
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(38.0 * s, 20.0 * s), egui::Sense::click());
        let p = ui.painter();
        p.rect_filled(rect.shrink(1.0 * s), radius, color);
        let is_current = if transparent {
            !self.opaque && self.color == color
        } else {
            self.opaque && self.color == color
        };
        if is_current {
            p.rect_stroke(
                rect,
                egui::epaint::CornerRadius::same(3),
                Stroke::new(2.0, STROKE_GRAY),
                egui::epaint::StrokeKind::Inside,
            );
        }
        if resp.clicked() {
            self.color = color;
            self.opaque = !transparent;
        }
        resp.on_hover_text(if transparent {
            tr.color_transparent_tip
        } else {
            tr.color_opaque_tip
        });
    }

    /// 选区去背开关(⊠ 按钮 / Ctrl+D):隐藏覆盖层等画面稳定后抓选区处理(图层隔离)
    fn toggle_region_clean(&mut self, ctx: &Context) {
        let tr = self.lang.strings();
        if self.region_sel.is_none() {
            self.set_toast(Err(tr.select_region_first.to_string()));
        } else if self.bg_pending.is_some() {
            // 后台还在处理:再点不重复提交
            self.set_toast(Ok(tr.debak_processing.to_string()));
        } else if self.region_clean.is_some() {
            self.region_clean = None;
            self.set_toast(Ok(tr.debak_restored.to_string()));
        } else {
            // 抓屏会连带覆盖层(选框线/标注)一起抓下来。窗口是透明置顶层,egui 画完到 DWM
            // 真正合成上屏有延迟(实测 1~4 帧),所以隐藏覆盖层后要等画面稳定再抓:
            // 至少再画 3 帧干净画面,并且经过 200ms,然后帧末抓屏。
            self.debak_started = Some(Instant::now());
            self.debak_frames = 2;
            ctx.request_repaint();
        }
    }

    /// 抓取(已隐藏标注的)选区画面,交给后台线程去背(ISNet 推理不能阻塞 UI)
    fn apply_debak_now(&mut self, ctx: &Context) -> Result<String, String> {
        let tr = self.lang.strings();
        let Some(r) = self.target_region(ctx) else {
            return Err(tr.select_region_first.to_string());
        };
        // 保险:内缩几像素,把选框内侧的白描边(+抗锯齿)排除在背景种子之外。
        // 正常等待后抓到的画面已无覆盖层,但 DWM 合成再慢时这层白边会主导边框直方图。
        let pad = (ctx.pixels_per_point().ceil() as i32 + 2).max(2);
        let (mut x, mut y) = (r.left() as i32, r.top() as i32);
        let (mut w, mut h) = (r.width() as i32, r.height() as i32);
        if w > pad * 3 && h > pad * 3 {
            x += pad;
            y += pad;
            w -= pad * 2;
            h -= pad * 2;
        }
        capture::flush_composition();
        let (vx, vy, _, _) = self.screen;
        let shot = capture::capture_region_px(vx + x, vy + y, w, h, self.lang)?;
        let Some(id) = bgremove::submit(shot, self.bg_method, self.dark_light) else {
            return Err("无法启动后台去背线程".to_string());
        };
        self.bg_pending = Some(id);
        self.bg_pending_sel = self.region_sel;
        self.bg_pending_since = Some(Instant::now());
        ctx.request_repaint();
        Ok(tr.debak_processing.to_string())
    }

    /// 轮询后台去背结果:成功后替换选区显示;失败/回退给出提示
    fn poll_bg_job(&mut self, ctx: &Context) {
        // 可能积压了过期任务(退出标注/换选区),一直取到当前任务为止
        let mut done = None;
        while let Some(result) = bgremove::poll() {
            if self.bg_pending == Some(result.id) {
                done = Some(result);
                break;
            }
        }
        if self.bg_pending.is_some() {
            // 还没完成(或刚丢弃过期结果):保持轮询,处理中提示也要走秒
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        let Some(done) = done else { return };
        self.bg_pending = None;
        self.bg_pending_since = None;
        let pending_sel = self.bg_pending_sel.take();
        let tr = self.lang.strings();
        let issue_text = bg_issue_text(tr, done.issue.as_ref());
        // 自动化排查用:POINTTOFIX_DEBACK_LOG=1 打印去背引擎/耗时/错误
        if std::env::var("POINTTOFIX_DEBACK_LOG").is_ok() {
            eprintln!(
                "[deback] id={} engine={:?} size={}x{} took={:.1}s issue={}",
                done.id,
                done.engine,
                done.width,
                done.height,
                done.elapsed.as_secs_f32(),
                issue_text
            );
        }
        match done.rgba {
            Some(rgba) => {
                // 等待期间选区被改掉/清掉:这份结果已经对不上当前画面,丢弃
                if pending_sel.is_some() && pending_sel == self.region_sel {
                    let img = ColorImage::from_rgba_unmultiplied(
                        [done.width as usize, done.height as usize],
                        &rgba,
                    );
                    match &mut self.region_clean {
                        Some(t) => t.set(img, TextureOptions::NEAREST),
                        None => {
                            self.region_clean = Some(ctx.load_texture(
                                "region_clean",
                                img,
                                TextureOptions::NEAREST,
                            ));
                        }
                    }
                    let msg = if done.engine == BgEngine::Keying
                        && done.issue.is_some()
                    {
                        i18n::fill(tr.debak_ai_fallback, &[&issue_text])
                    } else {
                        tr.debak_applied.to_string()
                    };
                    self.set_toast(Ok(msg));
                }
            }
            None => self.set_toast(Err(issue_text)),
        }
        ctx.request_repaint();
    }

    /// 选框区域缩放:×1 → ×2 → ×4 → ×8 → ×10
    fn region_zoom_step(&mut self, zoom_in: bool) {
        const STEPS: [f32; 5] = [1.0, 2.0, 4.0, 8.0, 10.0];
        if self.region_sel.is_none() {
            self.set_toast(Err(self.lang.strings().select_region_first_zoom.to_string()));
            return;
        }
        let cur = STEPS
            .iter()
            .position(|z| (*z - self.region_zoom).abs() < 0.01)
            .unwrap_or(0);
        let next = if zoom_in {
            (cur + 1).min(STEPS.len() - 1)
        } else {
            cur.saturating_sub(1)
        };
        let from_normal = self.region_zoom <= 1.0;
        self.region_zoom = STEPS[next];
        if self.region_zoom > 1.0 && from_normal {
            // 刚从 1× 进入放大:下一帧抓一张没有缩放层的干净底图(冻结画面,不产生镜中镜)
            self.zoom_dirty = true;
        }
        if self.region_zoom <= 1.0 {
            self.zoom_base = None;
            self.zoom_dirty = false;
        }
    }

    /// 把选框区域的内容按倍率放大显示在框内(冻结底图,中心锚定,裁剪到框)
    fn region_zoom_ui(&mut self, ctx: &Context) {
        let Some(sel) = self.region_sel else {
            self.zoom_base = None;
            return;
        };
        if self.region_zoom <= 1.0 {
            return;
        }
        let r = Rect::from_two_pos(sel.start, sel.cur);
        if self.zoom_dirty || self.zoom_base.is_none() {
            // 抓底图(此刻上一帧还没画缩放层,是干净画面)
            let Some(tr) = self.target_region(ctx) else { return };
            let (dx, dy, w, h) = self.to_desktop_px(tr);
            let Ok(shot) = capture::capture_region_px(dx, dy, w, h, self.lang) else {
                return;
            };
            // 用实际抓到的尺寸(边缘可能被裁),避免纹理长度与声明尺寸对不上
            let img = ColorImage::from_rgba_unmultiplied(
                [shot.width as usize, shot.height as usize],
                &shot.rgba,
            );
            match &mut self.zoom_base {
                Some(t) => t.set(img, TextureOptions::NEAREST),
                None => {
                    self.zoom_base =
                        Some(ctx.load_texture("region_zoom_base", img, TextureOptions::NEAREST));
                }
            }
            self.zoom_dirty = false;
        }
        let Some(tex) = &self.zoom_base else { return };

        // 内容层:裁剪到框内,中心锚定放大
        let clip = ctx.layer_painter(LayerId::new(Order::Middle, Id::unique("region_zoom")));
        let painter = clip.with_clip_rect(r);
        let big = Rect::from_center_size(r.center(), r.size() * self.region_zoom);
        painter.image(
            tex.id(),
            big,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        // 边框 + 倍率标签
        let frame = ctx.layer_painter(LayerId::new(Order::Middle, Id::unique("region_zoom_frame")));
        frame.rect_stroke(r, 0.0, Stroke::new(2.0, Color32::BLACK), egui::epaint::StrokeKind::Outside);
        frame.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::WHITE), egui::epaint::StrokeKind::Inside);
        frame.text(
            r.right_top() + egui::vec2(-2.0, -6.0),
            Align2::RIGHT_BOTTOM,
            format!("×{:.0}", self.region_zoom),
            FontId::proportional(14.0),
            Color32::WHITE,
        );
    }

    // ---------- 文字工具 ----------

    /// 文字编辑时收集本帧输入:普通字符、输入法组词/上屏、退格、回车。
    /// 不再使用弹窗 TextEdit:文字直接在画布上编辑,Escape/点击由外层统一处理。
    fn text_editor_input(&mut self, ctx: &Context) {
        if self.text_edit.is_none() {
            return;
        }
        let mut typed = String::new();
        let mut ime_commit: Option<String> = None;
        let mut ime_preedit: Option<String> = None;
        let mut ime_delete_before: usize = 0;
        let mut backspace = false;
        let mut enter = false;
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Text(t) => typed.push_str(t),
                    egui::Event::Ime(ev) => match ev {
                        egui::ImeEvent::Preedit { text, .. } => ime_preedit = Some(text.clone()),
                        egui::ImeEvent::Commit(s) => ime_commit = Some(s.clone()),
                        egui::ImeEvent::DeleteSurrounding { before_chars, .. } => {
                            ime_delete_before = *before_chars;
                        }
                        _ => {}
                    },
                    // 组词时这些键会被输入法转成 VK_PROCESSKEY,不会到这里
                    egui::Event::Key { key: Key::Backspace, pressed: true, .. } => backspace = true,
                    egui::Event::Key { key: Key::Enter, pressed: true, .. } => enter = true,
                    _ => {}
                }
            }
        });
        if let Some(te) = self.text_edit.as_mut() {
            if te.preedit.is_none() {
                for _ in 0..ime_delete_before.max(if backspace { 1 } else { 0 }) {
                    te.buf.pop();
                }
            }
            te.buf.push_str(&typed);
            if let Some(s) = &ime_commit {
                te.buf.push_str(s);
            }
            if let Some(p) = ime_preedit {
                // 空组词串 = 输入法取消了组词
                te.preedit = if p.is_empty() { None } else { Some(p) };
            }
            if ime_commit.is_some() {
                te.preedit = None;
            }
        }
        if enter {
            self.commit_text_edit();
        }
    }

    /// 提交正在编辑的文字并关闭编辑;空文本不落墨(与旧弹窗行为一致)。
    /// 走 push_instant:文字可撤销,且不会残留 redo 栈。
    fn commit_text_edit(&mut self) {
        let Some(te) = self.text_edit.take() else { return };
        if te.buf.trim().is_empty() {
            return;
        }
        let size = (self.width * 5.0).clamp(18.0, 72.0);
        self.canvas.push_instant(Ink::Text {
            pos: te.pos,
            text: te.buf,
            size,
            color: self.effective_color(),
        });
    }

    /// 画布直接输入的实时预览:已输入文本 + 输入法组词(带下划线)+ 闪烁光标,
    /// 同时把 IME 候选窗定位到光标处(等价于旧 TextEdit 的 output.ime)。
    fn draw_live_text(&mut self, ctx: &Context, canvas_painter: &egui::Painter) {
        let Some(te) = &self.text_edit else { return };
        let size = (self.width * 5.0).clamp(18.0, 72.0);
        let color = self.effective_color();
        let font = FontId::proportional(size);
        // 与墨迹同一裁剪:有选区时超出选框的部分不显示
        let painter = match self.region_sel {
            Some(sel) => canvas_painter.with_clip_rect(Rect::from_two_pos(sel.start, sel.cur)),
            None => canvas_painter.clone(),
        };
        let origin = te.pos;
        painter.text(origin, Align2::LEFT_TOP, te.buf.clone(), font.clone(), color);
        let buf_w = if te.buf.is_empty() {
            0.0
        } else {
            painter.layout_no_wrap(te.buf.clone(), font.clone(), color).size().x
        };
        let mut caret_x = buf_w;
        if let Some(pre) = &te.preedit {
            let pre_gal = painter.layout_no_wrap(pre.clone(), font.clone(), color);
            let pre_pos = origin + egui::vec2(caret_x, 0.0);
            painter.text(pre_pos, Align2::LEFT_TOP, pre.clone(), font.clone(), color);
            // 组词部分画下划线,提示尚未上屏
            painter.rect_filled(
                Rect::from_min_size(
                    pre_pos + egui::vec2(0.0, pre_gal.size().y - 2.0),
                    egui::vec2(pre_gal.size().x, 2.0),
                ),
                0.0,
                color.gamma_multiply(0.7),
            );
            caret_x += pre_gal.size().x;
        }
        // 光标闪烁(空闲时段也要重绘才会闪)
        let blink_on = (ctx.input(|i| i.time) * 2.5) as usize % 2 == 0;
        if blink_on {
            painter.rect_filled(
                Rect::from_min_size(origin + egui::vec2(caret_x, 0.0), egui::vec2(2.0, size)),
                0.0,
                color,
            );
        }
        ctx.request_repaint_after(Duration::from_millis(300));
        // 打开输入法并把候选窗定位到光标处;编辑结束后 output.ime 恢复 None,IME 自动关闭
        let ime_rect = Rect::from_min_size(origin, egui::vec2(caret_x.max(20.0), size));
        let cursor_rect =
            Rect::from_min_size(origin + egui::vec2(caret_x, 0.0), egui::vec2(2.0, size));
        ctx.output_mut(|o| {
            o.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: ime_rect,
                cursor_rect,
                should_interrupt_composition: false,
            });
        });
    }

    // ---------- 导出 ----------

    fn do_save(&mut self, ctx: &Context) {
        self.start_shot(ShotJob::Save, ctx);
    }

    fn do_copy(&mut self, ctx: &Context) {
        self.start_shot(ShotJob::Copy, ctx);
    }

    /// 清掉当前 OCR 会话状态(选区被清/重选时)
    fn clear_ocr(&mut self) {
        self.ocr_pending = None;
        self.ocr_badges.clear();
        self.ocr_lines.clear();
        self.ocr_failed = false;
    }

    /// 手动触发 OCR(工具条按钮):只识别**用户画上去的标注**(画笔/文字/图章/签名),
    /// 不识别截图内容——捕获帧隐藏底图,帧缓冲里只剩墨迹,铺白底交给 OCR 线程。
    /// 有选区时只识别选区内的标注(与存图/复制的语义一致)。
    fn start_ocr_manual(&mut self, ctx: &Context) {
        self.clear_ocr();
        if self.canvas.shapes.is_empty() && self.canvas.current.is_none() {
            let tr = self.lang.strings();
            self.set_toast(Ok(tr.ocr_empty.to_string()));
            return;
        }
        self.show_ocr = true;
        self.start_shot(ShotJob::OcrInk, ctx);
    }

    /// 轮询 OCR 结果:文本行 → 序号圆标(逻辑坐标);失败按"缺模型只提示一次"处理
    fn poll_ocr_job(&mut self, ctx: &Context) {
        let mut done = None;
        while let Some(result) = ocr::poll() {
            if self.ocr_pending == Some(result.id) {
                done = Some(result);
                break;
            }
        }
        if self.ocr_pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        let Some(done) = done else { return };
        self.ocr_pending = None;
        // 自动化排查用:POINTTOFIX_GEOM_LOG=1 打印 OCR 耗时与结果行数
        if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
            eprintln!(
                "[ocr] took={:.2}s lines={:?}",
                done.elapsed.as_secs_f32(),
                done.result.as_ref().map(|l| l.len())
            );
        }
        let tr = self.lang.strings();
        match done.result {
            Ok(lines) => {
                let ppp = ctx.pixels_per_point();
                // 行矩形在提交图(选区裁剪)内的物理像素坐标 → 换算逻辑坐标并加选区原点,
                // 徽章才能落在选框内的标注上(无选区时原点为 0)
                let origin = self
                    .region_sel
                    .map(|s| Rect::from_two_pos(s.start, s.cur).min)
                    .unwrap_or(Pos2::ZERO);
                self.ocr_badges = lines
                    .iter()
                    .map(|l| {
                        (
                            Rect::from_min_size(
                                Pos2::new(
                                    origin.x + l.rect[0] as f32 / ppp,
                                    origin.y + l.rect[1] as f32 / ppp,
                                ),
                                Vec2::new(l.rect[2] as f32 / ppp, l.rect[3] as f32 / ppp),
                            ),
                            l.no,
                        )
                    })
                    .collect();
                self.ocr_lines = lines;
                if self.ocr_lines.is_empty() {
                    self.set_toast(Ok(tr.ocr_none.to_string()));
                }
            }
            Err(e) => {
                self.ocr_failed = true;
                match e {
                    OcrError::ModelMissing => {
                        if !self.ocr_missing_notified {
                            self.ocr_missing_notified = true;
                            self.set_toast(Err(tr.ocr_missing_once.to_string()));
                        }
                    }
                    OcrError::Error(msg) => {
                        self.set_toast(Err(i18n::fill(tr.ocr_failed, &[&msg])));
                    }
                }
            }
        }
        ctx.request_repaint();
    }

    /// 模型下载状态轮询:终态转 toast(每项只提示一次);忙时节流重绘
    fn poll_downloads(&mut self, ctx: &Context) {
        for (kind, p) in download::snapshot() {
            let terminal = matches!(p.phase, download::Phase::Done | download::Phase::Failed | download::Phase::Cancelled);
            if !terminal || self.dl_seen.contains(&kind) {
                continue;
            }
            self.dl_seen.push(kind);
            let tr = self.lang.strings();
            let name = kind.file_name();
            match p.phase {
                download::Phase::Done => self.set_toast(Ok(i18n::fill(tr.dl_done, &[name]))),
                download::Phase::Failed => self.set_toast(Err(i18n::fill(
                    tr.dl_failed,
                    &[p.error.as_deref().unwrap_or("?")],
                ))),
                _ => self.set_toast(Ok(tr.dl_cancelled.to_string())),
            }
        }
        if download::is_busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// 升级状态轮询:定时自动检查、检查结果分流、下载进度 → 就绪 → 自动替换重启
    fn poll_update(&mut self, ctx: &Context) {
        // 已经发出替换重启、只等进程退出:别再碰升级状态(免得重复替换)
        if self.restarting {
            return;
        }
        // 定时自动检查:启动后 2 秒第一次,之后每 6 小时复查一次——程序常驻托盘
        // 几天不退出,新版本要能自己冒出来。到点靠 request_repaint_after 叫醒
        // (面板藏在托盘、没有别的重绘来源时也靠它)
        if let Some(at) = self.upd_auto_at {
            ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
            if Instant::now() >= at {
                // 到点。面板上已经摆着 ↑ / 正在检查 / 正在下载就不查(同一个版本
                // 没必要反复确认),定时器顺延一个周期——不能停在过去,否则每帧都请求重绘
                self.upd_auto_at = Some(Instant::now() + UPDATE_CHECK_EVERY);
                if matches!(self.upd, UiState::Idle | UiState::UpToDate | UiState::Failed(_)) {
                    self.upd_auto = true;
                    self.upd = UiState::Checking;
                    self.uplog("auto check started");
                    update::start_check();
                }
            }
        }
        // 检查结果
        if let Some(res) = update::poll_check() {
            let before = std::mem::replace(&mut self.upd, UiState::Idle);
            self.upd = match res {
                Ok(Some(info)) => {
                    // 自动检查命中才弹 toast,而且只在「刚发现这个版本」那一次:
                    // 定时复查还是同一版本就不再打扰(面板上的 ↑ 一直在)
                    if self.upd_auto && before != UiState::Available(info.clone()) {
                        let tr = self.lang.strings();
                        self.set_toast(Ok(i18n::fill(tr.upd_toast_new, &[&info.version])));
                    }
                    UiState::Available(info)
                }
                Ok(None) => UiState::UpToDate,
                // 自动检查失败保持沉默(回到 Idle,到点再查);手动检查的失败才显示出来
                Err(_) if self.upd_auto => UiState::Idle,
                Err(e) => UiState::Failed(e),
            };
            if self.upd_auto {
                self.upd_auto = false;
                self.upd_auto_at = Some(Instant::now() + UPDATE_CHECK_EVERY);
            }
            self.sync_tray_tooltip();
            self.uplog(format_args!("check -> {:?}", self.upd));
        } else if self.upd == UiState::Checking {
            // 检查线程把结果放进槽里就完了,不会叫醒帧循环:窗口藏着或没人动的时候
            // 可能很久都不来下一帧(实测隐藏待机 20s 都取不到结果)。检查期间自己
            // 维持心跳,结果一出来就能取到
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        // 下载中:进度刷新;终态转移(就绪/失败)
        if let UiState::Available(info) = self.upd.clone() {
            let p = update::snapshot();
            match p.phase {
                download::Phase::Connecting | download::Phase::Downloading => {
                    ctx.request_repaint_after(Duration::from_millis(120));
                }
                // Done 还要看归属:初始/上次残留的 Done 不是这次下载的完成
                download::Phase::Done
                    if update::done_version().as_deref() == Some(info.version.as_str()) =>
                {
                    self.upd = UiState::Ready(info);
                    self.uplog("package ready");
                    // 待机下马上自动重启,看不到 toast;标注中才提示一句「等会儿自动升级」
                    if self.mode == Mode::Active {
                        let tr = self.lang.strings();
                        self.set_toast(Ok(tr.upd_ready.to_string()));
                    }
                }
                download::Phase::Failed => {
                    let tr = self.lang.strings();
                    let msg = i18n::fill(tr.upd_failed, &[p.error.as_deref().unwrap_or("?")]);
                    self.uplog(format_args!("download failed: {msg}"));
                    self.upd = UiState::Failed(msg);
                    self.sync_tray_tooltip();
                }
                _ => {} // Cancelled:回到 Available 原状,可再次点 ↑
            }
        }
        // 自检:POINTTOFIX_UPDATETEST=1 时,发现新版本后自动点一次 ↑
        // (与真实点击走同一个 start_upgrade;自动化验证升级链路用)
        if !self.updtest_fired
            && matches!(self.upd, UiState::Available(_))
            && std::env::var("POINTTOFIX_UPDATETEST").is_ok()
        {
            self.updtest_fired = true;
            self.start_upgrade();
        }
        // 一键升级收尾:升级包就绪后,待机且手头没在进行的事就替换重启。
        // 下载途中进了标注 / 点了「开始标注」/ 正在拖面板 / 模型在下载,就先等——
        // 回到待机那一刻再升级,不打断手头的事。待机帧率很低,补一个心跳保证到点能醒
        if matches!(self.upd, UiState::Ready(_)) {
            ctx.request_repaint_after(Duration::from_millis(250));
            if self.safe_to_restart() {
                self.restart_now(ctx);
            }
        }
    }

    /// 一键升级入口(面板 ↑ / 设置里的「立即升级」/ 自检钩子共用):开始下载升级包。
    /// 下载解包完成后由 poll_update 在回到待机时自动替换重启。
    fn start_upgrade(&mut self) {
        if let UiState::Available(info) = self.upd.clone() {
            self.uplog(format_args!("upgrade started -> {}", info.version));
            update::start_download(info);
        }
    }

    /// 升级链路的诊断日志(POINTTOFIX_GEOM_LOG=1):带进程启动以来的秒数——
    /// 自动化验证时要靠它把「检查 → 点 ↑ → 下载 → 重启」的时序串起来
    fn uplog(&self, msg: impl std::fmt::Display) {
        if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
            let secs = PROCESS_START.get_or_init(Instant::now).elapsed().as_secs_f32();
            eprintln!("[update +{secs:.1}s] {msg}");
        }
    }

    /// 现在自动替换重启安不安全:待机、没点「开始标注」、没在拖面板、没有模型在下载。
    /// 标注态一律等回到待机(退出标注时画布本来就清空,重启不丢东西);
    /// 模型下载(最大 88 MB)被重启打断就得从头来,也等它下完。
    fn safe_to_restart(&self) -> bool {
        self.mode == Mode::Standby
            && !self.pending_entry
            && self.standby_drag_offset.is_none()
            && !download::is_busy()
    }

    /// 真正的替换 + 重启。成功返回 true(调用方什么都不用再做,进程随后退出);
    /// 失败把原因留在升级状态里(面板版本行红字),应用照常可用。
    fn restart_now(&mut self, ctx: &Context) -> bool {
        match update::apply_and_restart(self.hidden) {
            Ok(()) => {
                self.uplog(format_args!("replaced exe, successor spawned (hidden={}), closing", self.hidden));
                self.restarting = true;
                // 关主视口(ROOT)而不是当前视口:待机独立视口里升级重启,只关它进程不会退出
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
                true
            }
            Err(e) => {
                self.uplog(format_args!("apply failed: {e}"));
                let tr = self.lang.strings();
                self.upd = UiState::Failed(i18n::fill(tr.upd_failed, &[&e]));
                self.sync_tray_tooltip();
                false
            }
        }
    }

    /// 把当前版本 / 升级状态同步到托盘悬停提示(有新版本时附带提醒)
    fn sync_tray_tooltip(&self) {
        let new = match &self.upd {
            UiState::Available(info) | UiState::Ready(info) => Some(info.version.as_str()),
            _ => None,
        };
        if let Some(tray) = &self.tray {
            tray.set_tooltip(&tray_tooltip_text(VERSION, new, self.lang.strings()));
        }
    }

    /// 画廊(打开期间每帧调用;操作产生的 toast 由这里转发)。
    /// 待机路径用独立原生视口:主窗口不做程序化 move+resize——winit 会被
    /// 搞得把窗口 scale 报成 2.0(实测),egui 以 2× 渲染进一半大小的窗口,
    /// 整体错位;独立视口按创建时的显示器 scale 建窗,天然正确。
    /// 标注模式视口本就全屏,沿用 egui::Window 浮窗。
    fn gallery_ui(&mut self, ctx: &Context) {
        if !self.show_gallery {
            return;
        }
        let tr = self.lang.strings();
        if self.mode == Mode::Standby {
            let (mx, my, mw, mh) = self.gallery_host_monitor(ctx);
            let ppp = ctx.pixels_per_point();
            if self.viewer_open {
                // 全屏查看视口:Esc/点击在视口内部关闭
                let mut close = false;
                ctx.show_viewport_immediate(
                    egui::ViewportId(egui::Id::unique("gallery-viewer")),
                    egui::ViewportBuilder::default()
                        .with_title(tr.gallery_title)
                        .with_decorations(false)
                        .with_window_level(egui::WindowLevel::AlwaysOnTop)
                        .with_position(Pos2::new(mx as f32 / ppp, my as f32 / ppp))
                        .with_inner_size(Vec2::new(mw as f32 / ppp, mh as f32 / ppp)),
                    |ui, _class| {
                        close = self.gallery.viewer_ui(ui, tr);
                    },
                );
                if close {
                    self.viewer_open = false;
                }
                return;
            }
            // 画廊视口:居中到所在显示器(面板在角落,一般不会盖住)
            let gw = 840.0_f32.min(mw as f32 / ppp);
            let gh = 600.0_f32.min(mh as f32 / ppp);
            let pos = Pos2::new(
                mx as f32 / ppp + (mw as f32 / ppp - gw) / 2.0,
                my as f32 / ppp + (mh as f32 / ppp - gh) / 2.0,
            );
            ctx.show_viewport_immediate(
                egui::ViewportId(egui::Id::unique("gallery-standby")),
                egui::ViewportBuilder::default()
                    .with_title(tr.gallery_title)
                    .with_decorations(false)
                    .with_window_level(egui::WindowLevel::AlwaysOnTop)
                    .with_position(pos)
                    .with_inner_size(Vec2::new(gw, gh)),
                |ui, _class| {
                    self.gallery.show_standby(ui, tr);
                },
            );
            if self.gallery.take_want_viewer() {
                self.viewer_open = true;
            }
            // × 关闭:egui Window 的 open 信号曾被丢弃,统一在这里收口
            if self.gallery.take_closed() {
                self.show_gallery = false;
            }
            return;
        }
        // 标注模式
        if self.viewer_open {
            return; // 查看视口开着,主窗口输入全让位
        }
        if let Some(result) = self.gallery.show(ctx, tr) {
            self.set_toast(result);
        }
        if self.gallery.take_closed() {
            self.show_gallery = false;
        }
    }

    /// 画廊/查看视口摆放的显示器:待机面板所在显示器
    fn gallery_host_monitor(&self, ctx: &Context) -> (i32, i32, i32, i32) {
        let ppp = ctx.pixels_per_point();
        let panel_px = self.standby_px.unwrap_or_else(|| self.default_standby_px(ppp));
        let c = Pos2::new(
            panel_px.x + STANDBY_SIZE.x * ppp / 2.0,
            panel_px.y + STANDBY_SIZE.y * ppp / 2.0,
        );
        self.monitors
            .iter()
            .copied()
            .find(|&(mx, my, mw, mh)| {
                c.x >= mx as f32
                    && c.x < (mx + mw) as f32
                    && c.y >= my as f32
                    && c.y < (my + mh) as f32
            })
            .or_else(|| self.monitors.first().copied())
            .unwrap_or((0, 0, 1280, 800))
    }

    /// OCR 结果窗口:当前截图的带序号文本行 + 复制全部
    fn ocr_window_ui(&mut self, ctx: &Context) {
        if !self.show_ocr {
            return;
        }
        let tr = self.lang.strings();
        let screen = self.screen_logical(ctx);
        let mut open = true;
        let mut copy = false;
        egui::Window::new(tr.ocr_title)
            .id(Id::unique("ocr_result"))
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(Pos2::new(screen.x / 2.0, screen.y / 2.0))
            .default_width(380.0)
            .show(ctx, |ui| {
                if self.ocr_pending.is_some() {
                    ui.label(egui::RichText::new(tr.ocr_running).weak());
                } else if self.ocr_lines.is_empty() {
                    ui.label(egui::RichText::new(tr.ocr_none).weak());
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("ocr-result-lines")
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for l in &self.ocr_lines {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(gallery::circled(l.no))
                                            .strong()
                                            .color(Color32::from_rgb(230, 100, 0)),
                                    );
                                    ui.label(&l.text);
                                });
                            }
                        });
                    copy = ui.button(tr.ocr_copy_all).clicked();
                }
            });
        if copy {
            let text = self
                .ocr_lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let ok = arboard::Clipboard::new()
                .and_then(|mut cb| cb.set_text(text))
                .is_ok();
            self.set_toast(if ok { Ok(tr.ocr_copied.to_string()) } else { Err("clipboard".into()) });
        }
        if !open {
            self.show_ocr = false;
        }
    }

    /// 手绘签名编辑器:模态小窗,拖拽采点,保存时包围盒归一化并落盘
    fn sig_editor_ui(&mut self, ctx: &Context) {
        if self.sig_editor.is_none() {
            return;
        }
        // 先把编辑器状态取出来,避免闭包期间同时借用 self 的其它字段
        let mut editor = self.sig_editor.take().unwrap();
        let tr = self.lang.strings();
        let screen = self.screen_logical(ctx);
        let mut open = true;
        let (mut clear, mut save, mut cancel) = (false, false, false);
        egui::Window::new(tr.sig_editor_title)
            .id(Id::unique("sig_editor"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(Pos2::new(screen.x / 2.0, screen.y / 2.0))
            .show(ctx, |ui| {
                ui.set_min_width(352.0);
                // 签名画布:白底 + 基线;拖拽采点(与自由笔同款最小间距)
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(336.0, 140.0),
                    egui::Sense::click_and_drag(),
                );
                let p = ui.painter();
                p.rect_filled(rect, 4.0, Color32::WHITE);
                p.rect_stroke(rect, 4.0, Stroke::new(1.0, STROKE_GRAY), egui::epaint::StrokeKind::Inside);
                p.line_segment(
                    [Pos2::new(rect.left() + 12.0, rect.center().y + 28.0), Pos2::new(rect.right() - 12.0, rect.center().y + 28.0)],
                    Stroke::new(1.0, Color32::from_rgb(210, 210, 210)),
                );
                if editor.strokes.is_empty() {
                    p.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        tr.sig_hint,
                        FontId::proportional(12.0),
                        Color32::from_rgb(180, 180, 180),
                    );
                }
                if resp.drag_started() {
                    editor.strokes.push(vec![resp.interact_pointer_pos().unwrap_or(rect.center())]);
                    editor.drawing = true;
                }
                if editor.drawing && resp.dragged() {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        if let Some(last) = editor.strokes.last_mut() {
                            if last.last().map(|p| p.distance(pos) > 1.5).unwrap_or(true) {
                                last.push(pos);
                            }
                        }
                    }
                }
                if editor.drawing && resp.drag_stopped() {
                    editor.drawing = false;
                }
                let ink = Stroke::new(2.4, Color32::from_rgb(25, 25, 25));
                for pts in &editor.strokes {
                    if pts.len() >= 2 {
                        p.add(egui::Shape::line(pts.clone(), ink));
                    }
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button(tr.sig_clear).clicked() {
                        clear = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        save = ui.button(egui::RichText::new(tr.sig_save).strong()).clicked();
                        cancel = ui.button(tr.sig_cancel).clicked();
                    });
                });
            });
        if clear {
            editor.strokes.clear();
        }
        if save {
            match normalize_strokes(&editor.strokes) {
                Some(strokes) => {
                    save_hand_signature(&strokes);
                    self.hand_signature = Some(strokes);
                    self.set_toast(Ok(self.lang.strings().sig_saved.to_string()));
                    return; // 已保存:不归还编辑器
                }
                None => {
                    self.set_toast(Err(self.lang.strings().sig_empty.to_string()));
                }
            }
        }
        if cancel || !open {
            return; // 关闭:不归还编辑器
        }
        self.sig_editor = Some(editor);
    }

    /// 启动一次截图:底图 BitBlt + egui 帧缓冲合成(含墨迹;调试模式含工具条)
    fn start_shot(&mut self, job: ShotJob, ctx: &Context) {
        if self.shot_phase != ShotPhase::Idle {
            return; // 上一张还没处理完
        }
        self.shot_job = Some(job);
        self.shot_phase = ShotPhase::NeedFrame;
        ctx.request_repaint();
    }

    fn poll_shot(&mut self, ctx: &Context) {
        let taken = self.shot_slot.lock().ok().and_then(|mut s| s.take());
        let Some((job, overlay)) = taken else { return };
        self.shot_phase = ShotPhase::Idle;
        self.shot_job = None;
        let had_region = self.region_sel.is_some();
        let result = self.compose_and_dispatch(ctx, job, overlay, had_region);
        // OCR 标注识别成功时不弹 toast(结果窗已有"正在识别"反馈),失败才提示
        match result {
            Err(e) => self.set_toast(Err(e)),
            Ok(msg) if !matches!(job, ShotJob::OcrInk | ShotJob::SaveInk) => {
                self.set_toast(Ok(msg))
            }
            Ok(_) => {}
        }
        // 保存成功且有待写侧车:再捕一帧白底墨迹(与 OcrInk 同管线,见 Save 分支)
        if job == ShotJob::Save && self.ink_sidecar.is_some() {
            self.shot_job = Some(ShotJob::SaveInk);
            self.shot_phase = ShotPhase::NeedFrame;
            ctx.request_repaint();
        }
    }

    fn compose_and_dispatch(
        &mut self,
        ctx: &Context,
        job: ShotJob,
        overlay: Arc<ColorImage>,
        had_region: bool,
    ) -> Result<String, String> {
        // 裁剪区域(物理像素):有选区时只处理选区像素,避免整屏 4M 像素运算(否则 UI 明显卡顿)
        let crop = if self.debug_shot {
            None
        } else {
            self.target_region(ctx).map(|r| {
                (
                    (r.left() as i32).max(0),
                    (r.top() as i32).max(0),
                    (r.width() as i32).max(1),
                    (r.height() as i32).max(1),
                )
            })
        };
        let tr = self.lang.strings();
        let (ow, oh) = (overlay.size[0], overlay.size[1]);
        // OCR 标注识别 / 保存侧车:捕获帧只渲染了墨迹,铺白底后(可选裁选区)
        // 交给 OCR 线程(OcrInk)或写画廊侧车(SaveInk)
        if matches!(job, ShotJob::OcrInk | ShotJob::SaveInk) {
            let mut rgba = vec![255u8; ow * oh * 4];
            flatten_over(&mut rgba, &overlay, 0, 0, ow, oh);
            let mut shot =
                capture::Shot { width: ow as i32, height: oh as i32, rgba };
            if let Some((x, y, w, h)) = crop {
                if let Some(c) = capture::crop_shot(&shot, x, y, w, h) {
                    shot = c;
                }
            }
            // 诊断:GEOM_LOG 开启时把喂给 OCR 的图落盘,排查捕获帧内容
            if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                if let Some(dir) = std::env::var_os("TEMP") {
                    let mut img = shot.rgba.clone();
                    for px in img.chunks_exact_mut(4) {
                        let (r, g, b) = (px[0], px[1], px[2]);
                        px[0] = b;
                        px[1] = g;
                        px[2] = r;
                    }
                    if let Some(img) =
                        image::RgbaImage::from_raw(shot.width as u32, shot.height as u32, img)
                    {
                        let p = std::path::PathBuf::from(dir).join("ptf-ocr-capture.png");
                        let _ = image::save_buffer(
                            &p,
                            img.as_raw(),
                            shot.width as u32,
                            shot.height as u32,
                            image::ColorType::Rgba8,
                        );
                        eprintln!("[ocr] capture dumped to {}", p.display());
                    }
                }
            }
            return match job {
                ShotJob::OcrInk => match ocr::submit(shot) {
                    Some(id) => {
                        self.ocr_pending = Some(id);
                        ctx.request_repaint();
                        Ok(String::new()) // 结果窗显示"正在识别",不弹 toast
                    }
                    None => Err(i18n::fill(tr.ocr_failed, &["提交识别任务失败"])),
                },
                ShotJob::SaveInk => {
                    // 画廊侧车:失败只记日志,不影响保存主图
                    save_ink_sidecar(&shot, self.ink_sidecar.take().as_deref());
                    Ok(String::new())
                }
                _ => unreachable!("Save/Copy 不会走白底墨迹帧"),
            };
        }
        // 1) 桌面底图(只抓需要的区域;crop 是窗口内坐标,截屏要换成桌面坐标)
        //    无选区 = 只抓当前这块显示器(覆盖层窗口的范围),不碰其他屏幕
        let (mx, my, mw, mh) = self.screen;
        let base = match crop {
            Some((x, y, w, h)) => capture::capture_region_px(mx + x, my + y, w, h, self.lang)?,
            None => capture::capture_region_px(mx, my, mw, mh, self.lang)?,
        };
        let bw = base.width as usize;
        let bh = base.height as usize;
        // 2) 覆盖层合成(Color32 为预乘 alpha:out = src + dst*(1-a));区域任务仅遍历区域像素
        let (ox, oy) = match crop {
            Some((x, y, _, _)) => (x as usize, y as usize),
            None => (0, 0),
        };
        let mut rgba = base.rgba;
        flatten_over(&mut rgba, &overlay, ox, oy, bw, bh);
        let shot = capture::Shot {
            width: bw as i32,
            height: bh as i32,
            rgba,
        };
        // 3) 分发(base 已是目标区域,无需再裁剪)
        let prefix = if had_region { tr.region_prefix } else { "" };
        match job {
            ShotJob::Save => {
                let (path, size, hash) = save_shot_image(&shot, self.shot)?;
                // 画廊入库:缩略图 + 内容指纹 + 来源软件 + OCR 文本
                // (DB 失败只记日志,保存本身已成功,不影响用户)
                self.insert_gallery_row(&shot, &path, size, &hash);
                // 画廊"识别文字"用的纯标注白底图侧车(gallery/ink/<stem>.png):
                // 有墨迹才捕;debug 模式捕获帧含工具条,不落侧车。
                // poll_shot 看到 Some 会再臂一帧 SaveInk 捕获
                let has_ink = !(self.canvas.shapes.is_empty() && self.canvas.current.is_none());
                self.ink_sidecar = if has_ink && !self.debug_shot {
                    let stem = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| "ink".into());
                    path.parent().map(|d| d.join("ink").join(format!("{stem}.png")))
                } else {
                    None
                };
                let detail = format!("{} ({})", path.display(), human_size(size));
                Ok(i18n::fill(tr.saved_tip, &[&detail]))
            }
            ShotJob::Copy => {
                let (w, h) = (shot.width as usize, shot.height as usize);
                arboard::Clipboard::new()
                    .and_then(|mut cb| {
                        cb.set_image(arboard::ImageData {
                            width: w,
                            height: h,
                            bytes: std::borrow::Cow::Owned(shot.rgba),
                        })
                    })
                    .map_err(|e| e.to_string())?;
                Ok(format!("{prefix}{}", tr.copied_tip))
            }
            ShotJob::OcrInk | ShotJob::SaveInk => unreachable!("已在上方白底墨迹帧分支处理"),
        }
    }

    /// 保存成功后入画廊库:缩略图、指纹、来源软件、OCR 文本与状态。
    /// DB 失败只打日志——用户的文件已经落盘,画廊少一条记录不应报错打扰。
    fn insert_gallery_row(
        &mut self,
        shot: &capture::Shot,
        path: &std::path::Path,
        size: u64,
        hash: &str,
    ) {
        let thumb = gallery::thumbnail_png(shot, 320).ok().and_then(|bytes| {
            let tdir = path.parent()?.join("thumbs");
            std::fs::create_dir_all(&tdir).ok()?;
            // 缩略图永远是 PNG 内容:文件名必须跟扩展名一致,否则 image::open 解码失败
            let stem = path.file_stem()?.to_string_lossy();
            let tpath = tdir.join(format!("{stem}.png"));
            std::fs::write(&tpath, &bytes).ok().map(|_| tpath)
        });
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_string();
        let lines_json = ocr::lines_to_json(&self.ocr_lines);
        let ocr_text = self
            .ocr_lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        // 状态:会话里有 OCR 结果(先手动识别再保存)=done;否则 off
        // (OCR 改为手动触发后,存图时刻不再有"识别进行中",无需回写)
        let status = if self.ocr_pending.is_none() && !self.ocr_lines.is_empty() {
            "done"
        } else {
            "off"
        };
        let row = gallery::NewShot {
            created_at: now_ms(),
            file: path,
            thumb: thumb.as_deref(),
            format: &ext,
            width: shot.width,
            height: shot.height,
            file_size: size as i64,
            content_hash: hash,
            app_name: self.source_app.as_deref(),
            ocr_text: &ocr_text,
            ocr_lines_json: &lines_json,
            ocr_status: status,
        };
        match gallery::insert(row) {
            Ok(_id) => {}
            Err(e) => eprintln!("[gallery] 入库失败: {e}"),
        }
    }

    fn set_toast(&mut self, result: Result<String, String>) {
        let msg = match result {
            Ok(m) => m,
            Err(e) => i18n::fill(self.lang.strings().failed_tip, &[&e]),
        };
        if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
            eprintln!("[toast] {msg}");
        }
        self.toast = Some((msg, Instant::now()));
    }

    /// 帧末光标修正:active_ui 里设置的光标会被之后画的 egui::Window(工具条/设置/toast)
    /// 的 hover 光标覆盖,Window 之外的区域 egui 不会自动恢复。
    /// 在 ui() 末尾(所有窗口都画完了)按最终状态再写一次。
    fn post_ui_cursor_fix(&mut self, ctx: &Context) {
        let text_cursor = self.text_edit.is_some()
            || (self.tool == Tool::Text
                && self.mode == Mode::Active
                && !ctx.is_pointer_over_egui());
        ctx.output_mut(|o| {
            o.cursor_icon = if text_cursor {
                CursorIcon::Text
            } else {
                CursorIcon::Crosshair
            }
        });
    }

    /// 持久化界面状态(位置 / 调试模式 / 语言 / 存图格式与清晰度 / 去背方式)
    fn save_state(&self) {
        save_ui_state(
            self.standby_px,
            self.bar_pos,
            self.debug_shot,
            self.lang,
            self.shot,
            self.bg_method,
            self.dark_light,
            &self.signature,
        );
    }

    fn toast_ui(&mut self, ctx: &Context) {
        let Some((msg, at)) = self.toast.clone() else { return };
        if at.elapsed() > Duration::from_secs(3) {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(200));
        let screen = self.screen_logical(ctx);
        let (lw, lh) = (screen.x, screen.y);
        egui::Window::new("toast")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .fixed_pos(Pos2::new((lw - 280.0) / 2.0, lh - 80.0))
            .show(ctx, |ui| {
                ui.set_min_width(280.0);
                ui.set_max_width(560.0); // 长语种提示自动换行,避免超宽窗口
                ui.label(msg);
            });
    }
}

/// 后台去背问题 → 界面文案(模型缺失走本地化提示,技术错误原样显示)
fn bg_issue_text(tr: &i18n::Strings, issue: Option<&BgIssue>) -> String {
    match issue {
        Some(BgIssue::ModelMissing) => tr.bg_model_missing.to_string(),
        Some(BgIssue::Error(e)) => e.clone(),
        None => String::new(),
    }
}

/// OCR 序号圆标:橙色实心圆 + 白字,中心放在文本框左上角(画进导出图)
/// 预乘 alpha 合成(Color32 语义:out = src + dst*(1-a)),把 overlay 帧缓冲
/// 按 (ox,oy) 偏移原地铺到 base 上;base 尺寸 bw×bh,overlay 越界部分裁掉
fn flatten_over(base: &mut [u8], overlay: &ColorImage, ox: usize, oy: usize, bw: usize, bh: usize) {
    let (ow, oh) = (overlay.size[0], overlay.size[1]);
    let cw = bw.min(ow.saturating_sub(ox));
    let ch = bh.min(oh.saturating_sub(oy));
    for y in 0..ch {
        for x in 0..cw {
            let p = overlay.pixels[(oy + y) * ow + (ox + x)];
            let a = p.a() as u32;
            if a == 0 {
                continue;
            }
            let inv = 255 - a;
            let i = (y * bw + x) * 4;
            base[i] = (p.r() as u32 + (base[i] as u32 * inv) / 255) as u8;
            base[i + 1] = (p.g() as u32 + (base[i + 1] as u32 * inv) / 255) as u8;
            base[i + 2] = (p.b() as u32 + (base[i + 2] as u32 * inv) / 255) as u8;
            base[i + 3] = 255;
        }
    }
}

fn draw_badges(p: &egui::Painter, badges: &[(Rect, u32)]) {
    for (r, no) in badges {
        let c = Pos2::new(r.left(), r.top());
        p.circle_filled(c, 9.0, Color32::from_rgb(245, 124, 0));
        p.circle_stroke(c, 10.0, Stroke::new(1.5, Color32::WHITE));
        p.text(c, Align2::CENTER_CENTER, no.to_string(), FontId::proportional(11.0), Color32::WHITE);
    }
}

/// 笔画归一化:取包围盒,较长边缩到 0..1,短边居中;退化(没画出内容)返回 None
fn normalize_strokes(strokes: &[Vec<Pos2>]) -> Option<Vec<Vec<Pos2>>> {
    let pts: Vec<Pos2> = strokes.iter().flatten().copied().collect();
    if pts.len() < 4 {
        return None;
    }
    let (mut minx, mut miny) = (f32::MAX, f32::MAX);
    let (mut maxx, mut maxy) = (f32::MIN, f32::MIN);
    for p in &pts {
        minx = minx.min(p.x);
        miny = miny.min(p.y);
        maxx = maxx.max(p.x);
        maxy = maxy.max(p.y);
    }
    let w = maxx - minx;
    let h = maxy - miny;
    if w < 5.0 || h < 5.0 {
        return None;
    }
    let scale = w.max(h);
    // 短轴居中,保证盖章时按 size 铺满正方形也居中
    let off_x = (scale - w) * 0.5;
    let off_y = (scale - h) * 0.5;
    Some(
        strokes
            .iter()
            .filter(|s| s.len() >= 2)
            .map(|s| {
                s.iter()
                    .map(|p| {
                        Pos2::new(
                            (p.x - minx + off_x) / scale,
                            (p.y - miny + off_y) / scale,
                        )
                    })
                    .collect()
            })
            .collect(),
    )
}

/// 手绘签名模板路径(%APPDATA%\pointtofix\signature_strokes.txt)
fn hand_signature_path() -> std::path::PathBuf {
    std::env::var("APPDATA")
        .map(|p| std::path::PathBuf::from(p).join("pointtofix").join("signature_strokes.txt"))
        .unwrap_or_else(|_| std::path::PathBuf::from("pointtofix_signature.txt"))
}

/// 模板落盘:每笔画一行 `x,y x,y …`(归一化坐标;手写解析,与 ui.txt 同风格)
fn save_hand_signature(strokes: &[Vec<Pos2>]) {
    let mut text = String::new();
    for s in strokes {
        for (i, p) in s.iter().enumerate() {
            if i > 0 {
                text.push(' ');
            }
            text.push_str(&format!("{:.4},{:.4}", p.x, p.y));
        }
        text.push('\n');
    }
    if let Some(dir) = hand_signature_path().parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(hand_signature_path(), text);
}

fn load_hand_signature() -> Option<Vec<Vec<Pos2>>> {
    let text = std::fs::read_to_string(hand_signature_path()).ok()?;
    let strokes: Vec<Vec<Pos2>> = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| {
            line.split_whitespace()
                .filter_map(|pair| {
                    let mut it = pair.split(',');
                    let x: f32 = it.next()?.parse().ok()?;
                    let y: f32 = it.next()?.parse().ok()?;
                    Some(Pos2::new(x, y))
                })
                .collect()
        })
        .filter(|s: &Vec<Pos2>| s.len() >= 2)
        .collect();
    (!strokes.is_empty()).then_some(strokes)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Shift 约束:直线/箭头吸附到 45° 方向
fn snap_45(origin: Pos2, pos: Pos2, shift: bool) -> Pos2 {
    if !shift {
        return pos;
    }
    let d = pos - origin;
    let len = d.length();
    if len < 0.001 {
        return pos;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (d.y.atan2(d.x) / step).round() * step;
    origin + Vec2::new(angle.cos(), angle.sin()) * len
}

/// Shift 约束:矩形→正方形、椭圆→正圆
fn square_constrain(origin: Pos2, pos: Pos2, shift: bool) -> Pos2 {
    if !shift {
        return pos;
    }
    let d = pos - origin;
    let m = d.x.abs().min(d.y.abs());
    origin + Vec2::new(d.x.signum() * m, d.y.signum() * m)
}

/// 选区状态的持久化路径(%APPDATA%\pointtofix\region.txt)
fn region_state_path() -> std::path::PathBuf {
    std::env::var("APPDATA")
        .map(|p| std::path::PathBuf::from(p).join("pointtofix").join("region.txt"))
        .unwrap_or_else(|_| std::path::PathBuf::from("pointtofix_region.txt"))
}

/// 待机面板 / 工具条位置的持久化路径
fn ui_state_path() -> std::path::PathBuf {
    std::env::var("APPDATA")
        .map(|p| std::path::PathBuf::from(p).join("pointtofix").join("ui.txt"))
        .unwrap_or_else(|_| std::path::PathBuf::from("pointtofix_ui.txt"))
}

fn parse_pos(s: &str) -> Option<Pos2> {
    let mut it = s.split(',');
    let x: f32 = it.next()?.trim().parse().ok()?;
    let y: f32 = it.next()?.trim().parse().ok()?;
    if x.is_finite() && y.is_finite() {
        Some(Pos2::new(x, y))
    } else {
        None
    }
}

/// 读取界面状态。`standby` 是待机面板的**物理像素**位置(跨 DPI 不漂),
/// `toolbar` 是标注层内逻辑坐标(图层本身铺满虚拟桌面,逻辑坐标已足够)
fn load_ui_state() -> (
    Option<Pos2>,
    Option<Pos2>,
    bool,
    Lang,
    ShotSettings,
    BgMethod,
    bool,
    String,
) {
    let mut standby = None;
    let mut toolbar = None;
    let mut debug = false;
    let mut lang = None;
    let mut shot = ShotSettings::default();
    let mut bg_method = BgMethod::default();
    let mut dark_light = true;
    let mut signature = String::new();
    if let Ok(text) = std::fs::read_to_string(ui_state_path()) {
        // 用记事本/PowerShell 改过这个文件时可能带 UTF-8 BOM,会让第一行的键名匹配失败
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            // 键名带 _px:旧版的 standby= 存的是逻辑坐标,语义不同,不能直接按物理像素用
            if let Some(v) = line.strip_prefix("standby_px=") {
                standby = parse_pos(v);
            } else if let Some(v) = line.strip_prefix("toolbar=") {
                toolbar = parse_pos(v);
            } else if let Some(v) = line.strip_prefix("lang=") {
                lang = Lang::from_code(v.trim());
            } else if line == "debug=1" {
                debug = true;
            } else if let Some(v) = line.strip_prefix("format=") {
                if let Some(f) = ShotFormat::from_code(v.trim()) {
                    shot.format = f;
                }
            } else if let Some(v) = line.strip_prefix("quality=") {
                if let Ok(q) = v.trim().parse::<u8>() {
                    shot.quality = q.clamp(1, 100);
                }
            } else if line == "lossless=1" {
                shot.lossless = true;
            } else if let Some(v) = line.strip_prefix("bg_method=") {
                if let Some(m) = BgMethod::from_code(v) {
                    bg_method = m;
                }
            } else if line == "dark_light=0" {
                dark_light = false;
            } else if let Some(v) = line.strip_prefix("signature=") {
                // 签名整行取值(可含空格);换行符是 TextEdit 不该出现的脏数据,忽略
                signature = v.trim_end().trim_start().to_string();
            }
        }
    }
    (
        standby,
        toolbar,
        debug,
        lang.unwrap_or_else(Lang::detect),
        shot,
        bg_method,
        dark_light,
        signature,
    )
}

fn save_ui_state(
    standby: Option<Pos2>,
    toolbar: Option<Pos2>,
    debug: bool,
    lang: Lang,
    shot: ShotSettings,
    bg_method: BgMethod,
    dark_light: bool,
    signature: &str,
) {
    let path = ui_state_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut text = String::new();
    if let Some(p) = standby {
        text.push_str(&format!("standby_px={:.1},{:.1}\n", p.x, p.y));
    }
    if let Some(p) = toolbar {
        text.push_str(&format!("toolbar={:.1},{:.1}\n", p.x, p.y));
    }
    if debug {
        text.push_str("debug=1\n");
    }
    text.push_str(&format!("lang={}\n", lang.code()));
    text.push_str(&format!("format={}\n", shot.format.code()));
    text.push_str(&format!("quality={}\n", shot.quality));
    if shot.lossless {
        text.push_str("lossless=1\n");
    }
    text.push_str(&format!("bg_method={}\n", bg_method.code()));
    if !dark_light {
        text.push_str("dark_light=0\n");
    }
    if !signature.is_empty() {
        // 签名放最后一行整行存:内容可含空格,不参与键值冲突
        text.push_str(&format!("signature={}\n", signature.replace('\n', " ")));
    }
    let _ = std::fs::write(&path, text);
}

/// 选区状态保存为**物理像素**:只存逻辑坐标的话,换到不同 DPI 的显示器再打开会整体缩放漂移
fn save_region_state(sel: Option<RegionSel>, ppp: f32) {
    let path = region_state_path();
    match sel {
        Some(sel) => {
            let ppp = ppp.max(0.1);
            let r = Rect::from_two_pos(sel.start, sel.cur);
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(
                &path,
                format!(
                    "{},{},{},{}",
                    r.min.x * ppp,
                    r.min.y * ppp,
                    r.width() * ppp,
                    r.height() * ppp
                ),
            );
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// 读取保存的选区,按当前窗口 DPI 换算回窗口内逻辑坐标
fn load_saved_region(ppp: f32) -> Option<(f32, f32, f32, f32)> {
    let text = std::fs::read_to_string(region_state_path()).ok()?;
    let vals: Vec<f32> = text
        .trim_start_matches('\u{feff}')
        .trim()
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let ppp = ppp.max(0.1);
    if vals.len() == 4 {
        let (x, y, w, h) = (vals[0] / ppp, vals[1] / ppp, vals[2] / ppp, vals[3] / ppp);
        if w > 4.0 && h > 4.0 {
            return Some((x, y, w, h));
        }
    }
    None
}

/// 按设置编码截图,返回(扩展名, 字节流)。纯函数,便于单元测试
fn encode_shot(shot: &capture::Shot, set: ShotSettings) -> Result<(&'static str, Vec<u8>), String> {
    let (w, h) = (shot.width as u32, shot.height as u32);
    match set.format {
        ShotFormat::Png => {
            let mut buf = Vec::new();
            image::codecs::png::PngEncoder::new(&mut buf)
                .write_image(&shot.rgba, w, h, image::ExtendedColorType::Rgba8)
                .map_err(|e| e.to_string())?;
            Ok(("png", buf))
        }
        ShotFormat::Webp => {
            let enc = webp::Encoder::from_rgba(&shot.rgba, w, h);
            let mem = if set.lossless {
                enc.encode_lossless()
            } else {
                enc.encode(set.quality as f32)
            };
            Ok(("webp", mem.to_vec()))
        }
    }
}

/// 存一张截图到画廊目录(%APPDATA%\pointtofix\gallery),
/// 文件名带可读时间戳(同秒冲突加 _2);返回 (路径, 字节数, sha256)
fn save_shot_image(shot: &capture::Shot, set: ShotSettings) -> Result<(std::path::PathBuf, u64, String), String> {
    let dir = gallery::gallery_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let (ext, bytes) = encode_shot(shot, set)?;
    let path = gallery::unique_file_name(&dir, ext);
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    let hash: String = sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    Ok((path, bytes.len() as u64, hash))
}

/// 画廊侧车落盘:纯标注白底图 → gallery/ink/<主图stem>.png(画廊"识别文字"只识别标注)。
/// 帧缓冲已是 RGBA 序(实测印章色即期望色;OcrInk 的 GEOM_LOG 落盘历史上有一次
/// swap,与其不一致,以实测为准),直接编码 PNG;失败只记日志,不影响保存主图。
fn save_ink_sidecar(shot: &capture::Shot, dest: Option<&std::path::Path>) {
    let Some(dest) = dest else { return };
    if let Some(parent) = dest.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("[gallery] 侧车目录创建失败 {}: {e}", parent.display());
            return;
        }
    }
    let (w, h) = (shot.width as u32, shot.height as u32);
    let encoded = image::RgbaImage::from_raw(w, h, shot.rgba.clone()).map(|img| {
        let mut buf = Vec::new();
        image::codecs::png::PngEncoder::new(&mut buf)
            .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
            .map(|_| buf)
    });
    match encoded {
        Some(Ok(bytes)) => {
            if let Err(e) = std::fs::write(dest, &bytes) {
                eprintln!("[gallery] 侧车写入失败 {}: {e}", dest.display());
            } else if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
                eprintln!("[gallery] 侧车已写入 {} ({} KB)", dest.display(), bytes.len() / 1024);
            }
        }
        Some(Err(e)) => eprintln!("[gallery] 侧车编码失败: {e}"),
        None => eprintln!("[gallery] 侧车像素数据不完整"),
    }
}

/// 时间章文本:点击那刻的本地日期+整点。中日文用"…23时"式,其余用"2026-10-30 23:00"式
fn local_time_stamp_text(lang: Lang) -> String {
    // GetLocalTime 只是读时钟,无失败路径
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let (y, mo, d, h) = (st.wYear, st.wMonth, st.wDay, st.wHour);
    match lang {
        Lang::Zh | Lang::Ja => format!("{y}年{mo}月{d}日 {h:02}时"),
        Lang::En | Lang::De => format!("{y:04}-{mo:02}-{d:02} {h:02}:00"),
    }
}

/// 文件大小的人类可读形式(提示消息里用)
fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{:.2} MB", b / (KB * KB))
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // 上一帧点了「开始标注」并把面板藏了起来:现在抓底图、铺屏、进入标注
        if self.pending_entry {
            self.enter_active(&ctx);
        }
        // 首帧:优先按环境变量直接进标注模式(便于自动化测试),否则摆到屏幕右上角
        if !self.placed {
            self.placed = true;
            if std::env::var("POINTTOFIX_START_ACTIVE").is_ok() {
                self.begin_enter_active(&ctx);
            } else if let Some(p) = self.standby_px {
                let ppp = ctx.pixels_per_point();
                self.move_window_px(&ctx, self.clamp_standby_px(p, ppp));
            } else {
                let ppp = ctx.pixels_per_point();
                let (w, _) = capture::screen_size();
                let x = (w as f32 - (STANDBY_SIZE.x + 8.0) * ppp).max(8.0 * ppp);
                self.move_window_px(&ctx, Pos2::new(x, 8.0 * ppp));
            }
        }
        // 显示器热插拔 / 改分辨率 / 改缩放:刷新布局,标注层重新铺满目标显示器
        self.sync_screen_layout(&ctx);
        // 待机面板尺寸守卫:把物理尺寸钉回 STANDBY_SIZE × egui_ppp(见函数注释)
        self.enforce_standby_size(&ctx);
        // 多显示器排查用:POINTTOFIX_GEOM_LOG=1 时打印前 10 帧、之后每 120 帧的视口/窗口实际几何
        if std::env::var("POINTTOFIX_GEOM_LOG").is_ok() {
            self.geom_log_frames += 1;
            if self.geom_log_frames <= 10 || self.geom_log_frames % 120 == 1 {
                let vp = ctx.input(|i| i.viewport().clone());
                let actual = self.hwnd.and_then(|h| {
                    let mut r = windows::Win32::Foundation::RECT::default();
                    unsafe { GetWindowRect(h, &mut r).ok()? };
                    Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
                });
                eprintln!(
                    "[geom] mode={:?} ppp={:.3} screen={:?} vp_inner={:?} vp_outer={:?} window={actual:?} bar={:?}",
                    self.mode,
                    ctx.pixels_per_point(),
                    ctx.input(|i| i.viewport_rect()),
                    vp.inner_rect,
                    vp.outer_rect,
                    self.bar_pos,
                );
            }
        }
        // 托盘事件:× 之后窗口隐藏,靠回调线程 request_repaint 唤醒到这里
        if let Some(t) = &self.tray {
            for ev in t.poll() {
                match ev {
                    TrayEvent::Show => {
                        if self.mode == Mode::Standby {
                            if self.hidden {
                                self.hidden = false;
                                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                            }
                            ctx.send_viewport_cmd(ViewportCommand::Focus);
                        }
                    }
                    TrayEvent::Exit => {
                        // 隐藏状态下也能退出:Visible(false) 不影响视口命令
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
            }
        }
        // 自检:POINTTOFIX_AUTOTEST=1 时,待机约 10 秒后自动进标注(无头联调用;
        // 待机重绘约 2s/帧,不能按 60fps 帧数计时)
        if self.mode == Mode::Standby && std::env::var("POINTTOFIX_AUTOTEST").is_ok() {
            self.autotest_frames += 1;
            if self.autotest_frames == 5 {
                self.begin_enter_active(&ctx);
            }
        }
        // 模型下载进度:完成/失败 toast + 忙时节流重绘
        self.poll_downloads(&ctx);
        // 画廊补识别结果:及时写库 + toast(不依赖画廊窗口是否开着)
        if let Some(t) = self.gallery.poll_ocr_done(&ctx, self.lang.strings()) {
            self.set_toast(t);
        }
        // 升级:定时自动检查 + 检查/下载结果分流
        self.poll_update(&ctx);
        // 截图/去背帧:隐藏界面元素;去背期间额外隐藏标注层(图层隔离,标注不进背景处理)
        let debaking = self.debak_started.is_some();
        self.shot_skip_ink = debaking;
        // 捕获任务从发起到帧缓冲回调落地可能跨越多帧,且真正被截图的帧
        // 未必是旗标按 NeedFrame 生效的那帧(实测品红探针:命令发出后的
        // 下一帧才被捕获)——所以 chrome 的隐藏以"任务进行中"为准,
        // 覆盖整个任务生命周期,debug 模式除外(本来就要拍进界面)。
        // 这同时修掉了 Save/Copy 捕获帧漏进工具条的老问题。
        let capture_pending = self.shot_job.is_some() && self.shot_phase != ShotPhase::Idle;
        self.shot_skip_chrome = (capture_pending && !self.debug_shot) || debaking;
        // OCR 标注捕获:底图与去背白底都算"截图内容",捕获帧一并隐藏,只留墨迹
        // (SaveInk 侧车帧同款:帧缓冲里只留墨迹)
        self.shot_skip_backdrop = matches!(self.shot_job, Some(ShotJob::OcrInk | ShotJob::SaveInk))
            && self.shot_phase != ShotPhase::Idle;
        self.poll_shot(&ctx);
        self.poll_bg_job(&ctx);
        self.poll_ocr_job(&ctx);
        match self.mode {
            Mode::Standby => self.standby_ui(&ctx, ui),
            Mode::Active => self.active_ui(&ctx),
        }
        // 画廊待机模式也能开(独立原生视口,见 gallery_ui)
        if !self.shot_skip_chrome {
            self.gallery_ui(&ctx);
        }
        // 待机开设置同样走独立原生视口(settings_ui 的 egui::Window 只适合标注全屏视口)
        if self.mode == Mode::Standby && !self.shot_skip_chrome {
            self.settings_viewport_ui(&ctx);
        }
        if self.mode == Mode::Active && !self.shot_skip_chrome {
            self.ocr_window_ui(&ctx);
            self.sig_editor_ui(&ctx);
        }
        if !self.shot_skip_chrome {
            self.toast_ui(&ctx);
        }
        // 本帧渲染完后再请求帧缓冲截图(eFrame 在本帧绘制末端读像素,含透明通道)。
        // 注意:任务是在本帧的 UI 里发起的,本帧开头的旗标还是旧的——底图会露出来;
        // 等旗标生效的那一帧(skip_backdrop=true)再请求。chrome 已按"任务进行中"
        // 全程隐藏,无论捕获落在哪一帧都不会带界面;debug 模式除外。
        if self.shot_phase == ShotPhase::NeedFrame {
            if let Some(job) = self.shot_job {
                // 旗标生效判定:任务首个完整帧起 skip_chrome 为真(Save/Copy/OcrInk 通用),
                // OcrInk 的底图旗标(skip_backdrop)同帧生效,无需单独判
                let flags_ready = self.debug_shot || self.shot_skip_chrome;
                if flags_ready {
                    let slot = self.shot_slot.clone();
                    let ctx2 = ctx.clone();
                    ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(
                        move |image| {
                            if let Ok(mut s) = slot.lock() {
                                *s = Some((job, image));
                            }
                            ctx2.request_repaint();
                        },
                    )));
                    self.shot_phase = ShotPhase::Sent;
                    self.shot_sent_wait = 0;
                } else {
                    // 旗标尚未生效:再来一帧
                    ctx.request_repaint();
                }
            } else {
                self.shot_phase = ShotPhase::Idle;
            }
        } else if self.shot_phase == ShotPhase::Sent {
            // 窗口尺寸变化等情况下截图请求可能被吞:超时后重新请求
            self.shot_sent_wait += 1;
            ctx.request_repaint();
            if self.shot_sent_wait > 30 {
                self.shot_phase = ShotPhase::NeedFrame;
                self.shot_sent_wait = 0;
            }
        }
        // 去背:覆盖层已隐藏若干帧且画面稳定,此时抓屏不会抓到选框/标注
        if let Some(started) = self.debak_started {
            ctx.request_repaint();
            self.debak_frames = self.debak_frames.saturating_sub(1);
            let settled = self.debak_frames == 0
                && started.elapsed() >= Duration::from_millis(200);
            if settled {
                self.debak_started = None;
                let result = self.apply_debak_now(&ctx);
                self.set_toast(result);
            }
        }
        // 帧末光标修正:工具条等 Window 内部的 hover 光标只应在 Window 上生效。
        // 只在标注层做;待机面板若也被覆盖,按钮上的正常箭头会被改成十字。
        if self.mode == Mode::Active {
            self.post_ui_cursor_fix(&ctx);
        }
    }

    // 透明窗:清屏必须全透明,否则整屏会蒙一层 eframe 默认的半透明黑
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Color32::TRANSPARENT.to_normalized_gamma_f32()
    }
}

/// 关掉窗口显示/隐藏时的 DWM 过渡动画。
/// Windows 默认会给隐藏的窗口做一段淡出,BitBlt 会拍到淡出中的面板残影;
/// 关掉后 Hide 立即生效,进入标注前抓的底图里才没有待机面板。
fn disable_transitions(hwnd: HWND) {
    let on = windows::core::BOOL(1);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &on as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<windows::core::BOOL>() as u32,
        );
    }
}

/// egui 默认字体没有 CJK 字形,从系统字体目录加载一个中文字体做回退
fn load_cjk_font(ctx: &Context) {
    let candidates = [
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\Deng.ttf",
        r"C:\Windows\Fonts\msyh.ttc",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut defs = FontDefinitions::default();
            defs.font_data
                .insert("cjk".into(), std::sync::Arc::new(FontData::from_owned(bytes)));
            if let Some(fam) = defs.families.get_mut(&FontFamily::Proportional) {
                fam.push("cjk".into());
            }
            if let Some(fam) = defs.families.get_mut(&FontFamily::Monospace) {
                fam.push("cjk".into());
            }
            ctx.set_fonts(defs);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一张"像截图"的测试图:渐变底 + 若干色块 + 一条深色细线(文字近似)
    fn test_shot(w: i32, h: i32) -> capture::Shot {
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                rgba[i] = (40 + (x * 120 / w)) as u8;
                rgba[i + 1] = (60 + (y * 100 / h)) as u8;
                rgba[i + 2] = (200 - (x * 90 / w)) as u8;
                rgba[i + 3] = 255;
            }
        }
        for (bx, by, bw, bh, c) in [
            (20, 30, 300, 120, [250u8, 250, 250]),
            (400, 200, 260, 90, [240, 240, 240]),
            (60, 400, 600, 40, [30, 30, 30]),
        ] {
            for y in by..(by + bh).min(h) {
                for x in bx..(bx + bw).min(w) {
                    let i = ((y * w + x) * 4) as usize;
                    rgba[i..i + 3].copy_from_slice(&c);
                }
            }
        }
        capture::Shot { width: w, height: h, rgba }
    }

    fn size_of(shot: &capture::Shot, set: ShotSettings) -> usize {
        let (ext, bytes) = encode_shot(shot, set).expect("编码失败");
        assert!(!bytes.is_empty());
        assert!(ext == "webp" || ext == "png");
        bytes.len()
    }

    fn webp(quality: u8, lossless: bool) -> ShotSettings {
        ShotSettings { format: ShotFormat::Webp, quality, lossless }
    }

    #[test]
    fn webp_output_has_riff_container() {
        let shot = test_shot(320, 240);
        let (ext, bytes) = encode_shot(&shot, webp(85, false)).unwrap();
        assert_eq!(ext, "webp");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WEBP");
    }

    #[test]
    fn lossy_webp_beats_png() {
        let shot = test_shot(800, 600);
        let png = size_of(&shot, ShotSettings { format: ShotFormat::Png, quality: 85, lossless: false });
        let lossy = size_of(&shot, webp(85, false));
        assert!(lossy < png, "有损 WebP({lossy}) 应小于 PNG({png})");
    }

    #[test]
    fn lossless_webp_beats_png() {
        let shot = test_shot(800, 600);
        let png = size_of(&shot, ShotSettings { format: ShotFormat::Png, quality: 85, lossless: false });
        let lossless = size_of(&shot, webp(85, true));
        assert!(lossless < png, "无损 WebP({lossless}) 应小于 PNG({png})");
    }

    #[test]
    fn lower_quality_means_smaller_file() {
        let shot = test_shot(800, 600);
        let low = size_of(&shot, webp(30, false));
        let high = size_of(&shot, webp(95, false));
        assert!(low < high, "清晰度 30({low}) 应小于 95({high})");
    }

    #[test]
    fn human_size_reads_in_kb_and_mb() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(3 * 1024 * 1024), "3.00 MB");
    }

    // ---------- 升级:面板版本行 / 托盘提示 ----------

    use crate::update::UpdateInfo;

    fn info(version: &str) -> UpdateInfo {
        UpdateInfo { version: version.to_string(), zip_url: String::new() }
    }

    fn progress(phase: download::Phase, received: u64, total: u64) -> download::Progress {
        download::Progress { phase, received, total, error: None }
    }

    /// 初始/上次残留的下载状态是 Done:只要还没发现新版本,版本行就只有版本号
    #[test]
    fn status_line_shows_plain_version_until_update_found() {
        let stale = progress(download::Phase::Done, 8, 8);
        assert_eq!(status_line(&UiState::Idle, &stale, None), StatusLine::Version);
        assert_eq!(status_line(&UiState::Checking, &stale, None), StatusLine::Version);
        assert_eq!(status_line(&UiState::UpToDate, &stale, None), StatusLine::Version);
        // Ready(等回到待机自动重启)只存在一帧,不单独表现
        assert_eq!(status_line(&UiState::Ready(info("v0.3.5")), &stale, None), StatusLine::Version);
    }

    /// 发现新版本 → ↑;点了开始下载 → 进度;取消 → ↑ 回来
    #[test]
    fn status_line_exposes_arrow_then_progress() {
        let upd = UiState::Available(info("v0.3.5"));
        let arrow = StatusLine::Upgrade("v0.3.5".into());
        // 残留的 Done 不是这次下载的:仍是待点击的 ↑
        assert_eq!(status_line(&upd, &progress(download::Phase::Done, 8, 8), None), arrow);
        assert_eq!(status_line(&upd, &progress(download::Phase::Cancelled, 0, 0), None), arrow);
        let connecting = StatusLine::Downloading("v0.3.5".into(), None);
        assert_eq!(status_line(&upd, &progress(download::Phase::Connecting, 0, 0), None), connecting);
        let half = progress(download::Phase::Downloading, 4_000_000, 8_000_000);
        assert_eq!(status_line(&upd, &half, None), StatusLine::Downloading("v0.3.5".into(), Some(50)));
        // 总长未知(还没收到 Content-Length):只转圈,不显示百分比
        let unknown = progress(download::Phase::Downloading, 123, 0);
        assert_eq!(status_line(&upd, &unknown, None), connecting);
    }

    /// 失败要能在面板上看见(待机态 toast 画在面板外,看不见);重启后的确认优先
    #[test]
    fn status_line_failure_and_post_restart_note() {
        let failed = UiState::Failed("boom".into());
        let stale = progress(download::Phase::Failed, 0, 0);
        assert_eq!(status_line(&failed, &stale, None), StatusLine::Failed("boom".into()));
        // 重启后的确认文案优先于一切:哪怕紧接着的自动检查已经有了结果
        let note = Some("已升级到 v0.3.5");
        assert_eq!(
            status_line(&UiState::UpToDate, &stale, note),
            StatusLine::Updated("已升级到 v0.3.5".into())
        );
    }

    #[test]
    fn tray_tooltip_carries_version_and_update_hint() {
        let tr = Lang::Zh.strings();
        assert_eq!(tray_tooltip_text("0.3.4", None, tr), "PointToFix v0.3.4");
        assert_eq!(
            tray_tooltip_text("0.3.4", Some("v0.3.5"), tr),
            "PointToFix v0.3.4 · 有新版本 v0.3.5"
        );
    }
}
