//! 「從原理推」「實際接」分頁（#1452）：整頁都是字的那幾頁（[`Leaf`]）。
//! 內容是 Markdown 加 LaTeX，跟 Wiki 頁、本機 Natasha 的回答同一種排法（[`Body`]）。

use std::path::Path;
use std::sync::Arc;

use gpui_kit::{div, prelude::*, AnyElement, Context, FontWeight, Task};
use nook_core::eda::{self, Leaf};
use nook_core::wiki;

use crate::theme::{px, tx, Tokens};
use crate::wiki::{Body, Figs, Maths};
use crate::Root;

/// 一行太長不好讀，跟手機的 Wiki 頁一樣寬
const WIDE: f32 = 720.;

#[derive(Default)]
pub(super) struct Page {
    /// 分頁停在這裡（`about` 也開著時才算）
    pub(super) on: Option<Leaf>,
    title: String,
    /// 排的是哪一份
    md: String,
    laid: Option<Laid>,
    charts: crate::chart::Charts,
    task: Option<Task<()>>,
}

struct Laid {
    sections: Vec<wiki::Section>,
    figs: Figs,
    maths: Arc<Maths>,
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

    /// 打開；排版（數學式、流程圖）在背景做，同一份不重排
    pub(super) fn leaf_open(&mut self, leaf: Leaf, cx: &mut Context<Self>) {
        let page = (self.chip.cur.as_ref())
            .and_then(|d| self.ex_here(d.path()))
            .and_then(|x| x.leaf(leaf));
        let Some((title, md)) = page else { return };
        let p = &mut self.chip.leaf;
        p.title = title;
        (self.chip.about, p.on) = (true, Some(leaf));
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
                r.chip.leaf.laid = Some(Laid {
                    sections,
                    figs: Figs::new(figs),
                    maths: Maths::new(maths),
                });
                cx.notify();
            });
        }));
    }

    pub(super) fn leaf_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity().downgrade();
        let body = self.chip.leaf.laid.as_ref().map(|p| {
            Body {
                figs: &p.figs,
                maths: &p.maths,
                imgs: &Default::default(),
                charts: &self.chip.leaf.charts,
                zoom: 0.875,
                link: Arc::new(move |url, cx| {
                    let _ = me.update(cx, |r, cx| r.leaf_link(&url, cx));
                }),
                peeks: None,
            }
            .parts("chip-leaf", &p.sections, t)
        });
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
