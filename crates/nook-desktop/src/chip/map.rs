//! 晶片全圖（#1452）：從認零件到自己的晶片，跟 LLM 頁同一種地圖（`nook_core::llm::map`、[`crate::course`]）。
//! 沒開檔時右邊先看它；點一課開範例、十二站、LLM 頁的課或 Wiki。後端還沒有這張就照舊列「照順序學」。

use std::collections::HashMap;
use std::path::Path;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::Sizable;
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, Div, FontWeight, SharedString};
use nook_core::llm::map::{home, Fetch, Go, Map, Tour, CHIP};

use super::journey::Jr;
use crate::course::Folds;
use crate::theme::{px, tx, Tokens};
use crate::wiki::today;
use crate::{course, late, ui, Root, Section};

const KEY: &str = "chip-map";
const NO_STATION: &str = "這一站還沒準備好";

#[derive(Default)]
pub(super) struct Panel {
    /// 只用全圖那半：課開在各自的頁
    tour: Tour,
    /// 哪一天拿的；答了題就清掉，下次畫再拿
    asked: Option<i64>,
    note: Option<SharedString>,
    /// 點了十二站的一站、站還沒讀到：讀到就開
    want: Option<String>,
    /// 按過標題的段：開著還是收著
    folds: HashMap<String, bool>,
    scroll: gpui_kit::ScrollHandle,
}

impl Root {
    pub(crate) fn cm_map(&self) -> Option<&Map> {
        self.chip.map.tour.map.as_ref()
    }

    /// 有全圖，或第一次在拿：照順序學、今天這一站都先不列，免得回來時整頁換掉
    pub(super) fn cm_takes(&self) -> bool {
        self.cm_map().is_some() || self.chip.map.tour.map_at == Fetch::Wait
    }

