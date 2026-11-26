//! 界面文案国际化:中文 / English / Deutsch / 日本語。
//!
//! 所有用户可见文案集中在 `Strings` 里,`Lang::strings()` 按当前语言返回静态表。
//! 带 `{}` 的模板用 [`fill`] 顺序填充参数。

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Zh,
    En,
    De,
    Ja,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::Zh, Lang::En, Lang::De, Lang::Ja];

    /// 语言自身的名称(语言选择器里使用,不随当前语言变化)
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Zh => "中文",
            Lang::En => "English",
            Lang::De => "Deutsch",
            Lang::Ja => "日本語",
        }
    }

    /// 持久化到 ui.txt 的短代码
    pub fn code(self) -> &'static str {
        match self {
            Lang::Zh => "zh",
            Lang::En => "en",
            Lang::De => "de",
            Lang::Ja => "ja",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        match code {
            "zh" => Some(Lang::Zh),
            "en" => Some(Lang::En),
            "de" => Some(Lang::De),
            "ja" => Some(Lang::Ja),
            _ => None,
        }
    }

    /// 首次启动跟随系统 UI 语言;不在四种语言内时用英语
    pub fn detect() -> Lang {
        // GetUserDefaultUILanguage 返回 LANGID,低 10 位是主语言 ID
        let primary = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() } as u32 & 0x3FF;
        match primary {
            0x04 => Lang::Zh, // LANG_CHINESE
            0x07 => Lang::De, // LANG_GERMAN
            0x11 => Lang::Ja, // LANG_JAPANESE
            _ => Lang::En,
        }
    }

    pub fn strings(self) -> &'static Strings {
        match self {
            Lang::Zh => &ZH,
            Lang::En => &EN,
            Lang::De => &DE,
            Lang::Ja => &JA,
        }
    }
}

