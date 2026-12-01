//! DoDoGo 桌面客户端壳
//!
//! 行为：
//! - 启动时若默认端口上已有 DoDoGo 服务则直接复用，否则自动探测空闲端口，
//!   拉起同目录下的 `dodogo` 服务（**不弹控制台窗口**），等待就绪后以内嵌
//!   WebView（Windows WebView2）呈现界面。
//! - 关闭窗口不是退出，而是**隐藏到系统托盘继续在后台运行**；托盘图标右键菜单
//!   提供「打开 / 退出」，左键双击图标也可重新唤出窗口。
//! - 选择「退出」时会自动结束后端服务进程。
//!
//! 服务二进制查找顺序：环境变量 `DODOGO_SERVER` → 与客户端同目录的
//! `dodogo.exe`（Linux 为 `dodogo`）。

// release 构建不显示控制台窗口（debug 保留，便于看报错）
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 8080;

/// 托盘菜单 / 图标触发的用户事件。
#[derive(Debug, Clone, Copy)]
enum UserEvent {
    /// 唤出窗口
    Show,
    /// 退出（并结束后端）
    Quit,
}

#[cfg(windows)]
type Tray = tray_icon::TrayIcon;
#[cfg(not(windows))]
struct Tray;

fn health_ok(port: u16) -> bool {
    let url = format!("http://{HOST}:{port}/healthz");
    match ureq::get(&url).timeout(Duration::from_secs(2)).call() {
        Ok(resp) => resp.status() == 200,
        Err(_) => false,
    }
}

/// 探测一个当前空闲的本地端口。
fn find_free_port() -> u16 {
    if let Ok(listener) = std::net::TcpListener::bind((HOST, 0))
        && let Ok(addr) = listener.local_addr()
    {
        return addr.port();
    }
    DEFAULT_PORT
}

fn find_server_binary() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("DODOGO_SERVER") {
        let p = PathBuf::from(p);
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let name = if cfg!(windows) { "dodogo.exe" } else { "dodogo" };
        let p = dir.join(name);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// 在指定端口拉起服务进程（Windows 下不弹控制台窗口）。
fn spawn_server(port: u16) -> Option<Child> {
    let bin = find_server_binary()?;
    let mut cmd = Command::new(&bin);
    cmd.env("DODOGO_SERVER_PORT", port.to_string());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// CREATE_NO_WINDOW：不为子进程分配控制台窗口
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let config = bin.parent().map(|d| d.join("config.toml")).filter(|p| p.exists());
    if let Some(cfg) = config {
        cmd.arg("--config").arg(cfg);
    }
    cmd.spawn().ok()
}

fn wait_ready(port: u16, timeout_secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    while Instant::now() < deadline {
        if health_ok(port) {
            return true;
        }
        thread::sleep(Duration::from_millis(300));
    }
    false
}

/// 确定服务端口：复用默认端口上已运行的实例，或自动选空闲端口拉起。
/// 返回 (服务进程句柄, 实际端口)。句柄为 None 表示复用已运行的实例（退出时不杀）。
fn ensure_server() -> (Option<Child>, u16) {
    if health_ok(DEFAULT_PORT) {
        return (None, DEFAULT_PORT);
    }
    for _ in 0..3 {
        let port = find_free_port();
        let Some(mut child) = spawn_server(port) else {
            continue;
        };
        if wait_ready(port, 15) {
            return (Some(child), port);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    (None, DEFAULT_PORT)
}

fn stop_server(server: &mut Option<Child>) {
    if let Some(mut child) = server.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// 从内嵌的 icon.png 加载窗口图标。
fn load_icon() -> Option<tao::window::Icon> {
    let bytes = include_bytes!("../icon.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    tao::window::Icon::from_rgba(img.into_raw(), w, h).ok()
}

/// 创建系统托盘图标与右键菜单。
/// 返回的 TrayIcon 必须保活，drop 之后图标就消失了。
#[cfg(windows)]
fn setup_tray(proxy: EventLoopProxy<UserEvent>) -> Option<Tray> {
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIconBuilder};

    let open = MenuItem::new("打开 DoDoGo", true, None);
    let quit = MenuItem::new("退出", true, None);
    let open_id = open.id().clone();
    let quit_id = quit.id().clone();
    let separator = PredefinedMenuItem::separator();
    let menu = Menu::new();
    menu.append_items(&[&open, &separator, &quit]).ok()?;

    // 菜单事件在托盘线程里派发，转发到主事件循环
    let menu_proxy = proxy.clone();
    thread::spawn(move || {
        let rx = MenuEvent::receiver();
        while let Ok(ev) = rx.recv() {
            let action = if ev.id == open_id {
                Some(UserEvent::Show)
            } else if ev.id == quit_id {
                Some(UserEvent::Quit)
            } else {
                None
            };
            if let Some(a) = action
                && menu_proxy.send_event(a).is_err()
            {
                break;
            }
        }
    });

    // 托盘图标单击（左键抬起）= 打开
    let icon_proxy = proxy;
    thread::spawn(move || {
        let rx = tray_icon::TrayIconEvent::receiver();
        while let Ok(ev) = rx.recv() {
            let open = matches!(
                ev,
                tray_icon::TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                }
            );
            if open && icon_proxy.send_event(UserEvent::Show).is_err() {
                break;
            }
        }
    });

    let icon = {
        let bytes = include_bytes!("../icon.png");
        let img = image::load_from_memory(bytes).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        Icon::from_rgba(img.into_raw(), w, h).ok()?
    };

    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("DoDoGo 项目看板")
        .with_icon(icon)
        .build()
        .ok()
}

#[cfg(not(windows))]
fn setup_tray(_proxy: EventLoopProxy<UserEvent>) -> Option<Tray> {
    None
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (mut server, port) = ensure_server();
    if !health_ok(port) {
        eprintln!("DoDoGo 服务未能启动：请确认同目录存在 dodogo 可执行文件且端口可用");
        std::process::exit(1);
    }

    let app_url = format!("http://{HOST}:{port}");
    let title = format!("DoDoGo v{}", env!("CARGO_PKG_VERSION"));
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title(title)
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_window_icon(load_icon())
        .build(&event_loop)?;

    let _webview = WebViewBuilder::new().with_url(&app_url).build(&window)?;
    let mut tray = setup_tray(proxy);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // 关闭窗口 = 收起托盘，后台继续运行（后端也继续运行）
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                #[cfg(windows)]
                window.set_visible(false);
                #[cfg(not(windows))]
                {
                    stop_server(&mut server);
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(UserEvent::Show) => {
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(UserEvent::Quit) => {
                stop_server(&mut server);
                let _ = tray.take();
                *control_flow = ControlFlow::Exit;
            }
            Event::LoopDestroyed => stop_server(&mut server),
            _ => {}
        }
    });
}
