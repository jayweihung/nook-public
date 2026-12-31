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
        BrainCircuit,
        Captions,
        ChartNoAxesColumn,
        CloudOff,
        CornerDownRight,
        Download,
        FileCode,
        Flag,
        Flame,
        FolderPlus,
        GraduationCap,
        Hand,
        Headphones,
        Highlighter,
        House,
        Layers,
        LibraryBig,
        ListChecks,
        ListFilter,
        ListTree,
        LogOut,
        MessageCircle,
        Mic,
        MonitorSmartphone,
        NotebookPen,
        Pin,
        PinOff,
        Radio,
        Repeat1,
        RotateCcw,
        Rss,
        SkipBack,
        SlidersHorizontal,
        Telescope,
        Trash,
        Upload,
        Volume2,
        VolumeX,
        X,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(std::fs::read_to_string(p).unwrap());
            }
        }
    }

    // mutation：從 Extra 拿掉 FolderPlus → 按鈕上的圖示是空白的，畫面不會報錯
    #[test]
    fn 畫面用到的圖示都有帶() {
        let mut src = Vec::new();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        walk(std::path::Path::new(dir), &mut src);
        let have = Assets.list("icons/").unwrap();
        let mut seen = 0;
        for name in src.iter().flat_map(|s| s.split("Lucide::").skip(1)) {
            let name: String = (name.chars())
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
                continue;
            }
            let mut path = String::from("icons/");
            for (i, c) in name.chars().enumerate() {
                if i > 0 && !c.is_ascii_lowercase() {
                    path.push('-');
                }
                path.push(c.to_ascii_lowercase());
            }
            path.push_str(".svg");
            assert!(
                have.iter().any(|h| h == path.as_str()),
                "{name} 沒帶：加進 Extra"
            );
            seen += 1;
        }
        assert!(seen > 40, "只找到 {seen} 個，掃的寫法要跟著改");
    }
}
