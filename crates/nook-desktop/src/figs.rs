//! 回答裡的圖（#778）：Natasha 和老師的回答都在字的下面畫圖。svg 直接畫，書的圖去後端拿；
//! 點圖放大（bigfig.rs），點圖說回那本書、那頁 Wiki。
//! svg 照哪一則記、書的圖照網址記：晚到的不會畫到別則下面。

use std::cell::Cell;
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    canvas, div, point, prelude::*, rgb, size, App, Asset, Bounds, Context, DevicePixels, Div,
    Image, ImageFormat, ImageSource, Pixels, RenderImage, ScrollHandle, SvgRenderer, SvgSize,
    Window,
};
use nook_core::api::ApiError;
use nook_core::lesson::Figure;
use nook_core::look::CHALKBOARD;
use nook_core::spot::{parse, Spot};

use crate::bigfig::BigFig;
use crate::lesson::{chalky, fig_back, fit, svg_image, FIG_H};
use crate::natasha::With;
use crate::picture::{self, Thumb};
use crate::spin::Spin;
use crate::theme::{px, tx, Tokens};
use crate::Root;

/// 圖和上面的字、下面的圖說隔多少
const GAP: f32 = 6.;

/// 圖比字晚到、還沒畫過：什麼時候到的
type Late = Rc<Cell<Option<Instant>>>;

/// 備好的一張
#[derive(Clone)]
pub(crate) struct Pic {
    thumb: Thumb,
    /// 上次畫的那份：換了寬、新的還沒縮好時先用，拉寬拉窄不會閃
    last: Arc<Mutex<Option<Arc<RenderImage>>>>,
}

/// 去後端拿的一張
enum Got {
    Loading,
    Here(Pic, Late),
    /// 沒有這張（或不是圖檔）：不再問
    Gone,
    /// 這次沒拿到，下次拿對話串時再拿
    Missed,
}

/// Natasha、老師各一份；登出、換課整份丟掉
#[derive(Default)]
pub(crate) struct Figs {
    drawn: HashMap<i64, Pic>,
    got: HashMap<String, Got>,
}

impl Figs {
    /// 新來的圖先備好（已經有的不重做），回還要去後端拿的網址
    pub(crate) fn ready<'a>(
        &mut self,
        figs: impl Iterator<Item = (i64, &'a Figure)>,
    ) -> Vec<String> {
        let mut want = Vec::new();
        for (id, f) in figs {
            if let Some(svg) = &f.svg {
                let same = |p: &Pic| p.thumb.image.bytes() == svg.as_bytes();
                if !self.drawn.get(&id).is_some_and(same) {
                    // 邊寫邊畫的那張，存好換了編號還是同一張：接著用，不閃
                    let pic = self.drawn.values().find(|p| same(p)).cloned();
                    let pic = pic.unwrap_or_else(|| {
                        let (w, h) = svg_size(svg).unwrap_or((4., 3.));
                        let image = svg_image(svg);
                        let pic = Pic::from(Thumb { image, w, h });
                        // 換成下一張：畫好之前先留著原本那張
                        if let Some(old) = self.drawn.get(&id) {
                            pic.last().clone_from(&old.last());
                        }
                        pic
                    });
                    self.drawn.insert(id, pic);
                }
            } else if let Some(url) = f.url.as_ref().filter(|_| f.shown()) {
                if !self.got.contains_key(url) {
                    self.got.insert(url.clone(), Got::Loading);
                    want.push(url.clone());
                }
            }
        }
        want
    }

    /// 拿回來了。清掉過（登出、換課）、已經有的不收
    fn arrived(&mut self, url: &str, pic: Result<Option<Thumb>, ApiError>) {
        if let Some(at @ (Got::Loading | Got::Missed)) = self.got.get_mut(url) {
            *at = match pic {
                Ok(Some(p)) => Got::Here(p.into(), Rc::new(Cell::new(Some(Instant::now())))),
                Ok(None) => Got::Gone,
                Err(_) => Got::Missed,
            };
        }
    }

    /// 上次沒拿到的，下次再拿一次
    pub(crate) fn again(&mut self) {
        self.got.retain(|_, g| !matches!(g, Got::Missed));
    }

