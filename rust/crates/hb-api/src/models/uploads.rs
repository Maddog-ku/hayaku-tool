//! 上傳檔案（跟上 Hayaku 1.6.1：create_upload／finish_upload／upload_text_file）。

/// 上傳到哪裡：空間（團隊空間或我的空間 me）的資料夾、文件頁（插在 heading 標題底下，None 放最後），或任務附件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadTarget {
    Folder { space: String, folder_id: String },
    Page { space: String, page_id: String, heading: Option<String> },
    Task { code: String },
}

/// 上傳完的檔案：finish_upload／upload_text_file 回的檔名與連結（沒有實際資料，寬鬆讀）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UploadResult {
    pub name: String,
    pub url: Option<String>,
}
