//! 跟上 Hayaku 1.6.1：選檔上傳（空間的資料夾、文件頁與任務附件共用）。
//! 選檔 → 本機先擋副檔名與 5 MB → 上傳；同名時問要不要換成新版本（舊的進已刪除），要才帶 replace 再傳一次。
//! 系統管理員沒打開「MCP 可以上傳檔案」時 Hayaku 會回錯誤，照樣顯示出來（錯誤文字沒看過，不另外判斷）。

use std::path::Path;

use hb_api::{HayakuApi, UPLOAD_EXTENSIONS, UploadResult, UploadTarget, check_upload, is_name_taken};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

/// 選好、讀好、檢查過的檔案。
pub struct Picked {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// 開「選擇檔案」對話框，讀進來並先在本機檢查。取消回 Ok(None)；不能傳回 Err（給使用者看的說明）。
pub fn pick(owner: Option<&slint::Window>, title: &str) -> Result<Option<Picked>, String> {
    let mut dialog = rfd::FileDialog::new()
        .set_title(title)
        .add_filter("Hayaku 收的檔案（5 MB 內）", UPLOAD_EXTENSIONS)
        .add_filter("所有檔案", &["*"]);
    if let Some(owner) = owner {
        let handle = owner.window_handle();
        if handle.window_handle().is_ok() && handle.display_handle().is_ok() {
            dialog = dialog.set_parent(&handle);
        }
    }
    let Some(path) = dialog.pick_file() else { return Ok(None) };
    read(&path).map(Some)
}

fn read(path: &Path) -> Result<Picked, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let size = std::fs::metadata(path).map_err(|e| format!("讀不到「{name}」：{e}"))?.len();
    check_upload(&name, size)?;
    let bytes = std::fs::read(path).map_err(|e| format!("讀不到「{name}」：{e}"))?;
    check_upload(&name, bytes.len() as u64)?;
    Ok(Picked { name, bytes })
}

/// 同名時問要不要換成新版本（是／否）。
pub fn confirm_replace(owner: Option<&slint::Window>, name: &str) -> bool {
    let mut d = rfd::MessageDialog::new()
        .set_title("已經有同名的檔案")
        .set_description(format!("這裡已經有「{name}」。\n要換成新版本嗎？（舊的會進「已刪除」）"))
        .set_level(rfd::MessageLevel::Warning)
        .set_buttons(rfd::MessageButtons::YesNo);
    if let Some(owner) = owner {
        let handle = owner.window_handle();
        if handle.window_handle().is_ok() && handle.display_handle().is_ok() {
            d = d.set_parent(&handle);
        }
    }
    matches!(d.show(), rfd::MessageDialogResult::Yes | rfd::MessageDialogResult::Ok)
}

/// 上傳；同名時呼叫 replace（回 true 才換成新版本）。使用者不換回 Ok(None)，失敗回 Err（給使用者看的說明）。
pub async fn upload(
    api: &HayakuApi,
    target: &UploadTarget,
    file: Picked,
    replace: impl FnOnce(&str) -> bool,
) -> Result<Option<UploadResult>, String> {
    match api.upload_file(target, &file.name, file.bytes.clone(), false).await {
        Ok(r) => Ok(Some(r)),
        Err(e) if is_name_taken(&e) => {
            if !replace(&file.name) {
                return Ok(None);
            }
            api.upload_file(target, &file.name, file.bytes, true).await.map(Some).map_err(|e| message(&e.0))
        }
        Err(e) => Err(message(&e.0)),
    }
}

/// 失敗的說明（Hayaku 回的錯誤照樣顯示）。
fn message(e: &str) -> String {
    if e.starts_with("上傳失敗") { e.to_owned() } else { format!("上傳失敗：{e}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages() {
        assert_eq!(message("FORBIDDEN"), "上傳失敗：FORBIDDEN");
        assert_eq!(message("上傳失敗（HTTP 413）"), "上傳失敗（HTTP 413）");
    }

    #[test]
    fn read_checks_extension() {
        let dir = std::env::temp_dir().join(format!("hb-upload-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("a.exe");
        std::fs::write(&bad, b"x").unwrap();
        assert!(read(&bad).is_err());
        let good = dir.join("a.md");
        std::fs::write(&good, b"# x").unwrap();
        let p = read(&good).unwrap();
        assert_eq!((p.name.as_str(), p.bytes.len()), ("a.md", 3));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