    /// 這則的圖。還沒到、拿不到是 None：畫面上只有字
    fn of(&self, id: i64, f: &Figure) -> Option<(&Pic, Option<&Late>)> {
        if f.svg.is_some() {
            return Some((self.drawn.get(&id)?, None));
        }
        match self.got.get(f.url.as_ref()?)? {
            Got::Here(p, late) => Some((p, Some(late))),
            _ => None,
        }
    }

    /// 一則回答下面的圖和圖說，寬度用滿（`w`：大概多寬，圖照它縮）。`pin`：捲這一塊時，圖晚到、插在畫面多高（0 到 1）以上，
    /// 就往回捲一樣多，正在看、正在念的不動
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn view(
        &self,
        id: i64,
        f: &Figure,
        w: f32,
        pin: Option<(&ScrollHandle, f32)>,
        spin: Option<&Spin>,
        t: &Tokens,
        cx: &mut Context<Root>,
    ) -> Option<Div> {
        let (p, late) = self.of(id, f)?;
        let key = id as u64;
        let Thumb {
            image,
            w: pw,
            h: ph,
        } = &p.thumb;
        let (big, ratio) = (image.clone(), pw / ph);
        let back = chalky(image).then_some(CHALKBOARD);
        let pic = fig_back(image, t)
            .child(fit(p.at(w.min(FIG_H * ratio)), FIG_H).aspect_ratio(ratio))
            .id(("answer-fig", key))
            .cursor_pointer()
            .tooltip(|w, cx| Tooltip::new("點一下放大").build(w, cx))
            .on_click(move |_, _, cx| cx.set_global(BigFig(Some(big.clone()), back)));
        let what = f.what.as_deref().filter(|w| !w.trim().is_empty());
        let link = (f.link.clone()).and_then(|l| Some((tip(&parse(&l)?), l)));
        let what = what.or(link.as_ref().map(|l| l.0)).map(|w| {
            div()
                .id(("answer-fig-what", key))
                .text_size(tx(12.5))
                .text_color(rgb(t.muted))
                .child(w.to_owned())
                .when_some(link.clone(), |d, (tip, url)| {
                    d.text_color(rgb(t.accent))
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                        .on_click(cx.listener(move |r, _, w, cx| r.natasha_link(&url, w, cx)))
                })
        });
        let keep = pin.zip(late.filter(|l| l.get().is_some()).cloned());
        let keep = keep.map(|((scroll, pin), late)| stay(scroll.clone(), pin, late));
        Some(
            (div().relative().w_full().flex().flex_col().gap(px(GAP)))
                .children(crate::shapes::row(id, f, w, spin, cx))
                .child(pic)
                .children(what)
                .children(keep),
        )
    }
}

/// 她正在寫的那一則的圖。寫好的先畫，後面的字接著長；下一張看得到了才換，拿不到就留著原本那張
#[derive(Default)]
pub(crate) struct Drawing {
    /// 還沒存好，先用這個編號記
    id: i64,
    figs: Vec<Figure>,
}

impl Drawing {
    /// 後端這次回的；沒帶圖不是拿掉
    pub(crate) fn add(&mut self, job: i64, f: Option<Figure>) {
        let new = |f: &Figure| f.shown() && !self.figs.contains(f);
        if let Some(f) = f.filter(new) {
            if f.svg.is_some() {
                self.figs.clear();
            }
            self.id = -job;
            self.figs.push(f);
        }
    }

    pub(crate) fn all(&self) -> impl Iterator<Item = (i64, &Figure)> {
        self.figs.iter().rev().map(|f| (self.id, f))
    }

    pub(crate) fn now(&self, figs: &Figs) -> Option<(i64, &Figure)> {
        self.all().find(|(id, f)| figs.of(*id, f).is_some())
    }
}

impl From<Thumb> for Pic {
    fn from(thumb: Thumb) -> Self {
        let last = Arc::default();
        Pic { thumb, last }
    }
}

impl Pic {
    pub(crate) fn thumb(&self) -> &Thumb {
        &self.thumb
    }

