//! src/model/colors.ts 用到的部分：解析 CSS 顏色、對比色。
//! lightweight-charts 用瀏覽器解析顏色；這裡支援 #rgb、#rgba、#rrggbb、#rrggbbaa、rgb()、rgba()、常用色名。

pub type Rgba = [f64; 4];

pub fn parse_color(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        let n = |i: usize, len: usize| {
            u8::from_str_radix(&hex[i..i + len], 16)
                .ok()
                .map(|v| v as f64)
        };
        let d = |v: f64| v * 17.0;
        return match hex.len() {
            3 => Some([d(n(0, 1)?), d(n(1, 1)?), d(n(2, 1)?), 1.0]),
            4 => Some([d(n(0, 1)?), d(n(1, 1)?), d(n(2, 1)?), d(n(3, 1)?) / 255.0]),
            6 => Some([n(0, 2)?, n(2, 2)?, n(4, 2)?, 1.0]),
            8 => Some([n(0, 2)?, n(2, 2)?, n(4, 2)?, n(6, 2)? / 255.0]),
            _ => None,
        };
    }
    if let Some(body) = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("rgb("))
        .and_then(|b| b.strip_suffix(')'))
    {
        let v: Vec<f64> = body
            .split(',')
            .filter_map(|p| p.trim().parse().ok())
            .collect();
        return match v.len() {
            3 => Some([v[0], v[1], v[2], 1.0]),
            4 => Some([v[0], v[1], v[2], v[3]]),
            _ => None,
        };
    }
    match s.to_ascii_lowercase().as_str() {
        "white" => Some([255.0, 255.0, 255.0, 1.0]),
        "black" => Some([0.0, 0.0, 0.0, 1.0]),
        "red" => Some([255.0, 0.0, 0.0, 1.0]),
        "green" => Some([0.0, 128.0, 0.0, 1.0]),
        "transparent" => Some([0.0, 0.0, 0.0, 0.0]),
        _ => None,
    }
}

/// WCAG 相對亮度
fn luminance(c: [f64; 3]) -> f64 {
    let f = |v: f64| {
        let v = v / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
}

/// 半透明的 `top` 疊在不透明的 `base` 上
fn over(top: Rgba, base: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| top[i] * top[3] + base[i] * (1.0 - top[3]))
}

/// 頁面底色（網站 --background）
pub(crate) fn page(dark: bool) -> [f64; 3] {
    if dark {
        [9.0, 9.0, 11.0]
    } else {
        [255.0; 3]
    }
}

/// 色塊上的字：`fg` 對「`fill` 疊在 `page` 上」的對比有 4.5 就照用，不到就換白或黑（取對比高的）
pub(crate) fn readable(fg: &str, fill: &str, page: [f64; 3]) -> String {
    let (Some(f), Some(b)) = (parse_color(fg), parse_color(fill)) else {
        return fg.into();
    };
    let bg = over(b, page);
    let (a, b) = (luminance(over(f, bg)), luminance(bg));
    if (a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5 {
        fg.into()
    } else if 1.05 / (b + 0.05) > (b + 0.05) / 0.05 {
        "#ffffff".into()
    } else {
        "#000000".into()
    }
}

/// generateContrastColors：(背景 `rgb(r, g, b)`, 前景 black/white)
pub fn contrast_colors(background: &str) -> (String, String) {
    let c = parse_color(background).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let gray = 0.199 * c[0] + 0.687 * c[1] + 0.114 * c[2];
    (
        format!("rgb({}, {}, {})", c[0], c[1], c[2]),
        if gray > 160.0 {
            "black".into()
        } else {
            "white".into()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // 預期值：照 colors.ts 的灰階公式手算；#ef5350、#26a69a 另外由 render.json（jsdom）驗過
    #[test]
    fn contrast() {
        assert_eq!(
            contrast_colors("#ef5350"),
            ("rgb(239, 83, 80)".to_string(), "white".to_string())
        );
        assert_eq!(
            contrast_colors("#26a69a"),
            ("rgb(38, 166, 154)".to_string(), "white".to_string())
        );
        assert_eq!(contrast_colors("#FFEB3B").1, "black");
    }
}
