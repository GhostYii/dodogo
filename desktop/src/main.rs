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
//!
//! 另外两点：
//! - **单实例**：用本地回环端口做互斥，重复启动时把已有窗口唤到前台后直接退出，
//!   不会出现两个窗口 / 两个后端。
//! - **记住窗口**：退出或收起时把窗口大小与位置写到 `data/window.txt`，下次启动还原
//!   （位置会先校验是否落在某个显示器内，避免换显示器后窗口跑到屏幕外）。

// release 构建不显示控制台窗口（debug 保留，便于看报错）
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy};
use tao::window::{Window, WindowBuilder};
use wry::WebViewBuilder;

const HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 8080;
/// 单实例互斥用的回环端口（仅监听 127.0.0.1，不对外）。
const INSTANCE_PORT: u16 = 47821;
const INSTANCE_PING: &str = "DoDoGo::activate";
const INSTANCE_PONG: &str = "DoDoGo::ok";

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

// ---------------------------------------------------------------------------
// 单实例：用 127.0.0.1 上的固定端口做互斥，进程退出后端口自动释放，不留陈旧锁文件。
// ---------------------------------------------------------------------------

/// 抢占单实例锁。返回 true 表示本进程就是运行中的那个实例；
/// 返回 false 表示已有实例，并且已经请求它把窗口唤到前台，调用方应直接退出。
fn claim_single_instance(proxy: &EventLoopProxy<UserEvent>) -> bool {
    match TcpListener::bind((HOST, INSTANCE_PORT)) {
        Ok(listener) => {
            let proxy = proxy.clone();
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let Ok(reader_stream) = stream.try_clone() else {
                        continue;
                    };
                    let mut line = String::new();
                    let Ok(_) = BufReader::new(reader_stream).read_line(&mut line) else {
                        continue;
                    };
                    if line.trim() == INSTANCE_PING {
                        let _ = stream.write_all(format!("{INSTANCE_PONG}\n").as_bytes());
                        let _ = stream.flush();
                        let _ = proxy.send_event(UserEvent::Show);
                    }
                }
            });
            true
        }
        // 端口被占用：可能是上一个实例，也可能是不相干的程序，用握手确认
        Err(_) => {
            if activate_existing() {
                // 已有实例在跑，并且已经把它的窗口唤到前台
                false
            } else {
                // 端口被别的程序占着、没人应答：退化成没有互斥，正常启动
                true
            }
        }
    }
}

/// 通知已在运行的实例把窗口唤到前台。返回 true 表示确实唤醒了它。
fn activate_existing() -> bool {
    let addr = std::net::SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), INSTANCE_PORT);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(800)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    if stream
        .write_all(format!("{INSTANCE_PING}\n").as_bytes())
        .is_err()
    {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).is_ok() && reply.trim() == INSTANCE_PONG
}

// ---------------------------------------------------------------------------
// 记住窗口大小与位置：退出（或收起托盘）时写 data/window.txt，下次启动还原。
// ---------------------------------------------------------------------------

const DEFAULT_W: u32 = 1280;
const DEFAULT_H: u32 = 800;

/// 首次启动的窗口大小：1280×800，但不超过主显示器可用区域的 90%。
fn default_size(event_loop: &EventLoop<UserEvent>) -> LogicalSize<f64> {
    let (mut w, mut h) = (DEFAULT_W as f64, DEFAULT_H as f64);
    if let Some(monitor) = event_loop.primary_monitor() {
        let scale = monitor.scale_factor();
        let size = monitor.size();
        let (usable_w, usable_h) = (size.width as f64 / scale, size.height as f64 / scale);
        if usable_w > 0.0 && usable_h > 0.0 {
            w = w.min(usable_w * 0.9).max(480.0);
            h = h.min(usable_h * 0.9).max(360.0);
        }
    }
    LogicalSize::new(w, h)
}

/// 上次关闭时的窗口状态。
#[derive(Clone, Copy)]
struct Geom {
    width: u32,
    height: u32,
    x: Option<i32>,
    y: Option<i32>,
    maximized: bool,
}

fn geom_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("data").join("window.txt"))
}

fn load_geom() -> Option<Geom> {
    let text = std::fs::read_to_string(geom_path()?).ok()?;
    let (mut width, mut height) = (DEFAULT_W, DEFAULT_H);
    let (mut x, mut y) = (None, None);
    let mut maximized = false;
    let mut has_size = false;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "width" => {
                if let Ok(n) = value.parse::<u32>() {
                    width = n;
                    has_size = true;
                }
            }
            "height" => {
                if let Ok(n) = value.parse::<u32>() {
                    height = n;
                    has_size = true;
                }
            }
            "x" => x = value.parse::<i32>().ok(),
            "y" => y = value.parse::<i32>().ok(),
            "maximized" => maximized = value == "1",
            _ => {}
        }
    }
    if !has_size {
        return None;
    }
    Some(Geom {
        width: width.clamp(640, 12000),
        height: height.clamp(400, 12000),
        x,
        y,
        maximized,
    })
}