    fn last(&self) -> MutexGuard<'_, Option<Arc<RenderImage>>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 畫成 `w` 寬
    pub(crate) fn at(&self, w: f32) -> ImageSource {
        let p = self.clone();
        ImageSource::Custom(Arc::new(move |window, cx| {
            let w = f32::from(px(w)) * window.scale_factor();
            let new = window.use_asset::<AtWidth>(&(p.thumb.image.clone(), step(w)), cx);
            let mut last = p.last();
            if let Some(new) = new.flatten() {
                *last = Some(new);
            }
            last.clone().map(Ok)
        }))
    }
}

/// 照這麼寬（像素）做：只多不少，拉寬拉窄時不用每一點都重做
fn step(w: f32) -> u32 {
    (w.max(1.) as u32).next_multiple_of(128)
}

/// 圖照畫面上的寬重新做一份。gpui 只會把原本大小的直接縮，縮到一半以下線就斷成一點一點、字也糊掉
enum AtWidth {}

impl Asset for AtWidth {
    type Source = (Arc<Image>, u32);
    type Output = Option<Arc<RenderImage>>;

    fn load(
        (image, w): Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let svg = cx.svg_renderer();
        async move { at_width(&image, w, svg) }
    }
}

fn at_width(image: &Image, w: u32, svg: SvgRenderer) -> Option<Arc<RenderImage>> {
    if image.format == ImageFormat::Svg {
        let w = DevicePixels(w as i32);
        let tree = svg.parse_svg(image.bytes()).ok()?;
        return svg.render_parsed(&tree, SvgSize::Size(size(w, w))).ok();
    }
    let full = image.to_image_data(svg).ok()?;
    let (fw, fh) = (full.size(0).width.0 as u32, full.size(0).height.0 as u32);
    if fw <= w {
        return Some(full);
    }
    let h = (fh as f32 * w as f32 / fw as f32).max(1.) as u32;
    let full = image::RgbaImage::from_raw(fw, fh, full.as_bytes(0)?.to_vec())?;
    let small = image::imageops::resize(&full, w, h, image::imageops::FilterType::CatmullRom);
    Some(Arc::new(RenderImage::new([image::Frame::new(small)])))
}

/// 剛到的圖第一次畫：排完、知道多高了，下一幀往回捲（同 natasha 的 keep_up）
fn stay(scroll: ScrollHandle, pin: f32, late: Late) -> impl IntoElement {
    let look = move |b: Bounds<Pixels>, window: &mut Window, _: &mut App| {
        window.on_next_frame(move |window, _| {
            // 收著的時候到的，打開時已經不是「正在看」
            let new = |at: Instant| at.elapsed() < Duration::from_secs(1);
            if late.take().is_some_and(new) && above(b, scroll.bounds(), pin) {
                let to = scroll.offset();
                scroll.set_offset(point(to.x, to.y - b.size.height - px(GAP)));
                window.refresh();
            }
        });
    };
    canvas(look, |_, _, _, _| {}).absolute().inset_0()
}

/// 圖插在畫面多高以上：下面那些被往下推了
fn above(fig: Bounds<Pixels>, view: Bounds<Pixels>, pin: f32) -> bool {
    fig.top() < view.top() + view.size.height * pin
}

/// 點圖說會去哪；不是 App 裡的那幾種就不能點
fn tip(s: &Spot) -> &'static str {
    match s {
        Spot::Book { .. } => "打開這本書",
        Spot::Wiki(_) => "打開這頁 Wiki",
        Spot::Media { .. } => "打開這集",
        Spot::Chip { .. } => "打開這個設計",
    }
}

/// svg 多寬多高：解開之前就留得出位子，圖出來時字不會再跳一次
pub(crate) fn svg_size(svg: &str) -> Option<(f32, f32)> {
    let tag = svg.get(svg.find("<svg")?..)?;
    let tag = tag.split('>').next()?;
    let attr = |name: &str| {
        let at = tag.find(&format!(" {name}="))? + name.len() + 2;
        let quote = tag[at..].chars().next().filter(|c| "\"'".contains(*c))?;
        tag[at + 1..].split(quote).next()
    };
    let num = |s: &str| s.trim().trim_end_matches("px").parse::<f32>().ok();
    let side = |name| attr(name).and_then(num);
    let own = side("width").zip(side("height")).or_else(|| {
        let v: Vec<f32> = (attr("viewBox")?.split([' ', ',']))
            .filter(|s| !s.is_empty())
            .map_while(num)
            .collect();
        (v.len() == 4).then(|| (v[2], v[3]))
    });
    own.filter(|(w, h)| *w > 0. && *h > 0. && w.is_finite() && h.is_finite())
}

