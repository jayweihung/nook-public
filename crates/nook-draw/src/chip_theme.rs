//! 晶片頁（波形、電路圖、版圖）的深色配色：專業 EDA 軟體都是黑底（#719）。
//! 桌面直接拿這幾組餵 `wave`／`gds`／`sch`，不在各處散寫顏色；要切回淺色就換成別組。
use crate::sch::SchColors;
use crate::stats::Colors;
use crate::wave::WaveColors;

/// 基本五色。accent 是綠（波形線、匯流排框、游標值都用它，同 GTKWave／Surfer）
pub const COLORS: Colors = Colors {
    bg: 0x14171c,
    fg: 0xd7dbe0,
    muted: 0x7d8590,
    line: 0x2b313a,
    accent: 0x4ec36e,
};

/// 波形：x 紅、z 黃
pub const WAVE: WaveColors = WaveColors {
    c: COLORS,
    x: 0xff5c57,
    z: 0xe6c34a,
};

/// 電路圖：導線青、元件黃、接腳紅、字淺灰（xschem 深色主題的分法）
pub const SCH: SchColors = SchColors {
    bg: COLORS.bg,
    fg: COLORS.fg,
    muted: COLORS.muted,
    wire: 0x56c8d8,
    symbol: 0xe8c14a,
    pin: 0xe05561,
    text: 0xcfd5dc,
};
