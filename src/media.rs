//! 上传图片的格式识别。

/// 按文件头识别图片格式，返回规范扩展名。
///
/// 上传接口都应先用它判断真实类型：浏览器/系统给出的文件名经常与实际内容不符
/// （例如把 .ico 另存成 .png），只信扩展名会把图标存成错误格式，最终 `<img>` 加载失败。
pub fn sniff_image_ext(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if data.len() > 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        return Some("webp");
    }
    if data.len() > 6 && data.starts_with(b"BM") {
        return Some("bmp");
    }
    // ICO / CUR：保留字 0，类型 1(ico) 或 2(cur)，后跟 0
    if data.len() > 6 && data[0] == 0 && data[1] == 0 && (data[2] == 1 || data[2] == 2) && data[3] == 0 {
        return Some("ico");
    }
    None
}

/// 允许作为头像/项目图标上传的扩展名（与 `sniff_image_ext` 的返回值一致）。
pub const IMAGE_EXTS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico"];

/// 决定落盘扩展名：内容优先，其次扩展名白名单，都不匹配时返回错误提示。
pub fn image_ext(file_name: &str, data: &[u8]) -> Result<String, String> {
    if let Some(sniffed) = sniff_image_ext(data) {
        return Ok(sniffed.to_string());
    }
    let ext = file_name.rsplit('.').next().unwrap_or("").to_lowercase();
    if IMAGE_EXTS.contains(&ext.as_str()) {
        return Ok(ext);
    }
    Err("图片格式只支持 PNG / JPG / GIF / WEBP / BMP / ICO".into())
}