/// 依次把模板里的 `{}` 替换成参数(多余的参数忽略)
pub fn fill(template: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    for arg in args {
        match rest.find("{}") {
            Some(i) => {
                out.push_str(&rest[..i]);
                out.push_str(arg);
                rest = &rest[i + 2..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

pub struct Strings {
    // 待机面板
    pub start_annotate: &'static str,
    pub exit_program_tip: &'static str,

    // 工具条
    pub done: &'static str,
    /// 模板,含一个 `{}`(笔宽像素值)
    pub pen_width_tip: &'static str,
    pub tool_pen: &'static str,
    pub tool_eraser: &'static str,
    pub tool_line: &'static str,
    pub tool_arrow: &'static str,
    pub tool_rect: &'static str,
    pub tool_rect_filled: &'static str,
    pub tool_ellipse: &'static str,
    pub tool_ellipse_filled: &'static str,
    pub tool_double_arrow: &'static str,
    pub tool_text: &'static str,
    pub tool_check_stamp: &'static str,
    pub tool_cross_stamp: &'static str,
    pub tool_time_stamp: &'static str,
    pub tool_signature: &'static str,
    pub tool_hand_signature: &'static str,
    pub tool_gallery: &'static str,
    pub tool_ocr: &'static str,
    pub tool_region: &'static str,
    pub tool_debak: &'static str,
    pub tool_zoom_in: &'static str,
    pub tool_zoom_out: &'static str,
    pub tool_undo: &'static str,
    pub tool_clear_all: &'static str,
    pub tool_save: &'static str,
    pub tool_copy: &'static str,
    pub tool_settings: &'static str,
    pub color_opaque_tip: &'static str,
    pub color_transparent_tip: &'static str,

    // 签名章
    pub signature_heading: &'static str,
    pub signature_label: &'static str,
    pub signature_empty_tip: &'static str,

    // 提示 / 错误
    pub region_selected: &'static str,
    pub select_region_first: &'static str,
    pub select_region_first_zoom: &'static str,
    pub debak_restored: &'static str,
    pub debak_applied: &'static str,
    /// 模板,含一个 `{}`(保存路径)
    pub saved_tip: &'static str,
    pub copied_tip: &'static str,
    /// 模板,含一个 `{}`(错误详情)
    pub failed_tip: &'static str,
    pub region_prefix: &'static str,

    // 托盘
    pub tray_show: &'static str,
    pub tray_exit: &'static str,

    // 画廊
    pub gallery_title: &'static str,
    pub gallery_search_hint: &'static str,
    pub gallery_empty: &'static str,
    pub gallery_no_result: &'static str,
    pub gallery_no_ocr: &'static str,
    pub gallery_ocr_title: &'static str,
    pub gallery_missing_file: &'static str,
    pub gallery_viewer_hint: &'static str,
    pub gallery_copy_image: &'static str,
    pub gallery_copy_text: &'static str,
    pub gallery_delete: &'static str,
    pub gallery_open_folder: &'static str,
    pub gallery_deleted: &'static str,
    /// 画廊"识别文字"按钮:补识别选中图(优先标注侧车)
    pub gallery_ocr_btn: &'static str,
    /// 识别进行中的按钮文案与右栏提示
    pub gallery_ocr_running: &'static str,
    /// 识别成功写库后的 toast
    pub gallery_ocr_saved: &'static str,
    /// 旧图没有标注侧车,回退识别整张图的说明
    pub gallery_ocr_fallback: &'static str,
    /// 模板,含一个 `{}`(条数)
    pub gallery_count: &'static str,

    // OCR
    pub ocr_title: &'static str,
    pub ocr_running: &'static str,
    pub ocr_none: &'static str,
    /// 空画布点 OCR 时的提示
    pub ocr_empty: &'static str,
    pub ocr_copy_all: &'static str,
    pub ocr_copied: &'static str,
    pub ocr_missing_once: &'static str,
    /// 模板,含一个 `{}`(错误详情)
    pub ocr_failed: &'static str,
    pub ocr_heading: &'static str,
    /// 模板,含一个 `{}`(文件名)
    pub ocr_det_found: &'static str,
    pub ocr_det_missing: &'static str,
    /// 模板,含一个 `{}`(文件名)
    pub ocr_rec_found: &'static str,
    pub ocr_rec_missing: &'static str,
    /// 模板,含一个 `{}`(文件名)
    pub ocr_dict_found: &'static str,
    pub ocr_dict_missing: &'static str,

    // 模型下载
    pub dl_heading: &'static str,
    pub dl_source_label: &'static str,
    pub dl_source_ms: &'static str,
    pub dl_source_hf: &'static str,
    pub dl_download: &'static str,
    pub dl_cancel: &'static str,
    pub dl_connecting: &'static str,
    /// 模板,含一个 `{}`(文件名)
    pub dl_done: &'static str,
    /// 模板,含一个 `{}`(错误)
    pub dl_failed: &'static str,
    pub dl_cancelled: &'static str,
    pub dl_ready: &'static str,
    pub dl_name_isnet: &'static str,
    pub dl_name_isnet32: &'static str,
    pub dl_name_ocr_det: &'static str,
    pub dl_name_ocr_rec: &'static str,
    pub dl_name_ocr_dict: &'static str,
    pub dl_dll_tip: &'static str,

    // 手绘签名
    pub sig_draw_btn: &'static str,
    pub sig_editor_title: &'static str,
    pub sig_hint: &'static str,
    pub sig_clear: &'static str,
    pub sig_save: &'static str,
    pub sig_cancel: &'static str,
    pub sig_missing: &'static str,
    pub sig_saved: &'static str,
    pub sig_empty: &'static str,

    // 设置窗口
    pub settings_title: &'static str,
    pub language_label: &'static str,
    pub shot_heading: &'static str,
    pub format_label: &'static str,
    pub format_webp: &'static str,
    pub format_png: &'static str,
    pub quality_label: &'static str,
    pub quality_tip: &'static str,
    pub lossless_checkbox: &'static str,
    pub bg_heading: &'static str,
    pub bg_method_label: &'static str,
    pub bg_method_auto: &'static str,
    pub bg_method_keying: &'static str,
    pub bg_method_isnet: &'static str,
    /// 模板,含一个 `{}`(模型文件名)
    /// 模板,含一个 `{}`(模型文件名)
    pub bg_model_found: &'static str,
    pub bg_model_missing: &'static str,
    pub bg_runtime_found: &'static str,
    pub bg_runtime_missing: &'static str,
    pub bg_model_tip: &'static str,
    pub bg_dark_light_checkbox: &'static str,
    pub debak_processing: &'static str,
    /// 模板,含一个 `{}`(失败原因)
    pub debak_ai_fallback: &'static str,
    pub about_heading: &'static str,
    pub app_desc: &'static str,
    pub shortcuts: &'static str,
    pub tips: &'static str,
    pub debug_checkbox: &'static str,
    pub close: &'static str,

    // 应用内升级(待机面板底部的版本行 + 设置 → 关于)
    pub upd_check_btn: &'static str,
    pub upd_checking: &'static str,
    pub upd_uptodate: &'static str,
    /// 模板,含一个 `{}`(新版本号)
    pub upd_new_found: &'static str,
    /// 一键升级:点了就下载,回到待机自动替换重启(不再分「下载」「重启」两步)
    pub upd_download_btn: &'static str,
    /// 升级包已就绪但人还在标注:回到待机后自动重启升级
    pub upd_ready: &'static str,
    pub upd_apply_btn: &'static str,
    /// 悬停提示:一键升级做什么
    pub upd_apply_tip: &'static str,
    /// 模板,含一个 `{}`(新版本号;自动检查发现新版本时弹 toast)
    pub upd_toast_new: &'static str,
    /// 模板,含一个 `{}`(失败原因)
    pub upd_failed: &'static str,
    /// 待机面板 ↑ 的悬停提示;模板,含一个 `{}`(新版本号)
    pub upd_arrow_tip: &'static str,
    /// 待机面板 ↑ 下载中的悬停提示
    pub upd_downloading_tip: &'static str,
    /// 待机面板版本行:升级失败(点击重新检查)。面板只有 132pt 宽,各语言都要短
    pub upd_retry: &'static str,
    /// 升级重启完成后版本行上的确认;模板,含一个 `{}`(当前版本号)
    pub upd_done: &'static str,
    /// 托盘悬停提示的后缀;模板,含一个 `{}`(新版本号)
    pub upd_tray_new: &'static str,

    // 截屏错误
    pub err_invalid_region: &'static str,
    pub err_getdc: &'static str,
    pub err_bitblt: &'static str,
}

static ZH: Strings = Strings {
    start_annotate: "开始标注",
    exit_program_tip: "退出程序",

    done: "完成",
    pen_width_tip: "笔宽 {}px",
    tool_pen: "画笔",
    tool_eraser: "橡皮擦:圆形笔刷,只擦圈内内容",
    tool_line: "直线",
    tool_arrow: "箭头",
    tool_rect: "框",
    tool_rect_filled: "实框",
    tool_ellipse: "圆",
    tool_ellipse_filled: "实圆",
    tool_double_arrow: "双箭头",
    tool_text: "文字",
    tool_check_stamp: "打勾符号(点画布盖章)",
    tool_cross_stamp: "打叉符号(点画布盖章)",
    tool_time_stamp: "时间章(点画布盖章:日期+整点)",
    tool_signature: "签名章(点画布盖章,文字在设置里改)",
    tool_hand_signature: "手绘签名章(点画布盖章;模板在设置里绘制)",
    tool_gallery: "画廊(Ctrl+G):浏览 / 搜索已保存的截图",
    tool_ocr: "识别标注文字(只认画上去的内容)",
    tool_region: "框选区域 (Ctrl+R):存图/复制只作用于选区",
    tool_debak: "选区去背(键控或 ISNet ONNX,背景变白);再点一次还原 (Ctrl+D)",
    tool_zoom_in: "放大选框区域(+:×2/4/8/10)",
    tool_zoom_out: "缩小选框区域(−)",
    tool_undo: "撤销 (Ctrl+Z)",
    tool_clear_all: "清空全部",
    tool_save: "保存 (Ctrl+S):有选区时只存选区",
    tool_copy: "复制 (Ctrl+C):有选区时只复制选区",
    tool_settings: "设置 (Ctrl+I)",
    color_opaque_tip: "不透明色",
    color_transparent_tip: "透明色(马克笔,所有工具生效)",
    signature_heading: "签名章",
    signature_label: "签名文字",
    signature_empty_tip: "先在设置(Ctrl+I)里填写签名文字",

    region_selected: "已框选区域:「存图/复制」只作用于该区域;+/− 可放大缩小;Esc 取消选区",
    select_region_first: "先框选一个区域(Ctrl+R)",
    select_region_first_zoom: "先框选一个区域(Ctrl+R),+/− 才能放大缩小",
    debak_restored: "已还原选区原图",
    debak_applied: "选区背景已变白;「存图/复制」将使用处理后的画面",
    saved_tip: "已保存:{}",
    copied_tip: "已复制到剪贴板(含墨迹)",
    failed_tip: "失败:{}",
    region_prefix: "[选区] ",

    tray_show: "显示主面板",
    tray_exit: "退出",

    gallery_title: "画廊",
    gallery_search_hint: "搜索 OCR 文本或来源软件…",
    gallery_empty: "还没有保存过截图:标注后 Ctrl+S 保存即可",
    gallery_no_result: "没有匹配的截图",
    gallery_no_ocr: "(未识别到文本)",
    gallery_ocr_title: "识别文本",
    gallery_missing_file: "文件不存在",
    gallery_viewer_hint: "Esc 或点击任意处关闭",
    gallery_copy_image: "复制图片",
    gallery_copy_text: "复制文本(带序号)",
    gallery_delete: "删除(回收站)",
    gallery_open_folder: "打开位置",
    gallery_deleted: "已移入回收站",
    gallery_ocr_btn: "识别文字",
    gallery_ocr_running: "识别中…",
    gallery_ocr_saved: "已识别并保存到数据库",
    gallery_ocr_fallback: "此图未存标注层(旧版本保存),已改为识别整张图",
    gallery_count: "{} 张",

    ocr_title: "OCR 识别结果",
    ocr_running: "正在识别文字…",
    ocr_none: "未识别到文字",
    ocr_empty: "画布上没有标注内容",
    ocr_copy_all: "复制全部文本",
    ocr_copied: "已复制文本",
    ocr_missing_once: "未找到 OCR 模型,无法识别文字;可在设置(Ctrl+I)里下载",
    ocr_failed: "OCR 失败:{}",
    ocr_heading: "OCR 文字识别(PP-OCRv5 Mobile,本地推理)",
    ocr_det_found: "检测模型:{}",
    ocr_det_missing: "检测模型:未找到",
    ocr_rec_found: "识别模型:{}",
    ocr_rec_missing: "识别模型:未找到",
    ocr_dict_found: "词典:{}",
    ocr_dict_missing: "词典:未找到",

    dl_heading: "模型下载(保存到 %APPDATA%\\pointtofix\\models)",
    dl_source_label: "来源",
    dl_source_ms: "魔搭(直连)",
    dl_source_hf: "HuggingFace",
    dl_download: "下载",
    dl_cancel: "取消",
    dl_connecting: "连接中…",
    dl_done: "已下载:{}",
    dl_failed: "下载失败:{}",
    dl_cancelled: "已取消下载",
    dl_ready: "已就绪",
    dl_name_isnet: "ISNet 去背 fp16(约 88 MB)",
    dl_name_isnet32: "ISNet 去背 fp32(约 176 MB)",
    dl_name_ocr_det: "OCR 检测 det(约 5 MB)",
    dl_name_ocr_rec: "OCR 识别 rec(约 16 MB)",
    dl_name_ocr_dict: "OCR 词典(约 0.2 MB)",
    dl_dll_tip: "onnxruntime.dll 已内置在 exe 里:磁盘各处都没有时自动释放到 %APPDATA%\\pointtofix\\runtime;全新 clone 缺 models\\onnxruntime.dll 时用 scripts/fetch_isnet.py 获取后重新构建",

    sig_draw_btn: "手绘签名…",
    sig_editor_title: "手绘签名",
    sig_hint: "按住鼠标在框内签名",
    sig_clear: "清除",
    sig_save: "保存",
    sig_cancel: "取消",
    sig_missing: "还没有手绘签名模板:请先在设置(Ctrl+I)里绘制",
    sig_saved: "手绘签名已保存",
    sig_empty: "签名是空的:先画几笔再保存",

    settings_title: "设置",
    language_label: "语言",
    shot_heading: "截图保存",
    format_label: "格式",
    format_webp: "WebP(推荐:同样画质体积更小)",
    format_png: "PNG(兼容性最好)",
    quality_label: "清晰度",
    quality_tip: "清晰度 1–100:越高越清晰、文件越大;勾选「无损」则与原始画面完全一致(体积仍小于 PNG)",
    lossless_checkbox: "无损压缩",
    bg_heading: "选区去背",
    bg_method_label: "方式",
    bg_method_auto: "自动(键控优先,复杂背景用 ISNet)",
    bg_method_keying: "键控(快速,无需模型)",
    bg_method_isnet: "ISNet 模型(更准,较慢)",
    bg_model_found: "本地模型:{}",
    bg_model_missing: "本地模型:未找到(本地去背需要)",
    bg_runtime_found: "推理库:onnxruntime.dll 已就绪",
    bg_runtime_missing: "未找到 onnxruntime.dll(本地 ISNet 去背与 OCR 不可用)",
    bg_model_tip: "ISNet 去背与 OCR 全部在进程内本地推理,模型随程序退出释放。去背推荐 isnet-general-use-fp16.onnx(约 88 MB,画质≈fp32、速度快一倍),也可用 fp32 或 int8 量化版(约 44 MB);OCR 需要 PP-OCRv5 det/rec 与词典。模型和 onnxruntime.dll 一起放到程序目录、models 子目录或 %APPDATA%\\pointtofix\\models。Matting 关闭(仅使用模型遮罩,不做 alpha matting);细线/表格线较多的图建议用键控或自动",
    bg_dark_light_checkbox: "浅色前景转黑(仅键控;白底更易读)",
    debak_processing: "正在去背,请稍候…",
    debak_ai_fallback: "ISNet 不可用,已改用键控去背:{}",
    about_heading: "关于",
    app_desc: "屏幕标注工具 · Rust 重写版(行为参考 Pointofix)",
    shortcuts: "快捷键:Esc 分级取消/退出,Ctrl+R 框选,Ctrl+S 保存,Ctrl+C 复制,Ctrl+D 选区去背,Ctrl+Z 撤销,Ctrl+Y 重做,Ctrl+M 放大镜,Ctrl+G 画廊,Ctrl+I 设置",
    tips: "提示:左列色不透明、右列色透明(马克笔);Shift 约束直线 45°、矩形正方、椭圆正圆;+/− 放大/缩小选框区域;选区会保留到下次启动",
    debug_checkbox: "调试模式:截图包含工具栏",
    close: "关闭",
    upd_check_btn: "检查更新",
    upd_checking: "正在检查更新…",
    upd_uptodate: "已是最新版本",
    upd_new_found: "发现新版本 {}",
    upd_download_btn: "立即升级",
    upd_ready: "升级包已就绪,回到待机后自动重启升级",
    upd_apply_btn: "立即升级并重启",
    upd_apply_tip: "自动替换程序文件并重启,无需手动操作",
    upd_toast_new: "发现新版本 {},点击待机面板上的 ↑ 一键升级",
    upd_failed: "升级失败:{}",
    upd_arrow_tip: "升级到 {}(自动下载并重启)",
    upd_downloading_tip: "正在下载升级包…",
    upd_retry: "升级失败,点击重试",
    upd_done: "已升级到 {}",
    upd_tray_new: "有新版本 {}",

    err_invalid_region: "无效区域",
    err_getdc: "GetDC 失败",
    err_bitblt: "BitBlt/GetDIBits 失败",
};

static EN: Strings = Strings {
    start_annotate: "Start",
    exit_program_tip: "Quit application",

    done: "Done",
    pen_width_tip: "Pen width {}px",
    tool_pen: "Pen",
    tool_eraser: "Eraser: round brush, erases only inside the circle",
    tool_line: "Line",
    tool_arrow: "Arrow",
    tool_rect: "Rectangle",
    tool_rect_filled: "Filled rectangle",
    tool_ellipse: "Ellipse",
    tool_ellipse_filled: "Filled ellipse",
    tool_double_arrow: "Double arrow",
    tool_text: "Text",
    tool_check_stamp: "Check mark (click the canvas to stamp)",
    tool_cross_stamp: "Cross mark (click the canvas to stamp)",
    tool_time_stamp: "Time stamp (click canvas: date + hour)",
    tool_signature: "Signature stamp (click canvas; edit text in Settings)",
    tool_hand_signature: "Hand-drawn signature stamp (click canvas; draw the template in Settings)",
    tool_gallery: "Gallery (Ctrl+G): browse / search saved shots",
    tool_ocr: "Recognize annotations (drawn content only)",
    tool_region: "Select region (Ctrl+R): save/copy only this area",
    tool_debak: "Remove selection background (keying or ISNet ONNX); click again to restore (Ctrl+D)",
    tool_zoom_in: "Zoom into the selection (+: ×2/4/8/10)",
    tool_zoom_out: "Zoom out of the selection (−)",
    tool_undo: "Undo (Ctrl+Z)",
    tool_clear_all: "Clear all",
    tool_save: "Save (Ctrl+S): selection only if one is set",
    tool_copy: "Copy (Ctrl+C): selection only if one is set",
    tool_settings: "Settings (Ctrl+I)",
    color_opaque_tip: "Opaque color",
    color_transparent_tip: "Transparent color (marker, applies to all tools)",
    signature_heading: "Signature stamp",
    signature_label: "Signature text",
    signature_empty_tip: "Set your signature text in Settings (Ctrl+I) first",

    region_selected: "Region selected: Save/Copy apply to this area only; +/− zooms; Esc clears the selection",
    select_region_first: "Select a region first (Ctrl+R)",
    select_region_first_zoom: "Select a region first (Ctrl+R), then zoom with +/−",
    debak_restored: "Selection restored to the original image",
    debak_applied: "Selection background is now white; Save/Copy will use the processed image",
    saved_tip: "Saved: {}",
    copied_tip: "Copied to clipboard (with annotations)",
    failed_tip: "Failed: {}",
    region_prefix: "[Selection] ",

    tray_show: "Show panel",
    tray_exit: "Exit",

    gallery_title: "Gallery",
    gallery_search_hint: "Search OCR text or source app…",
    gallery_empty: "No saved shots yet: press Ctrl+S after annotating",
    gallery_no_result: "No matching shots",
    gallery_no_ocr: "(no OCR text)",
    gallery_ocr_title: "Recognized text",
    gallery_missing_file: "file missing",
    gallery_viewer_hint: "Esc or click anywhere to close",
    gallery_copy_image: "Copy image",
    gallery_copy_text: "Copy text (numbered)",
    gallery_delete: "Delete (trash)",
    gallery_open_folder: "Show in folder",
    gallery_deleted: "Moved to the recycle bin",
    gallery_ocr_btn: "Recognize text",
    gallery_ocr_running: "Recognizing…",
    gallery_ocr_saved: "Recognized and saved to database",
    gallery_ocr_fallback: "No annotation layer stored (saved by an older version); recognizing the full image instead",
    gallery_count: "{} items",

    ocr_title: "OCR result",
    ocr_running: "Recognizing text…",
    ocr_none: "No text recognized",
    ocr_empty: "No annotations on the canvas",
    ocr_copy_all: "Copy all text",
    ocr_copied: "Text copied",
    ocr_missing_once: "OCR models not found; download them in Settings (Ctrl+I)",
    ocr_failed: "OCR failed: {}",
    ocr_heading: "OCR text recognition (PP-OCRv5 Mobile, local)",
    ocr_det_found: "Detection model: {}",
    ocr_det_missing: "Detection model: not found",
    ocr_rec_found: "Recognition model: {}",
    ocr_rec_missing: "Recognition model: not found",
    ocr_dict_found: "Dictionary: {}",
    ocr_dict_missing: "Dictionary: not found",

    dl_heading: "Model downloads (saved to %APPDATA%\\pointtofix\\models)",
    dl_source_label: "Source",
    dl_source_ms: "ModelScope (direct)",
    dl_source_hf: "HuggingFace",
    dl_download: "Download",
    dl_cancel: "Cancel",
    dl_connecting: "Connecting…",
    dl_done: "Downloaded: {}",
    dl_failed: "Download failed: {}",
    dl_cancelled: "Download cancelled",
    dl_ready: "Ready",
    dl_name_isnet: "ISNet bg removal fp16 (~88 MB)",
    dl_name_isnet32: "ISNet bg removal fp32 (~176 MB)",
    dl_name_ocr_det: "OCR detection det (~5 MB)",
    dl_name_ocr_rec: "OCR recognition rec (~16 MB)",
    dl_name_ocr_dict: "OCR dictionary (~0.2 MB)",
    dl_dll_tip: "onnxruntime.dll is embedded in the exe: extracted to %APPDATA%\\pointtofix\\runtime when absent on disk; for a fresh clone without models\\onnxruntime.dll, fetch it via scripts/fetch_isnet.py and rebuild",

    sig_draw_btn: "Draw signature…",
    sig_editor_title: "Draw signature",
    sig_hint: "Hold the mouse and sign inside the box",
    sig_clear: "Clear",
    sig_save: "Save",
    sig_cancel: "Cancel",
    sig_missing: "No signature template yet: draw one in Settings (Ctrl+I) first",
    sig_saved: "Signature saved",
    sig_empty: "Signature is empty: draw a few strokes first",

    settings_title: "Settings",
    language_label: "Language",
    shot_heading: "Screenshots",
    format_label: "Format",
    format_webp: "WebP (recommended: same quality, smaller files)",
    format_png: "PNG (best compatibility)",
    quality_label: "Quality",
    quality_tip: "Quality 1–100: higher is sharper and larger. With \"Lossless\" the image stays pixel-identical (still smaller than PNG)",
    lossless_checkbox: "Lossless",
    bg_heading: "Selection background removal",
    bg_method_label: "Method",
    bg_method_auto: "Auto (keying first, ISNet for complex backgrounds)",
    bg_method_keying: "Keying (fast, no model)",
    bg_method_isnet: "ISNet model (better, slower)",
    bg_model_found: "Local model: {}",
    bg_model_missing: "Local model: not found (needed for local removal)",
    bg_runtime_found: "Runtime: onnxruntime.dll ready",
    bg_runtime_missing: "onnxruntime.dll not found (local ISNet removal and OCR unavailable)",
    bg_model_tip: "ISNet bg removal and OCR run entirely in-process locally; models are released when the app exits. Recommended for removal: isnet-general-use-fp16.onnx (~88 MB, fp32-level quality at twice the speed); fp32 or an int8 build (~44 MB) also work. OCR needs PP-OCRv5 det/rec and the dictionary. Put the models and onnxruntime.dll next to the app, in a models folder, or in %APPDATA%\\pointtofix\\models. Matting is off: only the model mask is used (no alpha matting). For line art/grids use Keying or Auto.",
    bg_dark_light_checkbox: "Darken light foreground (keying only; better on white)",
    debak_processing: "Removing background, please wait…",
    debak_ai_fallback: "ISNet unavailable; used keying instead: {}",
    about_heading: "About",
    app_desc: "Screen annotation tool · Rust rewrite (behavior modeled on Pointofix)",
    shortcuts: "Shortcuts: Esc cancels step by step / exits; Ctrl+R selects a region; Ctrl+S saves; Ctrl+C copies; Ctrl+D whitens the selection background; Ctrl+Z undoes; Ctrl+Y redoes; Ctrl+M magnifier; Ctrl+G gallery; Ctrl+I settings",
    tips: "Tips: left column is opaque, right column is transparent (marker); Shift constrains lines to 45°, rectangles to squares, ellipses to circles; +/− zooms the selected region; the selection is restored on next launch",
    debug_checkbox: "Debug mode: include the toolbar in screenshots",
    close: "Close",
    upd_check_btn: "Check for updates",
    upd_checking: "Checking for updates…",
    upd_uptodate: "Up to date",
    upd_new_found: "New version {} available",
    upd_download_btn: "Upgrade now",
    upd_ready: "Update package ready — restarts automatically once back in standby",
    upd_apply_btn: "Upgrade & restart",
    upd_apply_tip: "Automatically replaces the program file and restarts — no manual steps",
    upd_toast_new: "New version {} available — click ↑ on the panel to upgrade",
    upd_failed: "Update failed: {}",
    upd_arrow_tip: "Upgrade to {} (downloads and restarts automatically)",
    upd_downloading_tip: "Downloading update…",
    upd_retry: "Failed — retry",
    upd_done: "Updated to {}",
    upd_tray_new: "New version {} available",

    err_invalid_region: "Invalid region",
    err_getdc: "GetDC failed",
    err_bitblt: "BitBlt/GetDIBits failed",
};

static DE: Strings = Strings {
    start_annotate: "Starten",
    exit_program_tip: "Programm beenden",

    done: "Fertig",
    pen_width_tip: "Stiftbreite {}px",
    tool_pen: "Stift",
    tool_eraser: "Radierer: runder Pinsel, radiert nur innerhalb des Kreises",
    tool_line: "Linie",
    tool_arrow: "Pfeil",
    tool_rect: "Rechteck",
    tool_rect_filled: "Gefülltes Rechteck",
    tool_ellipse: "Ellipse",
    tool_ellipse_filled: "Gefüllte Ellipse",
    tool_double_arrow: "Doppelpfeil",
    tool_text: "Text",
    tool_check_stamp: "Häkchen (auf die Leinwand klicken zum Stempeln)",
    tool_cross_stamp: "Kreuz (auf die Leinwand klicken zum Stempeln)",
    tool_time_stamp: "Zeitstempel (Klick auf die Leinwand: Datum + volle Stunde)",
    tool_signature: "Signaturstempel (Klick auf die Leinwand; Text in den Einstellungen)",
    tool_hand_signature: "Gehandzeichneter Signaturstempel (Klick auf die Leinwand; Vorlage in den Einstellungen zeichnen)",
    tool_gallery: "Galerie (Strg+G): gespeicherte Screenshots ansehen / suchen",
    tool_ocr: "Anmerkungen erkennen (nur gezeichnete Inhalte)",
    tool_region: "Bereich auswählen (Strg+R): Speichern/Kopieren nur für diesen Bereich",
    tool_debak: "Hintergrund der Auswahl entfernen (Keying oder ISNet ONNX); erneut klicken zum Zurücksetzen (Strg+D)",
    tool_zoom_in: "Ausgewählten Bereich vergrößern (+: ×2/4/8/10)",
    tool_zoom_out: "Ausgewählten Bereich verkleinern (−)",
    tool_undo: "Rückgängig (Strg+Z)",
    tool_clear_all: "Alles löschen",
    tool_save: "Speichern (Strg+S): nur Auswahl, falls vorhanden",
    tool_copy: "Kopieren (Strg+C): nur Auswahl, falls vorhanden",
    tool_settings: "Einstellungen (Strg+I)",
    color_opaque_tip: "Deckende Farbe",
    color_transparent_tip: "Transparente Farbe (Marker, gilt für alle Werkzeuge)",
    signature_heading: "Signaturstempel",
    signature_label: "Signaturtext",
    signature_empty_tip: "Bitte zuerst in den Einstellungen (Strg+I) einen Signaturtext festlegen",

    region_selected: "Bereich ausgewählt: Speichern/Kopieren gilt nur für diesen Bereich; +/− zoomt; Esc hebt die Auswahl auf",
    select_region_first: "Zuerst einen Bereich auswählen (Strg+R)",
    select_region_first_zoom: "Zuerst einen Bereich auswählen (Strg+R), dann mit +/− zoomen",
    debak_restored: "Auswahl auf das Originalbild zurückgesetzt",
    debak_applied: "Der Hintergrund der Auswahl ist jetzt weiß; Speichern/Kopieren verwenden das bearbeitete Bild",
    saved_tip: "Gespeichert: {}",
    copied_tip: "In die Zwischenablage kopiert (mit Anmerkungen)",
    failed_tip: "Fehlgeschlagen: {}",
    region_prefix: "[Auswahl] ",

    tray_show: "Bedienfeld anzeigen",
    tray_exit: "Beenden",

    gallery_title: "Galerie",
    gallery_search_hint: "OCR-Text oder Quellanwendung suchen…",
    gallery_empty: "Noch keine gespeicherten Screenshots: nach dem Annotieren Strg+S",
    gallery_no_result: "Keine passenden Screenshots",
    gallery_no_ocr: "(kein OCR-Text)",
    gallery_ocr_title: "Erkannter Text",
    gallery_missing_file: "Datei fehlt",
    gallery_viewer_hint: "Esc oder klicken zum Schließen",
    gallery_copy_image: "Bild kopieren",
    gallery_copy_text: "Text kopieren (nummeriert)",
    gallery_delete: "Löschen (Papierkorb)",
    gallery_open_folder: "Im Ordner anzeigen",
    gallery_deleted: "In den Papierkorb verschoben",
    gallery_ocr_btn: "Text erkennen",
    gallery_ocr_running: "Erkenne…",
    gallery_ocr_saved: "Erkannt und in der Datenbank gespeichert",
    gallery_ocr_fallback: "Keine Anmerkungsebene gespeichert (ältere Version); stattdessen wird das gesamte Bild erkannt",
    gallery_count: "{} Einträge",

    ocr_title: "OCR-Ergebnis",
    ocr_running: "Text wird erkannt…",
    ocr_none: "Kein Text erkannt",
    ocr_empty: "Keine Anmerkungen auf der Leinwand",
    ocr_copy_all: "Ganzen Text kopieren",
    ocr_copied: "Text kopiert",
    ocr_missing_once: "OCR-Modelle nicht gefunden; in den Einstellungen (Strg+I) herunterladen",
    ocr_failed: "OCR fehlgeschlagen: {}",
    ocr_heading: "OCR-Texterkennung (PP-OCRv5 Mobile, lokal)",
    ocr_det_found: "Erkennungsmodell (det): {}",
    ocr_det_missing: "Erkennungsmodell (det): nicht gefunden",
    ocr_rec_found: "Texterkennungsmodell (rec): {}",
    ocr_rec_missing: "Texterkennungsmodell (rec): nicht gefunden",
    ocr_dict_found: "Wörterbuch: {}",
    ocr_dict_missing: "Wörterbuch: nicht gefunden",

    dl_heading: "Modell-Downloads (gespeichert in %APPDATA%\\pointtofix\\models)",
    dl_source_label: "Quelle",
    dl_source_ms: "ModelScope (direkt)",
    dl_source_hf: "HuggingFace",
    dl_download: "Herunterladen",
    dl_cancel: "Abbrechen",
    dl_connecting: "Verbinde…",
    dl_done: "Geladen: {}",
    dl_failed: "Download fehlgeschlagen: {}",
    dl_cancelled: "Download abgebrochen",
    dl_ready: "Bereit",
    dl_name_isnet: "ISNet-Freistellung fp16 (~88 MB)",
    dl_name_isnet32: "ISNet-Freistellung fp32 (~176 MB)",
    dl_name_ocr_det: "OCR det (~5 MB)",
    dl_name_ocr_rec: "OCR rec (~16 MB)",
    dl_name_ocr_dict: "OCR-Wörterbuch (~0,2 MB)",
    dl_dll_tip: "onnxruntime.dll ist in die exe eingebettet: wird bei Bedarf nach %APPDATA%\\pointtofix\\runtime extrahiert; bei frischem Clone ohne models\\onnxruntime.dll via scripts/fetch_isnet.py holen und neu bauen",

    sig_draw_btn: "Signatur zeichnen…",
    sig_editor_title: "Signatur zeichnen",
    sig_hint: "Maus gedrückt halten und im Rahmen signieren",
    sig_clear: "Löschen",
    sig_save: "Speichern",
    sig_cancel: "Abbrechen",
    sig_missing: "Noch keine Signaturvorlage: zuerst in den Einstellungen (Strg+I) zeichnen",
    sig_saved: "Signatur gespeichert",
    sig_empty: "Signatur ist leer: zuerst ein paar Striche zeichnen",

    settings_title: "Einstellungen",
    language_label: "Sprache",
    shot_heading: "Screenshots",
    format_label: "Format",
    format_webp: "WebP (empfohlen: gleiche Qualität, kleinere Dateien)",
    format_png: "PNG (beste Kompatibilität)",
    quality_label: "Qualität",
    quality_tip: "Qualität 1–100: höher = schärfer und größer. Mit \"Verlustfrei\" bleibt das Bild pixelgenau (dennoch kleiner als PNG)",
    lossless_checkbox: "Verlustfrei",
    bg_heading: "Auswahl-Hintergrund entfernen",
    bg_method_label: "Methode",
    bg_method_auto: "Auto (Keying zuerst, ISNet für komplexe Hintergründe)",
    bg_method_keying: "Keying (schnell, ohne Modell)",
    bg_method_isnet: "ISNet-Modell (genauer, langsamer)",
    bg_model_found: "Lokales Modell: {}",
    bg_model_missing: "Lokales Modell: nicht gefunden (für lokale Freistellung nötig)",
    bg_runtime_found: "Laufzeit: onnxruntime.dll bereit",
    bg_runtime_missing: "onnxruntime.dll nicht gefunden (lokale ISNet-Freistellung und OCR nicht verfügbar)",
    bg_model_tip: "ISNet-Freistellung und OCR laufen vollständig lokal im Prozess; Modelle werden beim Beenden freigegeben. Empfohlen für die Freistellung: isnet-general-use-fp16.onnx (~88 MB, fp32-Qualität bei doppelter Geschwindigkeit); auch fp32 oder eine int8-Version (~44 MB) funktionieren. OCR benötigt PP-OCRv5 det/rec und das Wörterbuch. Modelle und onnxruntime.dll neben die EXE, in einen models-Ordner oder nach %APPDATA%\\pointtofix\\models legen. Matting ist aus: nur die Modellmaske, kein Alpha-Matting. Für Linien/Gitter Keying oder Auto verwenden.",
    bg_dark_light_checkbox: "Helle Vordergrundfarben abdunkeln (nur Keying; besser auf Weiß)",
    debak_processing: "Hintergrund wird entfernt…",
    debak_ai_fallback: "ISNet nicht verfügbar; stattdessen Keying verwendet: {}",
    about_heading: "Über",
    app_desc: "Bildschirm-Annotationstool · Rust-Neuimplementierung (Verhalten angelehnt an Pointofix)",
    shortcuts: "Tastenkürzel: Esc bricht schrittweise ab/beendet; Strg+R wählt einen Bereich; Strg+S speichert; Strg+C kopiert; Strg+D färbt den Hintergrund der Auswahl weiß; Strg+Z rückgängig; Strg+Y wiederholen; Strg+M Lupe; Strg+G Galerie; Strg+I Einstellungen",
    tips: "Tipp: Linke Spalte deckend, rechte Spalte transparent (Marker); Umschalt erzwingt 45°-Linien, Quadrate und Kreise; +/− zoomt den ausgewählten Bereich; die Auswahl bleibt bis zum nächsten Start erhalten",
    debug_checkbox: "Debugmodus: Symbolleiste im Screenshot anzeigen",
    close: "Schließen",
    upd_check_btn: "Nach Updates suchen",
    upd_checking: "Suche nach Updates…",
    upd_uptodate: "Bereits neueste Version",
    upd_new_found: "Neue Version {} verfügbar",
    upd_download_btn: "Jetzt aktualisieren",
    upd_ready: "Update-Paket bereit — startet automatisch neu, sobald wieder im Standby-Modus",
    upd_apply_btn: "Aktualisieren & neu starten",
    upd_apply_tip: "Ersetzt die Programmdatei automatisch und startet neu — ganz ohne Handarbeit",
    upd_toast_new: "Neue Version {} verfügbar — zum Aktualisieren ↑ im Panel anklicken",
    upd_failed: "Update fehlgeschlagen: {}",
    upd_arrow_tip: "Auf {} aktualisieren (lädt herunter und startet automatisch neu)",
    upd_downloading_tip: "Update wird heruntergeladen…",
    upd_retry: "Update fehlgeschlagen",
    upd_done: "Update auf {}",
    upd_tray_new: "Neue Version {} verfügbar",

    err_invalid_region: "Ungültiger Bereich",
    err_getdc: "GetDC fehlgeschlagen",
    err_bitblt: "BitBlt/GetDIBits fehlgeschlagen",
};

static JA: Strings = Strings {
    start_annotate: "注釈開始",
    exit_program_tip: "アプリを終了",

    done: "完了",
    pen_width_tip: "ペン幅 {}px",
    tool_pen: "ペン",
    tool_eraser: "消しゴム:円形ブラシ、円内のみ消去",
    tool_line: "直線",
    tool_arrow: "矢印",
    tool_rect: "矩形",
    tool_rect_filled: "塗りつぶし矩形",
    tool_ellipse: "楕円",
    tool_ellipse_filled: "塗りつぶし楕円",
    tool_double_arrow: "両矢印",
    tool_text: "テキスト",
    tool_check_stamp: "チェックマーク(クリックでスタンプ)",
    tool_cross_stamp: "バツマーク(クリックでスタンプ)",
    tool_time_stamp: "タイムスタンプ(クリックで日付+時刻を押印)",
    tool_signature: "サイン印(クリックで押印、文字は設定で編集)",
    tool_hand_signature: "手描きサイン印(クリックで押印;テンプレートは設定で描画)",
    tool_gallery: "ギャラリー (Ctrl+G):保存したスクリーンショットの閲覧 / 検索",
    tool_ocr: "注釈テキストを認識(描いた内容のみ)",
    tool_region: "範囲選択 (Ctrl+R):保存/コピーは選択範囲のみ",
    tool_debak: "選択範囲の背景を除去(キーイングまたは ISNet ONNX);もう一度クリックで復元 (Ctrl+D)",
    tool_zoom_in: "選択範囲を拡大(+:×2/4/8/10)",
    tool_zoom_out: "選択範囲を縮小(−)",
    tool_undo: "元に戻す (Ctrl+Z)",
    tool_clear_all: "すべて消去",
    tool_save: "保存 (Ctrl+S):選択範囲があればその範囲のみ",
    tool_copy: "コピー (Ctrl+C):選択範囲があればその範囲のみ",
    tool_settings: "設定 (Ctrl+I)",
    color_opaque_tip: "不透明色",
    color_transparent_tip: "透明色(マーカー、全ツールに適用)",
    signature_heading: "サイン印",
    signature_label: "サイン文字",
    signature_empty_tip: "先に設定(Ctrl+I)でサイン文字を入力してください",

    region_selected: "範囲を選択しました:「保存/コピー」はこの範囲のみ対象;+/− で拡大縮小;Esc で選択解除",
    select_region_first: "先に範囲を選択してください (Ctrl+R)",
    select_region_first_zoom: "先に範囲を選択してください (Ctrl+R)。+/− で拡大縮小できます",
    debak_restored: "選択範囲を元の画像に戻しました",
    debak_applied: "選択範囲の背景を白くしました。「保存/コピー」は処理後の画像を使用します",
    saved_tip: "保存しました:{}",
    copied_tip: "クリップボードにコピーしました(注釈を含む)",
    failed_tip: "失敗:{}",
    region_prefix: "[選択範囲] ",

    tray_show: "パネルを表示",
    tray_exit: "終了",

    gallery_title: "ギャラリー",
    gallery_search_hint: "OCR テキストや元アプリを検索…",
    gallery_empty: "保存されたスクリーンショットはまだありません:注釈後に Ctrl+S",
    gallery_no_result: "一致するスクリーンショットはありません",
    gallery_no_ocr: "(OCR テキストなし)",
    gallery_ocr_title: "認識テキスト",
    gallery_missing_file: "ファイルが見つかりません",
    gallery_viewer_hint: "Esc またはクリックで閉じる",
    gallery_copy_image: "画像をコピー",
    gallery_copy_text: "テキストをコピー(番号付き)",
    gallery_delete: "削除(ごみ箱)",
    gallery_open_folder: "フォルダを表示",
    gallery_deleted: "ごみ箱へ移動しました",
    gallery_ocr_btn: "文字認識",
    gallery_ocr_running: "認識中…",
    gallery_ocr_saved: "認識してデータベースに保存しました",
    gallery_ocr_fallback: "注釈レイヤーが保存されていないため(旧バージョン)、画像全体を認識します",
    gallery_count: "{} 件",

    ocr_title: "OCR 結果",
    ocr_running: "テキストを認識中…",
    ocr_none: "テキストは認識されませんでした",
    ocr_empty: "キャンバスに注釈がありません",
    ocr_copy_all: "全テキストをコピー",
    ocr_copied: "テキストをコピーしました",
    ocr_missing_once: "OCR モデルが見つかりません。設定(Ctrl+I)からダウンロードできます",
    ocr_failed: "OCR に失敗:{}",
    ocr_heading: "OCR テキスト認識(PP-OCRv5 Mobile、ローカル)",
    ocr_det_found: "検出モデル:{}",
    ocr_det_missing: "検出モデル:未検出",
    ocr_rec_found: "認識モデル:{}",
    ocr_rec_missing: "認識モデル:未検出",
    ocr_dict_found: "辞書:{}",
    ocr_dict_missing: "辞書:未検出",

    dl_heading: "モデルのダウンロード(%APPDATA%\\pointtofix\\models に保存)",
    dl_source_label: "ソース",
    dl_source_ms: "ModelScope(直接接続)",
    dl_source_hf: "HuggingFace",
    dl_download: "ダウンロード",
    dl_cancel: "キャンセル",
    dl_connecting: "接続中…",
    dl_done: "ダウンロード完了:{}",
    dl_failed: "ダウンロード失敗:{}",
    dl_cancelled: "ダウンロードをキャンセルしました",
    dl_ready: "準備完了",
    dl_name_isnet: "ISNet 背景除去 fp16(約 88 MB)",
    dl_name_isnet32: "ISNet 背景除去 fp32(約 176 MB)",
    dl_name_ocr_det: "OCR det(約 5 MB)",
    dl_name_ocr_rec: "OCR rec(約 16 MB)",
    dl_name_ocr_dict: "OCR 辞書(約 0.2 MB)",
    dl_dll_tip: "onnxruntime.dll は exe に組み込み済み:どこにもない場合は %APPDATA%\\pointtofix\\runtime に自動展開。新規 clone で models\\onnxruntime.dll が無い場合は scripts/fetch_isnet.py で取得して再ビルド",

    sig_draw_btn: "サインを描く…",
    sig_editor_title: "サインを描く",
    sig_hint: "マウスを押しながら枠内にサインしてください",
    sig_clear: "クリア",
    sig_save: "保存",
    sig_cancel: "キャンセル",
    sig_missing: "サインのテンプレートがありません:先に設定(Ctrl+I)で描いてください",
    sig_saved: "サインを保存しました",
    sig_empty: "サインが空です:先に数筆描いてください",

    settings_title: "設定",
    language_label: "言語",
    shot_heading: "スクリーンショット保存",
    format_label: "形式",
    format_webp: "WebP(推奨:同画質でファイルが小さい)",
    format_png: "PNG(互換性重視)",
    quality_label: "画質",
    quality_tip: "画質 1〜100:大きいほど鮮明でファイルも大きくなります。「可逆」を選ぶと元の画面と完全に同一(それでも PNG より小さくなります)",
    lossless_checkbox: "可逆圧縮",
    bg_heading: "選択範囲の背景除去",
    bg_method_label: "方式",
    bg_method_auto: "自動(キーイング優先、複雑な背景は ISNet)",
    bg_method_keying: "キーイング(高速・モデル不要)",
    bg_method_isnet: "ISNet モデル(高精度・低速)",
    bg_model_found: "ローカルモデル:{}",
    bg_model_missing: "ローカルモデル:未検出(ローカル背景除去に必要)",
    bg_runtime_found: "推論ライブラリ:onnxruntime.dll 準備完了",
    bg_runtime_missing: "onnxruntime.dll が見つかりません(ローカル ISNet 背景除去と OCR は使用不可)",
    bg_model_tip: "ISNet 背景除去と OCR はすべてプロセス内でローカル推論し、モデルは終了時に解放されます。背景除去の推奨は isnet-general-use-fp16.onnx(約 88 MB、fp32 同等画質で 2 倍速)。fp32 や int8 版(約 44 MB)も使えます。OCR には PP-OCRv5 det/rec と辞書が必要です。onnxruntime.dll と一緒に exe と同じフォルダ、models サブフォルダ、または %APPDATA%\\pointtofix\\models に置いてください。Matting はオフ(モデルのマスクのみ使用、alpha matting なし)。細い線や表の線が多い図はキーイングまたは自動を推奨。",
    bg_dark_light_checkbox: "明るい前景を暗くする(キーイングのみ、白背景で読みやすく)",
    debak_processing: "背景を除去しています…",
    debak_ai_fallback: "ISNet を利用できないため、キーイングで処理しました:{}",
    about_heading: "このアプリについて",
    app_desc: "画面注釈ツール · Rust リライト版(動作は Pointofix を参考)",
    shortcuts: "ショートカット:Esc で段階的にキャンセル/終了、Ctrl+R 範囲選択、Ctrl+S 保存、Ctrl+C コピー、Ctrl+D 選択範囲の背景を白く、Ctrl+Z 元に戻す、Ctrl+Y やり直し、Ctrl+M 虫眼鏡、Ctrl+G ギャラリー、Ctrl+I 設定",
    tips: "ヒント:左列は不透明色、右列は透明色(マーカー)。Shift で直線は45°、矩形は正方形、楕円は正円に制約。+/− で選択範囲を拡大/縮小。選択範囲は次回起動時に復元されます",
    debug_checkbox: "デバッグモード:スクリーンショットにツールバーを含める",
    close: "閉じる",
    upd_check_btn: "アップデートを確認",
    upd_checking: "アップデートを確認中…",
    upd_uptodate: "最新バージョンです",
    upd_new_found: "新バージョン {} があります",
    upd_download_btn: "今すぐアップデート",
    upd_ready: "アップデート準備完了 — 待機に戻ると自動的に再起動します",
    upd_apply_btn: "今すぐ更新して再起動",
    upd_apply_tip: "プログラムファイルを自動的に置き換えて再起動します(手動操作不要)",
    upd_toast_new: "新バージョン {} があります。パネルの ↑ をクリックして更新",
    upd_failed: "アップデート失敗:{}",
    upd_arrow_tip: "{} にアップデート(自動ダウンロードと再起動)",
    upd_downloading_tip: "アップデートをダウンロード中…",
    upd_retry: "更新失敗 · 再試行",
    upd_done: "{} に更新しました",
    upd_tray_new: "新バージョン {} があります",

    err_invalid_region: "無効な範囲です",
    err_getdc: "GetDC に失敗しました",
    err_bitblt: "BitBlt/GetDIBits に失敗しました",
};

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> usize {
        s.matches("{}").count()
    }

    /// 升级相关的带参文案:四种语言的 `{}` 个数必须一致,
    /// 否则某种语言填充后会缺参数、或多出字面的 {}
    #[test]
    fn update_templates_have_same_placeholder_count_across_languages() {
        let templates: [(&str, fn(&Strings) -> &'static str); 6] = [
            ("upd_new_found", |s| s.upd_new_found),
            ("upd_toast_new", |s| s.upd_toast_new),
            ("upd_failed", |s| s.upd_failed),
            ("upd_arrow_tip", |s| s.upd_arrow_tip),
            ("upd_done", |s| s.upd_done),
            ("upd_tray_new", |s| s.upd_tray_new),
        ];
        for (name, get) in templates {
            let want = placeholders(get(Lang::Zh.strings()));
            assert!(want >= 1, "{name}: 中文文案没有占位符");
            for lang in Lang::ALL {
                assert_eq!(
                    placeholders(get(lang.strings())),
                    want,
                    "{name}: {} 语言的 {{}} 个数与中文不一致",
                    lang.code()
                );
            }
        }
    }

    /// 待机面板的版本行只有 132pt 宽:按字符宽度粗估(ASCII 0.55em、其余 1em),
    /// 9.5pt 字号下超过 12em 就放不下,会被面板右边缘裁掉。
    /// 宽度用 1/20 em 的整数累加,不拿浮点比边界
    #[test]
    fn panel_status_line_strings_stay_short() {
        const LIMIT: usize = 12 * 20;
        for lang in Lang::ALL {
            let s = lang.strings();
            for (name, text) in [
                ("upd_retry", s.upd_retry.to_string()),
                ("upd_done", fill(s.upd_done, &["v0.3.4"])),
            ] {
                let width: usize = text
                    .chars()
                    .map(|c| if c.is_ascii() { 11 } else { 20 })
                    .sum();
                assert!(width <= LIMIT, "{} {name} 太长,面板版本行放不下:{text}", lang.code());
            }
        }
    }
}
