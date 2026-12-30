//! 電路圖會動（#1452）的畫法：電路圖（[`crate::sch`]）上面疊 [`nook_core::anim`] 算好的線色、點、電壓。
//! 電腦版用；手機拿同一份 Frame 自己在圖上畫。

use std::path::Path;
use std::sync::Arc;

use nook_core::anim::{Anim, Frame, Player, Side};
use nook_core::sch::{Bounds, Camera as Fit, SchView};
use qt_chart::render::text::make_font;
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::sch::{Camera, SchColors, Shape};

/// 一張會動的電路圖：讀好的圖和播到哪
pub struct Circuit {
    pub shapes: Arc<Vec<Shape>>,
    pub player: Player,
}

impl Circuit {
    /// 讀本機的 .sch（符號在旁邊）；讀不懂、對不到後端的線名是 None
    pub fn open(sch: &Path, anim: &Anim) -> Option<Self> {
        let mut view = SchView::open(sch).ok()?;
        let player = Player::new(&view, anim)?;
        let shapes = std::mem::take(&mut view.shapes);
        Some(Self {
            shapes: Arc::new(
                shapes
                    .into_iter()
                    .filter_map(crate::sch::from_core)
                    .collect(),
            ),
            player,
        })
    }

    /// 把 `bounds`（[`Player::bounds`]）整個放進 w×h 的鏡頭
    pub fn fit(bounds: Bounds, w: f64, h: f64) -> Camera {
        let c = Fit::fit(bounds, w, h);
        Camera {
            scale: c.scale,
            ox: c.ox,
            oy: c.oy,
        }
    }
}

pub fn prims(f: &Frame, cam: &Camera, c: &SchColors) -> Vec<Prim> {
    let css = |v: u32| format!("#{:06x}", v & 0xff_ffff);
    let mut out: Vec<Prim> = (f.wires.iter())
        .map(|(w, color)| {
            let (a, b) = (cam.pt(w[0], w[1]), cam.pt(w[2], w[3]));
            Prim::Stroke {
                path: vec![PathOp::MoveTo(a.0, a.1), PathOp::LineTo(b.0, b.1)],
                color: css(*color),
                width: 2.5,
                dash: vec![],
                cap: LineCap::Round,
            }
        })
        .collect();
    out.extend(f.dots.iter().map(|d| {
        let (x, y) = cam.pt(d.0, d.1);
        // 八角形當圓點
        let (r, k) = (2.5, 1.04);
        let ring = [
            (r, k),
            (k, r),
            (-k, r),
            (-r, k),
            (-r, -k),
            (-k, -r),
            (k, -r),
        ];
        let mut path = vec![PathOp::MoveTo(x + r, y - k)];
        path.extend(ring.map(|(dx, dy)| PathOp::LineTo(x + dx, y + dy)));
        Prim::Fill {
            path,
            color: css(c.fg),
        }
    }));
    out.extend(f.labels.iter().map(|l| {
        let (x, y) = cam.pt(l.x, l.y);
        let (x, y, align, baseline) = match l.side {
            Side::Above => (x, y - 3.0, TextAlign::Center, TextBaseline::Bottom),
            Side::Below => (x, y + 13.0, TextAlign::Center, TextBaseline::Alphabetic),
            Side::Right => (x + 4.0, y, TextAlign::Left, TextBaseline::Middle),
        };
        Prim::Text {
            text: l.text.clone(),
            x,
            y,
            font: make_font(12.0, "sans-serif", None),
            color: css(c.fg),
            align,
            baseline,
        }
    }));
    out
}
