//! Nook 的畫圖核心（nook-chart 管）：Avatar、統計圖、Wiki 內文的 K 線圖。介面見 #311 卡上的 1214-2400-nook-draw元件介面.md。

pub use common_avatar as avatar;

pub mod cmos;
pub mod stats;

pub mod wiki_chart;

pub mod bench;
pub mod board;
pub mod bode;

pub mod wave;

pub mod flow;
pub mod fsm;
pub mod gds;
pub mod gds_image;
pub mod lab;
pub mod math;
pub mod parts;

pub mod play;
pub mod scene;
pub mod sch;

pub mod anim;
pub mod scope;
pub mod shape;

pub mod chip_theme;
