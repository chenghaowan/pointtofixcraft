//! PointToFix —— 屏幕标注工具(Rust 重写版,REA 练手项目)
//!
//! 启动后是一个小工具条窗口;点"开始标注"进入全屏透明绘图层,
//! Esc 或"完成"退回工具条。
//!
//! 无头模式:带 `--capture x,y,w,h` 参数时不启动 GUI,
//! 直接截取指定区域(可选 OCR、入库画廊),供脚本 / AI 代理调用。

// release 版是窗口程序:双击不弹控制台。debug 构建保留控制台,
// 方便看 POINTTOFIX_GEOM_LOG 等调试钩子的输出。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod airuntime;
mod app;
mod bgremove;
mod capture;
mod cli;
mod download;
mod gallery;
mod i18n;
mod icons;
mod ink;
mod isnet;
mod ocr;
mod tray;
mod update;
mod zipmin;

use eframe::egui;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_SHOW, SW_RESTORE,
};

/// exe 资源里的 assets/app.ico 是同一张图,这里再设给窗口/任务栏(无边框窗口也要有图标)
fn load_icon() -> egui::IconData {
    let img = image::load_from_memory(include_bytes!("../assets/pointtofixcraft.png"))
        .expect("assets/pointtofixcraft.png 解码失败")
        .into_rgba8();
    let (width, height) = img.dimensions();
    egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }
}

/// 单实例守护:用命名互斥体判断是否已有 GUI 实例;有则把它的面板窗口唤到前台
/// 并返回 true(调用方应退出)。互斥体句柄有意不关:进程存活期间持有,退出时
/// 系统自动释放。「Local\」前缀 = 同一会话内单例,不同登录会话互不干扰。
///
/// 已知小窗口期:首个实例刚拿到互斥体、窗口尚未建好的 ~0.1s 内双开,
/// 第二个实例找不到窗口,静默退出(重试几次把窗口期盖掉)。
fn already_running_focus_existing() -> bool {
    let created = unsafe { CreateMutexW(None, false, w!("Local\\PointToFixCraft.SingleInstance")) };
    let already = match created {
        // CreateMutexW 在「已存在」时仍返回有效句柄,靠 GetLastError 区分
        Ok(_) => unsafe { GetLastError() == ERROR_ALREADY_EXISTS },
        // 创建失败(几乎不可能):放行启动,宁可丢单例也别把程序卡死
        Err(_) => false,
    };
    if !already {
        return false;
    }
    // 已有实例:面板窗口标题固定为 "PointToFix"(无边框窗口,标题不可见,
    // 只在任务栏 / Alt+Tab / FindWindow 里出现);画廊视口标题是本地化的「画廊」,
    // 不会误中。藏进托盘时 ShowWindow 把面板重新显示出来。
    unsafe {
        for _ in 0..5 {
            if let Ok(hwnd) = FindWindowW(PCWSTR::null(), w!("PointToFix")) {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else if !IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let _ = SetForegroundWindow(hwnd);
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    true
}

fn main() -> eframe::Result<()> {
    // 无头 CLI:--capture / --capture-full / gallery 子命令
    // 命中时不初始化 eframe,执行完即退(退出码 0 成功 / 1 失败 / 2 参数错误)
    match cli::parse(std::env::args().skip(1)) {
        cli::CliAction::Gui => {}
        action => std::process::exit(cli::run(action)),
    }
    // 单实例:已有一个 GUI 实例在跑时把它唤到前台,本次直接退出。
    // CLI 子命令不受限(它们瞬起瞬灭,不创建互斥体)。
    if already_running_focus_existing() {
        return Ok(());
    }
    // 升级后的新进程:后台清理上一次升级留下的 *.exe.old / .part(见 update.rs)
    update::cleanup_startup();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(app::STANDBY_SIZE)
            .with_resizable(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_icon(std::sync::Arc::new(load_icon())),
        ..Default::default()
    };
    eframe::run_native(
        "PointToFix",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