    /// 全圖讀不到：照舊的清單上面寫原因、再試
    pub(super) fn cm_bad(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let (None, Fetch::Fail(e)) = (self.cm_map(), &self.chip.map.tour.map_at) else {
            return None;
        };
        Some(
            (div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(12.)))
            .text_size(tx(13.))
            .text_color(rgb(t.warn))
            .child(format!("晶片全圖讀不到：{e}"))
            .child(late::retry(KEY, cx, Self::cm_load)),
        )
    }

    /// 做完題、上完課：下次畫全圖再拿一次
    pub(crate) fn cm_changed(&mut self) {
        self.chip.map.asked = None;
    }

    /// 全圖今天還沒拿過就拿
    pub(crate) fn cm_need(&mut self, cx: &mut Context<Self>) {
        if self.chip.map.asked != Some(today()) && self.api.is_some() {
            self.cm_load(cx);
        }
    }

    /// 每次畫晶片頁之前
    pub(super) fn cm_tick(&mut self, cx: &mut Context<Self>) {
        self.cm_need(cx);
        self.cm_station(cx);
        self.lab_tick(cx);
        self.mychip_tick(cx);
    }

    /// 等著開的那一站：站讀到了就開；讀不到、沒有這一站，回最上面寫原因（地圖很長，捲下去看不到）
    fn cm_station(&mut self, cx: &mut Context<Self>) {
        if self.chip.jr.loading {
            return;
        }
        let Some(key) = self.chip.map.want.take() else {
            return;
        };
        match self.chip.jr.study.all.find(&key) {
            Some(at) => self.jr_open(Jr::Chip, at, cx),
            None => {
                let why = self.chip.jr.note.clone();
                let p = &mut self.chip.map;
                p.note = Some(why.unwrap_or_else(|| NO_STATION.into()));
                (p.scroll).set_offset(gpui_kit::point(px(0.), px(0.)));
            }
        }
    }

    fn cm_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let w = self.wait(KEY, cx);
        let p = &mut self.chip.map;
        p.asked = Some(today());
        let n = p.tour.ask_map();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.chip_map() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.same_api(&api) && r.newest(KEY, w) {
                    r.chip.map.tour.got_map(n, got);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 開一課（過關作品也是）
    pub(crate) fn cm_open(&mut self, key: String, cx: &mut Context<Self>) {
        self.cm_go(key, None, cx);
    }

    /// `again`：從「今天再考」來的那題
    fn cm_go(&mut self, key: String, again: Option<String>, cx: &mut Context<Self>) {
        (self.chip.map.note, self.chip.map.want) = (None, None);
        // 全圖還沒拿到（重開接回來的）也認得晶片課
        let own = (home(&key) == CHIP).then_some(Go::Llm);
        let to = self.cm_map().and_then(|m| m.go(&key)).or(own);
        // 從一課按「下一課」到範例、學習路的站：先收起那課回晶片頁，不然開好了還蓋在下面看不到
        if matches!(to, Some(Go::Example | Go::Station)) && self.map_chip() {
            self.map_close(cx);
            // 晶片頁本來停在「我的晶片」、實驗桌、別的範例的，也收掉：開好之前看到的是全圖
            self.mychip_keep();
            let p = &mut self.chip;
            (p.cur, p.drag, p.own, p.lab.on, p.jr.open) = (None, None, false, false, false);
            (p.mine.on, p.mine.course, p.mine.note) = (false, None, None);
        }
        match to {
            Some(Go::Example) => self.chip_lesson(&key, again.is_some(), cx),
            Some(Go::Station) => {
                let j = &self.chip.jr;
                if j.study.all.find(&key).is_none() && !j.loading {
                    self.jr_load(Jr::Chip, cx);
                }
                self.chip.map.want = Some(key);
                self.cm_station(cx);
            }
            Some(Go::Llm) => {
                self.go(Section::Llm, cx);
                self.map_from_chip(key, again, cx);
            }
            Some(Go::Wiki) => {
                self.go(Section::Wiki, cx);
                self.open_wiki(key, true, cx);
            }
            None => {}
        }
        cx.notify();
    }

    /// 全圖那頁；還沒有這張是 None（照舊列照順序學的）
    pub(super) fn cm_page(&self, w: f32, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let body = self.cm_body(w, t, cx)?;
        Some(
            div()
                .id("chip-map")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.chip.map.scroll)
                .child(body.pb(px(32.)).pt(px(1.)).px(px(1.)))
                .into_any_element(),
        )
    }

    /// 全圖本身，不帶捲動；窄視窗放在左欄裡一起捲
    pub(super) fn cm_body(&self, w: f32, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let p = &self.chip.map;
        let muted = |s: String| div().text_size(tx(13.)).text_color(rgb(t.muted)).child(s);
        if self.cm_map().is_none() && p.tour.map_at == Fetch::Wait {
            let wait =
                (self.late(KEY, t, cx, Self::cm_load)).unwrap_or_else(|| muted("載入中…".into()));
            return Some(div().child(wait));
        }
        let m = self.cm_map()?;
        let go = m.now().map(|k| {
            Button::new("chip-map-go")
                .primary()
                .small()
                .label("接著學")
                .on_click(cx.listener(move |r, _, _, cx| r.cm_open(k.clone(), cx)))
        });
        let stale = match &p.tour.map_at {
            Fetch::Fail(e) => Some(
                (div().flex().flex_wrap().items_center().gap(px(8.)))
                    .child(muted(format!("沒更新成：{e}")))
                    .child(late::retry(KEY, cx, Self::cm_load)),
            ),
            _ => None,
        };
        // 剛點的那課還在下載、沒打開
        let e = &self.chip.ex;
        let busy = (e.fetching.is_some() || p.want.is_some()).then(|| muted("打開中…".into()));
        let bad = (e.bad.as_ref().map(|b| b.1.clone()))
            .or_else(|| p.note.clone())
            .map(|s| div().text_size(tx(13.)).text_color(rgb(t.warn)).child(s));
        let next = (m.next_line()).unwrap_or_else(|| "全部的課都上完了".into());
        let head = ui::card(t)
            .flex_none()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(muted(format!("{} · {}", m.title, m.progress())).text_size(tx(12.)))
            .child(
                (div().text_size(tx(20.)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(m.chip_head()),
            )
            .child(
                (div().flex().flex_wrap().items_center().gap(px(12.)))
                    .child(super::examples::para(&next))
                    .children(go),
            )
            .children(course::again(
                m,
                self.all_due,
                "chip",
                t,
                cx,
                |r, lab, lesson, cx| r.cm_go(lesson, Some(lab), cx),
            ))
            .children(stale)
            .children(busy)
            .children(bad);
        let folds = Folds {
            at: &p.folds,
            flip: |r, key, on, cx| {
                r.chip.map.folds.insert(key, on);
                cx.notify();
            },
        };
        let doors: Vec<Div> = (self.lab_door(t, cx).into_iter())
            .chain(self.mychip_door(t, cx))
            .collect();
        let rails = course::rails(m, "chip", Some(w), Some(&folds), Self::cm_open, t, cx);
        Some(
            (div().flex().flex_col().gap(px(24.)))
                .child(head)
                .children(
                    (!doors.is_empty())
                        .then(|| div().flex().flex_col().gap(px(8.)).children(doors)),
                )
                .children((!m.one.is_empty()).then(|| muted(m.one.clone())))
                .child((div().flex().flex_col().gap(px(8.))).children(rails)),
        )
    }

    /// 左欄：開著一課時列同一段的課，換課不用回全圖。不在全圖上的範例是 None
    pub(super) fn cm_side(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let m = self.cm_map()?;
        let key = self.ex_picked()?.id.clone();
        let rail = m.rail_at(&key)?;
        let dots: Vec<_> = (rail.steps.iter())
            .flat_map(|s| {
                (s.lessons.iter().map(|d| (d, false))).chain(s.gate.iter().map(|g| (g, true)))
            })
            .map(|(d, gate)| {
                let mut d = d.clone();
                // 這裡亮的是開著的那課，不是下一課
                d.now = d.key == key;
                course::dot(&d, gate, "chip-side", Self::cm_open, t, cx)
            })
            .collect();
        Some(
            (div().flex().flex_col().gap(px(4.)).pt(px(4.)))
                .child(
                    (div().text_size(tx(12.)).text_color(rgb(t.muted)))
                        .child(format!("{}　{}", rail.title, rail.progress)),
                )
                .child((div().flex().flex_wrap().gap(px(2.))).children(dots)),
        )
    }

    /// 開著一課時上面那排的「下一課」
    pub(super) fn cm_next(&self, path: &Path, cx: &mut Context<Self>) -> Option<Button> {
        let d = self.cm_map()?.after(&self.ex_here(path)?.id)?;
        Some(
            Button::new("chip-map-next")
                .ghost()
                .small()
                .icon(Lucide::ArrowRight)
                .label("下一課")
                .tooltip(d.title)
                .on_click(cx.listener(move |r, _, _, cx| r.cm_open(d.key.clone(), cx))),
        )
    }

    /// 給 Natasha：全圖做到哪
    pub(crate) fn cm_seen(&self) -> Option<Vec<String>> {
        self.cm_map().map(Map::chip_seen)
    }
}

#[cfg(test)]
mod tests {
    use crate::swap::tests::root;

    /// 一課照種類開到對的地方；十二站還沒讀到要說一聲，不能點了沒反應
    #[gpui_kit::test]
    fn lesson_opens_where_it_lives(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        r.update(cx, |r, cx| {
            let m = nook_core::llm::map::chip_sample_json();
            let n = r.chip.map.tour.ask_map();
            (r.chip.map.tour).got_map(n, Ok(Some(serde_json::from_value(m).unwrap())));
            r.section = crate::Section::Chip;
            r.chip.jr.loading = true;
            r.cm_open("synth".into(), cx);
            assert_eq!(r.chip.map.want.as_deref(), Some("synth"), "還在讀：先記著");
            assert!(!r.chip.jr.open);
            r.chip.jr.loading = false;
            r.cm_station(cx);
            assert_eq!(r.chip.map.note.as_deref(), Some(super::NO_STATION));
            r.chip.jr.study.all = serde_json::from_value(serde_json::json!({
                "stations": [{"key": "rtl"}, {"key": "synth"}]}))
            .unwrap();
            r.cm_open("synth".into(), cx);
            assert!(r.chip.map.note.is_none());
            assert!(r.chip.jr.open && r.chip.jr.study.at == 1);
            r.cm_open("spec".into(), cx);
            assert!(r.section == crate::Section::Llm);
            // 晶片的一課按「下一課」：範例、站都在晶片頁
            for next in ["rc-charge", "synth"] {
                r.section = crate::Section::Llm;
                r.llm.map.tour.ask_lesson("chip-divider-01");
                r.map_mark_chip();
                (r.chip.mine.on, r.chip.lab.on) = (true, true);
                r.cm_open(next.into(), cx);
                assert!(r.section == crate::Section::Chip && !r.map_chip(), "{next}");
                assert!(
                    !r.chip.mine.on && !r.chip.lab.on,
                    "{next}：上次停的那頁收掉"
                );
            }
        });
    }

    /// 晶片全圖點進來的課：左欄亮「晶片」；按「晶片」回全圖、從別頁按回那課、按「LLM」是 LLM 的全圖
    // mutation：visit 直接 go → 按「LLM」還停在晶片的課
    #[gpui_kit::test]
    fn chip_lesson_belongs_to_chip(cx: &mut gpui_kit::TestAppContext) {
        use crate::Section;
        let (r, cx) = root(cx);
        r.update(cx, |r, cx| {
            let open = |r: &mut crate::Root, cx: &mut _| {
                r.section = Section::Llm;
                r.llm.map.tour.ask_lesson("chip-resistor-01");
                r.map_mark_chip();
                assert!(r.face() == Section::Chip);
                let _: &mut gpui_kit::Context<crate::Root> = cx;
            };
            open(r, cx);
            r.visit(Section::Wiki, cx);
            assert!(r.face() == Section::Wiki);
            r.visit(Section::Chip, cx);
            assert!(r.section == Section::Llm && r.map_chip(), "回那課");
            r.visit(Section::Chip, cx);
            assert!(r.section == Section::Chip && !r.map_chip(), "回全圖");
            open(r, cx);
            r.visit(Section::Llm, cx);
            assert!(r.face() == Section::Llm && !r.map_chip());
        });
    }
}
