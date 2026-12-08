//! 對應 C# `UI/TestActionWindow.cs`：測試結果的小視窗。
//! fix＝開始修（可以順手填預估工時，也可以跳過；預設一起開始計時）；reopen＝復驗沒過、退回（說明會變成一則留言，輪數 +1）。
//! 退回要選分類（Hayaku 1.6.3：送去修不能停在待判斷）；[`ask_category`] 是其他地方把測試結果改成待修復時，只選分類的版本。
//! 從提示、通知、任務詳細都開這個，不用開網頁。

use std::cell::RefCell;
use std::rc::Rc;

use hb_api::TaskKinds;
use hb_core::{TestActionRequest, TimerEngine};
use slint::ComponentHandle;
use tokio::sync::oneshot;

use crate::dialog;
use crate::ui::TestActionWindow;
use crate::window_util::{self, OnDrop, Placement};

dialog::impl_dialog_ui!(TestActionWindow);

/// 做完了（成功）：給呼叫端更新畫面；參數是伺服器的說明（C# `event Action<string> Done`）。
pub type Done = Rc<dyn Fn(&str)>;

/// 開「開始修」（action = "fix"）或「退回測試結果」（其他）小視窗：固定在最上層、不佔工作列、置中。
/// 同一筆（action＋編號）已經開著就拉到前面（C# App.OpenTestAction 的 Tag）。
pub fn open(engine: &TimerEngine, request: &TestActionRequest, done: Option<Done>) {
    let tag = format!("{}:{}", request.action, request.key);
    if window_util::activate_tag(&tag) {
        return;
    }
    let Some(ui) = dialog::create("測試結果", TestActionWindow::new) else { return };
    let fix = request.action == "fix";
    let title = if fix { "開始修" } else { "退回測試結果" };
    ui.set_fix(fix);
    ui.set_heading(format!("{} {}", request.key, request.title).trim_end().into());
    set_categories(&ui, None);
    let id = window_util::keep(&ui, Some(tag), ());
    let key = request.key.clone();

    // 開始修：預估工時可以不填；填了要是 0–1666 的小時數
    let start = {
        let weak = ui.as_weak();
        let engine = engine.clone();
        let key = key.clone();
        let done = done.clone();
        move |hours: Option<f64>| {
            let Some(ui) = weak.upgrade() else { return };
            let start_timer = ui.get_start_timer();
            let (engine, key, done) = (engine.clone(), key.clone(), done.clone());
            dialog::run(&ui, id, title, async move {
                let message = engine.start_fix(&key, hours, start_timer).await.map_err(|e| e.message().to_owned())?;
                if let Some(done) = done {
                    done(&message);
                }
                Ok(())
            });
        }
    };
    {
        let weak = ui.as_weak();
        let start = start.clone();
        ui.on_start_fix(move |text| {
            let text = text.trim();
            let mut hours = None;
            if !text.is_empty() {
                match text.parse::<f64>() {
                    Ok(h) if (0.0..=1666.0).contains(&h) => hours = Some(h),
                    _ => {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_error("預估工時請填小時數，例 2 或 0.5；不想填就留空".into());
                        }
                        return;
                    }
                }
            }
            start(hours);
        });
    }
    ui.on_skip_estimate(move || start(None));
    {
        let weak = ui.as_weak();
        let engine = engine.clone();
        ui.on_reject(move |comment| {
            let Some(ui) = weak.upgrade() else { return };
            let comment = comment.trim().to_owned();
            let Some(category) = picked_category(&ui) else {
                ui.set_error("請選分類，送去修時不能停在待判斷".into());
                return;
            };
            if comment.is_empty() {
                ui.set_error("寫一下哪裡還有問題，工程師才知道要修什麼".into());
                return;
            }
            let (engine, key, done) = (engine.clone(), key.clone(), done.clone());
            dialog::run(&ui, id, title, async move {
                let message =
                    engine.reopen(&key, &comment, Some(&category)).await.map_err(|e| e.message().to_owned())?;
                if let Some(done) = done {
                    done(&message);
                }
                Ok(())
            });
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_cancel(move || {
            if let Some(ui) = weak.upgrade() {
                window_util::close(&ui, id);
            }
        });
    }
    window_util::present(&ui, id, Placement::Screen, true, (440.0, 260.0), crate::apply_theme);
}

fn strings(items: impl IntoIterator<Item = String>) -> slint::ModelRc<slint::SharedString> {
    slint::ModelRc::new(slint::VecModel::from(items.into_iter().map(Into::into).collect::<Vec<slint::SharedString>>()))
}

/// 送去修能選的分類：CATEGORIES 去掉第一個「待判斷」。
fn fix_categories() -> &'static [&'static str] {
    &TaskKinds::CATEGORIES[1..]
}

/// 分類下拉：current 是目前的分類（認得、不是待判斷就先選好），其他是 -1（請選分類）。
fn set_categories(ui: &TestActionWindow, current: Option<&str>) {
    ui.set_categories(strings(fix_categories().iter().map(|s| s.to_string())));
    ui.set_category_hints(strings(TaskKinds::CATEGORY_HINTS[1..].iter().map(|s| s.to_string())));
    let index = TaskKinds::category_index(current).and_then(|i| i.checked_sub(1));
    ui.set_category(index.map_or(-1, |i| i as i32));
}

fn picked_category(ui: &TestActionWindow) -> Option<String> {
    usize::try_from(ui.get_category()).ok().and_then(|i| fix_categories().get(i)).map(|s| s.to_string())
}

/// 把測試結果改成待修復（或待修復段的子狀態）前問分類（Hayaku 1.6.3 起必填、不能是待判斷）。
/// heading：視窗標題（例「F2P-140 按鈕沒反應 → 待修復」）；current：目前的分類，認得就先選好。
/// 回傳的 future 在視窗關掉時完成：None＝取消。
pub fn ask_category(
    heading: &str,
    current: Option<&str>,
) -> impl std::future::Future<Output = Option<String>> + 'static {
    let (tx, rx) = oneshot::channel::<Option<String>>();
    let fut = async move { rx.await.unwrap_or(None) };
    let Some(ui) = dialog::create("選分類", TestActionWindow::new) else {
        let _ = tx.send(None);
        return fut;
    };
    ui.set_fix(false);
    ui.set_ask_comment(false);
    ui.set_window_title("改成待修復".into());
    ui.set_confirm_text("確定".into());
    ui.set_heading(heading.into());
    set_categories(&ui, current);
    let result: Rc<RefCell<Option<String>>> = Rc::default();
    let r = result.clone();
    let id = window_util::keep(
        &ui,
        None,
        OnDrop::new(move || {
            let _ = tx.send(r.borrow_mut().take());
        }),
    );
    {
        let weak = ui.as_weak();
        ui.on_reject(move |_| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(category) = picked_category(&ui) else {
                ui.set_error("請選分類，送去修時不能停在待判斷".into());
                return;
            };
            *result.borrow_mut() = Some(category);
            window_util::close(&ui, id);
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_cancel(move || {
            if let Some(ui) = weak.upgrade() {
                window_util::close(&ui, id);
            }
        });
    }
    window_util::present(&ui, id, Placement::Screen, true, (440.0, 220.0), crate::apply_theme);
    fut
}