fn save_geom(window: &Window) {
    let maximized = window.is_maximized();
    let (width, height) = if maximized {
        // 最大化时 inner_size 是屏幕尺寸，保留上一次的正常尺寸，取消最大化后才好看
        load_geom()
            .map(|g| (g.width, g.height))
            .unwrap_or((DEFAULT_W, DEFAULT_H))
    } else {
        let size = window.inner_size();
        (size.width, size.height)
    };
    let pos = window.outer_position().ok();
    let text = format!(
        "width={width}\nheight={height}\nx={}\ny={}\nmaximized={}\n",
        pos.map(|p| p.x).unwrap_or(0),
        pos.map(|p| p.y).unwrap_or(0),
        if maximized { 1 } else { 0 }
    );
    if let Some(path) = geom_path() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, text);
    }
}

fn overlap(a0: i64, a1: i64, b0: i64, b1: i64) -> i64 {
    (a1.min(b1) - a0.max(b0)).max(0)
}

/// 保存的位置是否仍落在某个显示器上（换显示器/改分辨率后不至于打开到屏幕外）。
fn position_visible(window: &Window, geom: &Geom, x: i32, y: i32) -> bool {
    let monitors: Vec<_> = window.available_monitors().collect();
    if monitors.is_empty() {
        return true;
    }
    let (x0, y0) = (x as i64, y as i64);
    let (x1, y1) = (x0 + geom.width as i64, y0 + geom.height as i64);
    monitors.iter().any(|m| {
        let p = m.position();
        let s = m.size();
        let (mx0, my0) = (p.x as i64, p.y as i64);
        let (mx1, my1) = (mx0 + s.width as i64, my0 + s.height as i64);
        overlap(x0, x1, mx0, mx1) >= 200 && overlap(y0, y1, my0, my1) >= 100
    })
}

fn restore_geom(window: &Window, geom: Option<Geom>) {
    let Some(g) = geom else { return };
    if let (Some(x), Some(y)) = (g.x, g.y)
        && position_visible(window, &g, x, y)
    {
        window.set_outer_position(PhysicalPosition::new(x, y));
    }
    if let Some(size) = clamp_size(window, &g) {
        window.set_inner_size(size);
    }
    if g.maximized {
        window.set_maximized(true);
    }
}

/// 保存的尺寸比当前显示器还大时，收回到可用区域的 90%（换小屏幕后不至于超出）。
fn clamp_size(window: &Window, geom: &Geom) -> Option<PhysicalSize<u32>> {
    let monitors: Vec<_> = window.available_monitors().collect();
    let max_w = monitors.iter().map(|m| m.size().width).max().unwrap_or(0);
    let max_h = monitors.iter().map(|m| m.size().height).max().unwrap_or(0);
    if max_w == 0 || max_h == 0 || (geom.width <= max_w && geom.height <= max_h) {
        return None;
    }
    Some(PhysicalSize::new(
        geom.width.min(max_w / 10 * 9).max(640),
        geom.height.min(max_h / 10 * 9).max(480),
    ))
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
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // 单实例：已有实例在跑时，把它唤到前台后立刻退出（不重复拉后端）
    if !claim_single_instance(&proxy) {
        return Ok(());
    }

    let (mut server, port) = ensure_server();
    if !health_ok(port) {
        eprintln!("DoDoGo 服务未能启动：请确认同目录存在 dodogo 可执行文件且端口可用");
        std::process::exit(1);
    }

    let app_url = format!("http://{HOST}:{port}");
    let title = format!("DoDoGo v{}", env!("CARGO_PKG_VERSION"));
    let saved = load_geom();
    let mut builder = WindowBuilder::new()
        .with_title(title)
        .with_window_icon(load_icon());
    builder = match saved {
        Some(g) => builder.with_inner_size(PhysicalSize::new(g.width, g.height)),
        None => builder.with_inner_size(default_size(&event_loop)),
    };
    let window = builder.build(&event_loop)?;
    restore_geom(&window, saved);

    let _webview = WebViewBuilder::new().with_url(&app_url).build(&window)?;
    let mut tray = setup_tray(proxy);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // 关闭窗口 = 收起托盘，后台继续运行（后端也继续运行）
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                #[cfg(windows)]
                {
                    // 收起时顺便记住窗口大小/位置，避免被强制结束时丢状态
                    save_geom(&window);
                    window.set_visible(false);
                }
                #[cfg(not(windows))]
                {
                    save_geom(&window);
                    stop_server(&mut server);
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(UserEvent::Show) => {
                window.set_visible(true);
                if window.is_minimized() {
                    window.set_minimized(false);
                }
                window.set_focus();
            }
            Event::UserEvent(UserEvent::Quit) => {
                save_geom(&window);
                stop_server(&mut server);
                let _ = tray.take();
                *control_flow = ControlFlow::Exit;
            }
            Event::LoopDestroyed => {
                save_geom(&window);
                stop_server(&mut server);
            }
            _ => {}
        }
    });
}
