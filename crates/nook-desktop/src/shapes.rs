//! 回答裡的零件立體圖（#1497）：電路符號上面一排可以拖著轉的零件，模型是 App 自己帶的。
//! 沒人碰的是一張畫好的圖（同一種零件只畫一次）；抓住哪一個才開它的畫圖執行緒，一次一個，放手就不再畫。

use std::sync::{Arc, Mutex, PoisonError};

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    div, img, prelude::*, rgb, App, Asset, Context, Div, ImageSource, MouseButton, MouseDownEvent,
    RenderImage, SharedString,
};
use nook_core::lesson::Figure;
use nook_draw::avatar::prop;
use nook_draw::avatar::render::{Gpu, Offscreen};
use nook_draw::parts::Shape;

use crate::spin::{self, Spin};
use crate::theme::px;
use crate::Root;

/// 一個最大多大、最小多寬（再窄就排成兩排）
const SIDE: f32 = 200.;
const LEAST: f32 = 104.;
const GAP: f32 = 8.;

fn seat(r: &mut Root) -> &mut Option<Spin> {
    &mut r.fig_spin
}

/// 一排放幾個：放得下就跟下面的符號一欄對一欄
fn columns(n: usize, w: f32) -> usize {
    let each = (w + GAP) / n.max(1) as f32 - GAP;
    if n > 2 && each < LEAST {
        2
    } else {
        n.max(1)
    }
}

/// 打開時的樣子
enum Still {}

impl Asset for Still {
    type Source = Shape;
    type Output = Option<Arc<RenderImage>>;

    fn load(
        shape: Self::Source,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let draw = move || still(&shape);
        async move { draw() }
    }
}

fn still(shape: &Shape) -> Option<Arc<RenderImage>> {
    // 一排好幾個只開一次 GPU
    static KIT: Mutex<Option<Gpu>> = Mutex::new(None);
    let model = shape.part()?.model;
    let mut kit = KIT.lock().unwrap_or_else(PoisonError::into_inner);
    if kit.as_ref().is_none_or(Gpu::lost) {
        *kit = Some(Gpu::open().ok()?);
    }
    let mut gpu = Offscreen::on(kit.as_ref()?, &model, spin::CANVAS, spin::CANVAS).ok()?;
    spin::shot(&mut gpu, &model, spin::START)
}

/// 這張圖的零件；沒有、有 App 不認得的是 None
pub(crate) fn row(
    id: i64,
    f: &Figure,
    w: f32,
    spin: Option<&Spin>,
    cx: &mut Context<Root>,
) -> Option<Div> {
    let all = Shape::all(&f.parts);
    if all.is_empty() {
        return None;
    }
    let cols = columns(all.len(), w);
    let tile = |i: usize, s: &Shape, cx: &mut Context<Root>| {
        let who = format!("{id}/{i}/{s:?}");
        let now = spin.filter(|x| x.is(&who)).and_then(Spin::frame);
        let pic = now.map(ImageSource::Render).unwrap_or_else(|| {
            let s = s.clone();
            ImageSource::Custom(Arc::new(move |window, cx| {
                window.use_asset::<Still>(&s, cx).flatten().map(Ok)
            }))
        });
        let (shape, name) = (s.clone(), s.name());
        let face = (div().id(SharedString::from(format!("shape-{who}"))))
            .w_full()
            .max_w(px(SIDE))
            .aspect_ratio(1.)
            .rounded(px(crate::ui::CARD_R))
            .overflow_hidden()
            .bg(rgb(prop::PAPER))
            .cursor_grab()
            .tooltip(move |w, cx| Tooltip::new(format!("{name}，拖著可以轉")).build(w, cx))
            .on_mouse_down(MouseButton::Left, crate::ui::own_drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |r, ev: &MouseDownEvent, _, cx| {
                    let s = shape.clone();
                    let get = move || Some(s.part()?.model);
                    r.spin_open(seat, who.clone(), String::new(), get, cx);
                    r.spin_grab(seat, Some(ev.position), cx);
                }),
            )
            .child(img(pic).size_full());
        div().flex_1().min_w_0().flex().justify_center().child(face)
    };
    let mut rows = div().w_full().flex().flex_col().gap(px(GAP));
    for (n, line) in all.chunks(cols).enumerate() {
        let tiles: Vec<_> = (line.iter().enumerate())
            .map(|(i, s)| tile(n * cols + i, s, cx))
            .collect();
        // 三個排成兩排：最後一個不要變兩倍寬
        let rest = (tiles.len()..cols).map(|_| div().flex_1());
        rows = rows.child(div().flex().gap(px(GAP)).children(tiles).children(rest));
    }
    // 標了哪個部位，下面的符號圖用同一種綠寫著
    Some(rows)
}

impl Root {
    /// 拖著回答裡的零件時接在整個視窗上：滑鼠跑出那一格也照樣跟
    pub(crate) fn shapes_follow<D: InteractiveElement>(&self, d: D, cx: &mut Context<Self>) -> D {
        let held = self.fig_spin.as_ref().is_some_and(Spin::held);
        spin::follow(d, held, seat, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 窄的時候排成兩排() {
        assert_eq!((columns(1, 90.), columns(2, 150.)), (1, 2));
        assert_eq!((columns(3, 340.), columns(3, 300.)), (3, 2));
        assert_eq!((columns(4, 450.), columns(4, 420.)), (4, 2));
    }
}
