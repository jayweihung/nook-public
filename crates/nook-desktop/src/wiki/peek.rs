//! 滑鼠停在 Wiki 連結上：旁邊浮出那頁的名字和開頭那一段，不用點進去再回來。
//! 家裡的 Wiki 打單頁那支 API（同一頁上看過的記住，換頁就忘），「這台電腦」的只讀硬碟。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::{div, prelude::*, rgb, AnyView, App, Context, FontWeight, Task, Window};
use nook_core::wiki::{self, Peek};

use crate::theme::{self, px, tx};
use crate::ui;

/// 停在內文的連結上多久才去拿：滑過去沒停的不拿
const DELAY: Duration = Duration::from_millis(400);

pub(crate) type Seen = Arc<Mutex<HashMap<String, Peek>>>;
type Load = Arc<dyn Fn(&str) -> Option<Peek> + Send + Sync>;

/// 一份 Wiki 怎麼拿開頭那段、已經看過哪些
#[derive(Clone)]
pub(crate) struct Peeks {
    load: Load,
    seen: Seen,
}

impl Peeks {
    /// `load` 在背景執行緒叫；拿不到回 None，就不出卡片（點連結時會講原因）
    pub(crate) fn new(
        seen: Seen,
        load: impl Fn(&str) -> Option<Peek> + Send + Sync + 'static,
    ) -> Self {
        Self {
            load: Arc::new(load),
            seen,
        }
    }

    /// 內文的連結：元件一滑到就叫，等停住了才拿；不是連到 Wiki 頁的是空的
    pub(crate) fn link(&self, url: &str, cx: &mut App) -> AnyView {
        self.card(wiki::link_slug(url), DELAY, cx)
    }

    /// 頁尾「連到這頁的」：gpui 等停住了才叫，直接拿
    pub(crate) fn chip(&self, slug: &str, cx: &mut App) -> AnyView {
        self.card(Some(slug), Duration::ZERO, cx)
    }

    fn card(&self, slug: Option<&str>, wait: Duration, cx: &mut App) -> AnyView {
        let (me, slug) = (self.clone(), slug.map(str::to_owned));
        cx.new(|cx| Card::new(me, slug, wait, cx)).into()
    }
}

struct Card {
    peek: Option<Peek>,
    /// 換到別的連結，卡片丟掉，還沒拿的就不拿了
    _task: Option<Task<()>>,
}

impl Card {
    fn new(from: Peeks, slug: Option<String>, wait: Duration, cx: &mut Context<Self>) -> Self {
        let task = slug.map(|slug| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let got = cx
                    .background_executor()
                    .spawn(async move {
                        let hit = from.seen.lock().ok()?.get(&slug).cloned();
                        if hit.is_some() {
                            return hit;
                        }
                        let p = (from.load)(&slug)?;
                        from.seen.lock().ok()?.insert(slug, p.clone());
                        Some(p)
                    })
                    .await;
                let _ = this.update(cx, |c, cx| {
                    c.peek = got;
                    cx.notify();
                });
            })
        });
        Self {
            peek: None,
            _task: task,
        }
    }
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(window);
        div().children(self.peek.as_ref().map(|p| {
            let small = || div().text_color(rgb(t.muted));
            // 離滑鼠遠一點，不蓋住正在讀的那行；靠底的會翻到上面，下面也要留
            div().py(px(10.)).px(px(4.)).child(
                ui::card(t)
                    .w(px(340.))
                    .px(px(16.))
                    .py(px(14.))
                    .shadow(ui::card_hover(t))
                    .when(t.dark, |d| d.border_1().border_color(rgb(t.line)))
                    .flex()
                    .flex_col()
                    .text_color(rgb(t.fg))
                    .child(
                        div()
                            .text_size(tx(15.))
                            .line_height(tx(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(p.title.clone()),
                    )
                    .children(
                        p.meta()
                            .map(|m| small().text_size(tx(12.)).line_height(tx(18.)).child(m)),
                    )
                    .children((!p.text.is_empty()).then(|| {
                        div()
                            .pt(px(8.))
                            .text_size(tx(14.))
                            .line_height(tx(22.))
                            .child(p.text.clone())
                    })),
            )
        }))
    }
}