impl Root {
    /// 回答裡的圖先備好；書的圖背景一張一張拿，新的先拿
    pub(crate) fn figs_ready(&mut self, who: With, cx: &mut Context<Self>) {
        let api = match who {
            With::Natasha => self.natasha_api(),
            With::Teacher => self.api.clone(),
        };
        let Some(api) = api else { return };
        let want = match who {
            With::Natasha => self.natasha_want(),
            With::Teacher => self.classroom.seat.as_mut().map_or(Vec::new(), |s| {
                let asks = s.hand.asks.iter().rev();
                (s.hand_figs).ready(asks.filter_map(|a| Some((a.id, a.figure.as_ref()?))))
            }),
        };
        if want.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            for url in want {
                let (a, u) = (api.clone(), url.clone());
                let got = cx
                    .background_executor()
                    .spawn(async move {
                        let b = a.answer_figure(&u)?;
                        Ok::<_, ApiError>(b.and_then(picture::whole))
                    })
                    .await;
                let more = this.update(cx, |r, cx| {
                    let same = r.same_api(&api);
                    if let Some(figs) = r.figs_of(who).filter(|_| same) {
                        figs.arrived(&url, got);
                        cx.notify();
                    }
                    same
                });
                if !more.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    fn figs_of(&mut self, who: With) -> Option<&mut Figs> {
        match who {
            With::Natasha => Some(&mut self.natasha.figs),
            With::Teacher => Some(&mut self.classroom.seat.as_mut()?.hand_figs),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 200"><path d="M0 0H9" stroke="#fff"/></svg>"##;
    const B: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 200"><path d="M0 0H9" stroke="#fff"/></svg>"##;
    const URL: &str = "/api/knowledge/document/1/figure?n=5042";

    fn fig(svg: Option<&str>, url: Option<&str>) -> Figure {
        serde_json::from_value(serde_json::json!({ "tool": "wiki", "svg": svg, "url": url }))
            .unwrap()
    }

    fn thumb() -> Thumb {
        let image = svg_image(A);
        Thumb {
            image,
            w: 4.,
            h: 3.,
        }
    }

    #[test]
    fn 同一張不重做_內容換了才重做() {
        let mut f = Figs::default();
        let (a, b) = (fig(Some(A), None), fig(Some(B), None));
        assert!(f.ready([(1, &a)].into_iter()).is_empty());
        let first = f.of(1, &a).unwrap().0.thumb.image.clone();
        f.ready([(1, &a), (2, &a)].into_iter());
        assert!(Arc::ptr_eq(&first, &f.of(1, &a).unwrap().0.thumb.image));
        // 邊寫邊畫的那張，存好換了編號：接著用同一份
        assert!(Arc::ptr_eq(&first, &f.of(2, &a).unwrap().0.thumb.image));
        f.ready([(1, &b)].into_iter());
        assert_eq!(f.of(1, &b).unwrap().0.thumb.image.bytes(), B.as_bytes());
    }

    #[test]
    fn 書的圖只要一次_拿不到就只有字() {
        let mut f = Figs::default();
        let book = fig(None, Some(URL));
        assert_eq!(f.ready([(1, &book), (2, &book)].into_iter()), [URL]);
        assert!(f.of(1, &book).is_none(), "還沒到");
        assert!(f.ready([(1, &book)].into_iter()).is_empty(), "在拿了");
        f.arrived(URL, Ok(None));
        f.again();
        assert!(f.of(1, &book).is_none());
        assert!(f.ready([(1, &book)].into_iter()).is_empty(), "404 不再問");
    }

    #[test]
    fn 斷線沒拿到的_下次再拿() {
        let mut f = Figs::default();
        let book = fig(None, Some(URL));
        f.ready([(1, &book)].into_iter());
        f.arrived(URL, Err(ApiError::Http(503)));
        assert!(f.ready([(1, &book)].into_iter()).is_empty());
        f.again();
        assert_eq!(f.ready([(1, &book)].into_iter()), [URL]);
        f.arrived(URL, Ok(Some(thumb())));
        assert!(f.of(1, &book).is_some());
    }

    #[test]
    fn 清掉之後才到的不收() {
        let mut f = Figs::default();
        let book = fig(None, Some(URL));
        f.ready([(1, &book)].into_iter());
        f = Figs::default();
        f.arrived(URL, Ok(Some(thumb())));
        assert!(f.of(1, &book).is_none());
    }

    #[test]
    fn 邊寫邊畫_沒帶圖不消失_第二張看得到才換() {
        let (mut d, mut f) = (Drawing::default(), Figs::default());
        let (a, b, book) = (fig(Some(A), None), fig(Some(B), None), fig(None, Some(URL)));
        d.add(7, None);
        assert!(d.now(&f).is_none());
        d.add(7, Some(a.clone()));
        f.ready(d.all());
        assert_eq!(d.now(&f), Some((-7, &a)));
        // 後面幾次沒帶、又帶同一張
        d.add(7, None);
        d.add(7, Some(a.clone()));
        assert_eq!((d.now(&f), d.all().count()), (Some((-7, &a)), 1));
        // 第二張是書的：還在拿、拿不到都留著第一張
        d.add(7, Some(book.clone()));
        assert_eq!(f.ready(d.all()), [URL]);
        assert_eq!(d.now(&f), Some((-7, &a)));
        f.arrived(URL, Ok(Some(thumb())));
        assert_eq!(d.now(&f), Some((-7, &book)));
        d.add(7, Some(b.clone()));
        f.ready(d.all());
        assert_eq!(d.now(&f), Some((-7, &b)));
        // 畫不出來的不算一張
        d.add(7, Some(fig(None, None)));
        assert_eq!(d.now(&f), Some((-7, &b)));
    }

    #[test]
    fn 插在畫面上半的才往回捲() {
        let at = |y, h| Bounds::new(point(px(0.), px(y)), size(px(300.), px(h)));
        let view = at(100., 600.);
        assert!(above(at(-300., 200.), view, 0.5));
        assert!(above(at(399., 200.), view, 0.5));
        assert!(!above(at(401., 200.), view, 0.5));
        // 重念以前那則：在它上面的一律補
        assert!(above(at(650., 200.), view, f32::INFINITY));
    }

    #[test]
    fn svg的寬高() {
        assert_eq!(svg_size(A), Some((640., 200.)));
        let px = r#"<?xml version="1.0"?><svg width="300px" height='150' viewBox="0 0 1 1">"#;
        assert_eq!(svg_size(px), Some((300., 150.)));
        let rel = r#"<svg width="100%" height="100%" viewBox="0,0,30,20">"#;
        assert_eq!(svg_size(rel), Some((30., 20.)));
        assert_eq!(svg_size(r#"<svg stroke-width="2">"#), None);
        assert_eq!(svg_size(r#"<svg viewBox="0 0 0 20">"#), None);
        assert_eq!(svg_size("圖"), None);
    }

    #[test]
    fn 照寬做_只多不少() {
        assert_eq!((step(0.), step(128.), step(577.)), (128, 128, 640));
    }

    #[test]
    fn 照畫面的寬重做_大的縮小_小的不放大() {
        let svg = SvgRenderer::new(Arc::new(()));
        let w = |i: &Image, w| at_width(i, w, svg.clone()).unwrap().size(0);
        let of = |w: i32, h: i32| size(DevicePixels(w), DevicePixels(h));
        assert_eq!(w(&svg_image(A), 1280), of(1280, 400));
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(1000, 500)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png = Image::from_bytes(ImageFormat::Png, png.into_inner());
        assert_eq!(w(&png, 256), of(256, 128));
        assert_eq!(w(&png, 2048), of(1000, 500));
    }
}
