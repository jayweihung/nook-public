//! 圖示：元件庫預設那組，加上這裡列的幾個 Lucide（整套有一千多個，不全帶）。
//! 要用新的：名字加進 [`Extra`] 那排，畫的地方用 `gpui_kit::assets::IconName`。

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    Extra,
    [
        ArrowDownWideNarrow,
        AudioLines,
        BookOpenText,
        Captions,
        ChartNoAxesColumn,
        CloudOff,
        Download,
        Flame,
        GraduationCap,
        Hand,
        Headphones,
        Highlighter,
        House,
        Layers,
        LibraryBig,
        ListFilter,
        LogOut,
        MessageCircle,
        Mic,
        NotebookPen,
        Radio,
        Repeat1,
        Rss,
        Telescope,
        Trash,
        Volume2,
        VolumeX,
    ]
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match Extra.load(path)? {
            Some(x) => Ok(Some(x)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut v = Extra.list(path)?;
        v.extend(gpui_kit::assets::Assets.list(path)?);
        Ok(v)
    }
}
