//! 跟上 Hayaku 1.6.1：上傳檔案到空間的資料夾、文件頁，或任務附件（系統管理員要先打開「MCP 可以上傳檔案」）。
//! 小文字檔（256 KB 內、UTF-8）用 upload_text_file 一次完成；其他走 create_upload → PUT 一次性網址 → finish_upload。
//! 跟上 Hayaku 1.6.3：也收網頁 HTML（.html、.htm），upload_text_file 也收 .tsv、.html、.htm。
//! create_upload 的回應是實際看過的（uploadId、uploadUrl、method、headers）；finish_upload、upload_text_file 的回應沒有實際資料，寬鬆讀。

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::HayakuApi;
use crate::json::*;
use crate::models::*;
use crate::transport::McpError;

/// 單檔上限 5 MB（MCP 的限制；系統的附件上限更小時 Hayaku 會擋）。
pub const UPLOAD_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// upload_text_file 的上限。
const TEXT_MAX_BYTES: usize = 256 * 1024;
/// create_upload 收的副檔名。
pub const UPLOAD_EXTENSIONS: &[&str] = &[
    "pdf", "docx", "xlsx", "pptx", "png", "jpg", "jpeg", "gif", "webp", "csv", "tsv", "txt", "md", "json", "html", "htm",
];
/// upload_text_file 收的副檔名。
const TEXT_EXTENSIONS: &[&str] = &["csv", "tsv", "txt", "md", "json", "html", "htm"];

fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

/// 送出前在本機先擋：副檔名不收、空檔、超過 5 MB。回 Err 是給使用者看的說明。
pub fn check_upload(name: &str, size: u64) -> Result<(), String> {
    let ok = extension(name).is_some_and(|e| UPLOAD_EXTENSIONS.contains(&e.as_str()));
    if !ok {
        return Err(format!(
            "「{name}」不能用 HayakuBar 上傳：只收 PDF、Word、Excel、PowerPoint、圖片（png、jpg、gif、webp）、文字檔（csv、tsv、txt、md、json）與網頁（html、htm），其他請到網頁上傳"
        ));
    }
    if size == 0 {
        return Err(format!("「{name}」是空檔案"));
    }
    if size > UPLOAD_MAX_BYTES {
        return Err(format!("「{name}」有 {:.1} MB，超過 5 MB，請到網頁上傳", size as f64 / 1024.0 / 1024.0));
    }
    Ok(())
}

/// 同名檔案已經存在（沒帶 replace 時 Hayaku 回 FILE_NAME_TAKEN）。
pub fn is_name_taken(e: &McpError) -> bool {
    e.0.contains("FILE_NAME_TAKEN")
}

