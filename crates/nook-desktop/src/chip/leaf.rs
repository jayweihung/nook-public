//! 「從原理推」「實際接」分頁（#1452）：整頁都是字的那幾頁（[`Leaf`]）。
//! 內容是 Markdown 加 LaTeX（[`Prose`]，晶片課的推導也用），跟 Wiki 頁、本機 Natasha 的回答同一種排法（[`Body`]）。

use std::path::Path;
use std::sync::Arc;

use gpui_kit::{div, prelude::*, AnyElement, Context, FontWeight, Task};
use nook_core::eda::{self, Leaf};
use nook_core::wiki;

use crate::theme::{px, tx, Tokens};
use crate::wiki::{Body, Figs, Maths};
use crate::Root;

/// 一行太長不好讀，跟手機的 Wiki 頁一樣寬
pub(crate) const WIDE: f32 = 720.;

/// 一段 Markdown 加數學式排好的樣子：範例的分頁、晶片課的「從原理推」（llm/map.rs）都用這份
#[derive(Default)]
pub(crate) struct Prose {
    /// 排的是哪一份
    md: String,
    laid: Option<Laid>,
    charts: crate::chart::Charts,
    task: Option<Task<()>>,
}

#[derive(Default)]
pub(super) struct Page {
    /// 分頁停在這裡（`about` 也開著時才算）
    pub(super) on: Option<Leaf>,
    title: String,
    prose: Prose,
}

struct Laid {
    sections: Vec<wiki::Section>,
    figs: Figs,
    maths: Arc<Maths>,
}

impl Prose {
    /// 還沒排好是 None
    pub(crate) fn view(
        &self,
        id: &'static str,
        t: &Tokens,
        cx: &mut Context<Root>,
    ) -> Option<Vec<AnyElement>> {
        let me = cx.entity().downgrade();
        let p = self.laid.as_ref()?;
        let body = Body {
            figs: &p.figs,
            maths: &p.maths,
            imgs: &Default::default(),
            charts: &self.charts,
            zoom: 0.875,
            link: Arc::new(move |url, cx| {
                let _ = me.update(cx, |r, cx| r.leaf_link(&url, cx));
            }),
            peeks: None,
        };
        let parts = body.parts(id, &p.sections, t);
        Some(
            parts
                .into_iter()
                .map(IntoElement::into_any_element)
                .collect(),
        )
    }
}

impl Root {
    /// 開著的檔所屬的範例有哪幾頁
    pub(super) fn leaves(&self, path: &Path) -> Vec<Leaf> {
        self.ex_here(path).map(|x| x.leaves()).unwrap_or_default()
    }

    /// 停在哪一頁
    pub(super) fn leaf_now(&self) -> Option<Leaf> {
        self.chip.leaf.on.filter(|_| self.chip.about)
    }

    /// 停在這種頁時給 Natasha 的那句
    pub(super) fn leaf_say(&self) -> Option<Vec<String>> {
        Some(self.leaf_now()?.say(&self.chip.leaf.title))
    }

    /// 打開
    pub(super) fn leaf_open(&mut self, leaf: Leaf, cx: &mut Context<Self>) {
        let page = (self.chip.cur.as_ref())
            .and_then(|d| self.ex_here(d.path()))
            .and_then(|x| x.leaf(leaf));
        let Some((title, md)) = page else { return };
        let p = &mut self.chip.leaf;
        p.title = title;
        (self.chip.about, p.on) = (true, Some(leaf));
        self.prose_lay(|r| &mut r.chip.leaf.prose, md, cx);
    }

    /// 排版（數學式、流程圖）在背景做，同一份不重排
    pub(crate) fn prose_lay(
        &mut self,
        at: fn(&mut Root) -> &mut Prose,
        md: String,
        cx: &mut Context<Self>,
    ) {
        let p = at(self);
        if p.md == md {
            return;
        }
        (p.md, p.laid) = (md.clone(), None);
        p.task = Some(cx.spawn(async move |this, cx| {
            let work = async move {
                let none = Default::default();
                let (md, figs, maths) = wiki::prepare(&md, &none, &Default::default());
                (wiki::sections(&md), figs, maths)
            };
            let (sections, figs, maths) = cx.background_executor().spawn(work).await;
            let _ = this.update(cx, |r, cx| {
                at(r).laid = Some(Laid {
                    sections,
                    figs: Figs::new(figs),
                    maths: Maths::new(maths),
                });
                cx.notify();
            });
        }));
    }

    pub(super) fn leaf_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let body = self.chip.leaf.prose.view("chip-leaf", t, cx);
        div()
            .id(self.chip.leaf.on.map_or("chip-leaf", Leaf::key))
            .size_full()
            .overflow_y_scroll()
            .text_size(tx(14.))
            .child(
                (div().w_full().max_w(px(WIDE)).flex().flex_col())
                    .pb(px(24.))
                    .children((!self.chip.leaf.title.is_empty()).then(|| {
                        (div().text_size(tx(20.)).font_weight(FontWeight::SEMIBOLD))
                            .child(self.chip.leaf.title.clone())
                    }))
                    .children(body.into_iter().flatten()),
            )
            .into_any_element()
    }

    /// 內文的連結：Wiki 那一節在 App 裡開，外面的用瀏覽器開
    fn leaf_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Some((slug, at)) = eda::Deep::of_link(url) {
            self.open_wiki_at(slug.to_owned(), at.map(str::to_owned), cx);
            self.go(crate::Section::Wiki, cx);
        } else if url.starts_with("https://") {
            cx.open_url(url);
        }
    }
}
