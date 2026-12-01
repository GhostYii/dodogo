// Windows 资源编译：给服务端 exe 也嵌入应用图标（与桌面客户端保持一致）。
fn main() {
    println!("cargo:rerun-if-changed=desktop/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winres::WindowsResource::new();
        res.set_icon("desktop/icon.ico");
        if let Err(e) = res.compile() {
            eprintln!("winres 编译失败: {e}");
        }
    }
}