/// 小文字檔走 upload_text_file：副檔名對、256 KB 內、是 UTF-8。
fn as_small_text<'a>(name: &str, bytes: &'a [u8]) -> Option<&'a str> {
    let ok = extension(name).is_some_and(|e| TEXT_EXTENSIONS.contains(&e.as_str()));
    if !ok || bytes.len() > TEXT_MAX_BYTES {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

pub fn target_json(target: &UploadTarget) -> Value {
    match target {
        UploadTarget::Folder { space, folder_id } => json!({ "space": space, "folderId": folder_id }),
        UploadTarget::Page { space, page_id, heading } => match heading.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
            Some(h) => json!({ "space": space, "pageId": page_id, "heading": h.chars().take(200).collect::<String>() }),
            None => json!({ "space": space, "pageId": page_id }),
        },
        UploadTarget::Task { code } => json!({ "taskCode": code }),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// finish_upload／upload_text_file 的回應：檔名、連結（可能包在 file 底下）。
pub fn parse_upload_result(r: &Value, fallback_name: &str) -> UploadResult {
    let file = match prop(r, "file") {
        Some(f @ Value::Object(_)) => f,
        _ => r,
    };
    let name = first_string(file, &["fileName", "name", "title"])
        .or_else(|| first_string(r, &["fileName", "name"]))
        .unwrap_or_else(|| fallback_name.to_owned());
    let url = first_string(file, &["url", "webUrl", "link", "fileUrl", "href"])
        .or_else(|| first_string(r, &["url", "webUrl", "link", "fileUrl", "href"]));
    UploadResult { name, url }
}

impl HayakuApi {
    /// 上傳一個檔案；replace：同名時換成新版本（舊的進已刪除）。沒帶 replace 遇到同名回 Err（`is_name_taken`）。
    pub async fn upload_file(
        &self,
        target: &UploadTarget,
        name: &str,
        bytes: Vec<u8>,
        replace: bool,
    ) -> Result<UploadResult, McpError> {
        check_upload(name, bytes.len() as u64).map_err(McpError)?;
        let mut args = json!({ "target": target_json(target), "fileName": name });
        if replace {
            args["replace"] = json!(true);
        }
        if let Some(text) = as_small_text(name, &bytes) {
            args["content"] = json!(text);
            let r = self.call("upload_text_file", args).await?;
            return Ok(parse_upload_result(&r, name));
        }
        args["sizeBytes"] = json!(bytes.len());
        args["sha256"] = json!(sha256_hex(&bytes));
        let r = self.call("create_upload", args).await?;
        let (Some(id), Some(url)) = (string(&r, "uploadId"), string(&r, "uploadUrl")) else {
            return Err(McpError("Hayaku 沒有給上傳網址".to_owned()));
        };
        let mut headers: Vec<(String, String)> = match prop(&r, "headers") {
            Some(Value::Object(h)) => h.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned()))).collect(),
            _ => Vec::new(),
        };
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
            headers.push(("Content-Type".to_owned(), "application/octet-stream".to_owned()));
        }
        self.mcp.put_bytes(&url, headers, bytes).await?;
        let r = self.call("finish_upload", json!({ "uploadId": id })).await?;
        Ok(parse_upload_result(&r, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_support::*;
    use crate::transport::{BoxFuture, McpTransport};
    use std::sync::{Arc, Mutex};

    #[test]
    fn check_upload_rules() {
        assert!(check_upload("規格.PDF", 1024).is_ok());
        assert!(check_upload("a.md", 1).is_ok());
        assert!(check_upload("a.exe", 10).is_err());
        assert!(check_upload("noext", 10).is_err());
        assert!(check_upload(".png", 10).is_err());
        assert!(check_upload("a.png", 0).is_err());
        assert!(check_upload("a.png", UPLOAD_MAX_BYTES).is_ok());
        assert!(check_upload("a.png", UPLOAD_MAX_BYTES + 1).is_err());
        // Hayaku 1.6.3：也收網頁 HTML
        assert!(check_upload("報告.html", 10).is_ok());
        assert!(check_upload("報告.HTM", 10).is_ok());
    }

    #[test]
    fn small_text_routes() {
        assert!(as_small_text("a.tsv", b"a	b").is_some());
        assert!(as_small_text("a.html", b"<p>x</p>").is_some());
        assert!(as_small_text("a.pdf", b"x").is_none());
        assert!(as_small_text("a.htm", &[0xff, 0xfe]).is_none());
    }

    #[test]
    fn targets() {
        let f = UploadTarget::Folder { space: "me".into(), folder_id: "f1".into() };
        assert_eq!(target_json(&f), j(r#"{"space":"me","folderId":"f1"}"#));
        let p = UploadTarget::Page { space: "RULES".into(), page_id: "p1".into(), heading: Some(" 附件 ".into()) };
        assert_eq!(target_json(&p), j(r#"{"space":"RULES","pageId":"p1","heading":"附件"}"#));
        let p = UploadTarget::Page { space: "RULES".into(), page_id: "p1".into(), heading: Some("".into()) };
        assert_eq!(target_json(&p), j(r#"{"space":"RULES","pageId":"p1"}"#));
        assert_eq!(target_json(&UploadTarget::Task { code: "HYK-12".into() }), j(r#"{"taskCode":"HYK-12"}"#));
    }

    #[test]
    fn sha256_of_x() {
        // 2026-11-30 用 create_upload 試過的值
        assert_eq!(sha256_hex(b"x"), "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881");
    }

    #[test]
    fn result_parsing() {
        let r = parse_upload_result(&j(r#"{"file":{"name":"a.pdf","url":"https://h/f/1"}}"#), "x");
        assert_eq!(r, UploadResult { name: "a.pdf".into(), url: Some("https://h/f/1".into()) });
        let r = parse_upload_result(&j(r#"{"fileName":"b.png","webUrl":"https://h/b"}"#), "x");
        assert_eq!(r, UploadResult { name: "b.png".into(), url: Some("https://h/b".into()) });
        assert_eq!(parse_upload_result(&Value::Null, "c.md").name, "c.md");
    }

    #[test]
    fn name_taken() {
        assert!(is_name_taken(&McpError("FILE_NAME_TAKEN: 已經有同名的檔".into())));
        assert!(!is_name_taken(&McpError("FORBIDDEN".into())));
    }

    #[test]
    fn small_text_uses_upload_text_file() {
        let fake = Arc::new(FakeTransport::default());
        fake.replies.lock().unwrap().push(j(r#"{"file":{"name":"n.md"}}"#));
        let api = HayakuApi::new(fake.clone());
        let t = UploadTarget::Task { code: "HYK-1".into() };
        let r = block_on(api.upload_file(&t, "n.md", "# 你好".as_bytes().to_vec(), true)).unwrap();
        assert_eq!(r.name, "n.md");
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "upload_text_file");
        assert_eq!(calls[0].1["content"], "# 你好");
        assert_eq!(calls[0].1["replace"], true);
    }

    /// 記下 PUT 的假 transport（create_upload 的回應是 2026-11-30 實際看到的格式）。
    #[derive(Default)]
    struct PutFake {
        inner: FakeTransport,
        puts: Mutex<Vec<(String, Vec<(String, String)>, usize)>>,
    }

    impl McpTransport for PutFake {
        fn call_tool<'a>(&'a self, name: &'a str, arguments: Value) -> BoxFuture<'a, Result<Value, McpError>> {
            self.inner.call_tool(name, arguments)
        }
        fn call_tool_raw<'a>(&'a self, name: &'a str, arguments: Value) -> BoxFuture<'a, Result<Value, McpError>> {
            self.inner.call_tool_raw(name, arguments)
        }
        fn put_bytes<'a>(
            &'a self,
            url: &'a str,
            headers: Vec<(String, String)>,
            body: Vec<u8>,
        ) -> BoxFuture<'a, Result<(), McpError>> {
            self.puts.lock().unwrap().push((url.to_owned(), headers, body.len()));
            Box::pin(async { Ok(()) })
        }
    }

    #[test]
    fn binary_uses_create_put_finish() {
        let fake = Arc::new(PutFake::default());
        fake.inner.replies.lock().unwrap().extend([
            j(r#"{"uploadId":"u1","uploadUrl":"https://h/mcp/uploads/abc","method":"PUT",
                 "headers":{"Content-Type":"application/octet-stream"},"fileName":"a.png","sizeBytes":3}"#),
            j(r#"{"url":"https://h/f/a"}"#),
        ]);
        let api = HayakuApi::new(fake.clone());
        let t = UploadTarget::Folder { space: "me".into(), folder_id: "f1".into() };
        let r = block_on(api.upload_file(&t, "a.png", vec![1, 2, 3], false)).unwrap();
        assert_eq!(r, UploadResult { name: "a.png".into(), url: Some("https://h/f/a".into()) });
        let calls = fake.inner.calls.lock().unwrap();
        assert_eq!(calls[0].0, "create_upload");
        assert_eq!(calls[0].1["sizeBytes"], 3);
        assert!(calls[0].1.get("replace").is_none());
        assert_eq!(calls[0].1["target"], j(r#"{"space":"me","folderId":"f1"}"#));
        assert_eq!(calls[1].0, "finish_upload");
        assert_eq!(calls[1].1["uploadId"], "u1");
        let puts = fake.puts.lock().unwrap();
        assert_eq!(puts[0].0, "https://h/mcp/uploads/abc");
        assert_eq!(puts[0].1, vec![("Content-Type".to_owned(), "application/octet-stream".to_owned())]);
        assert_eq!(puts[0].2, 3);
    }

    #[test]
    fn non_utf8_text_goes_through_put() {
        let fake = Arc::new(PutFake::default());
        fake.inner.replies.lock().unwrap().extend([j(r#"{"uploadId":"u1","uploadUrl":"https://h/u"}"#), Value::Null]);
        let api = HayakuApi::new(fake.clone());
        let t = UploadTarget::Task { code: "HYK-1".into() };
        block_on(api.upload_file(&t, "big5.txt", vec![0xA4, 0xA4], false)).unwrap();
        assert_eq!(fake.inner.calls.lock().unwrap()[0].0, "create_upload");
        assert_eq!(fake.puts.lock().unwrap().len(), 1);
    }
}
