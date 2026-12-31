//! 回答還在寫的時候（#1192）：後端送來的字原樣帶連結和圖片，還沒存好、出處也還沒核過。
//! 連結不能點、圖片不載入，等正式的那份才照原本的規則開。畫面編不進 Linux 的測試機，這裡看原始碼

const NATASHA: &str = include_str!("../../nook-desktop/src/natasha.rs");
const HAND: &str = include_str!("../../nook-desktop/src/hand.rs");
const RICH: &str = include_str!("../../../android/app/src/main/java/org/quarktech/nook/Rich.kt");
const CHAT: &str =
    include_str!("../../../android/app/src/main/java/org/quarktech/nook/NookActivity.kt");
const SEAT: &str = include_str!("../../../android/app/src/main/java/org/quarktech/nook/Lesson.kt");

#[test]
fn 電腦版_還在寫時連結不能點_圖片都不載入() {
    for (src, gate, fade) in [
        (NATASHA, "let ok = !writing && ", ".stream_fade(writing)"),
        (HAND, "(!running && opens(", ".stream_fade(running)"),
    ] {
        let view = &src[src.find(fade).unwrap()..];
        let view = &view[..view.find(".on_link_click(").unwrap()];
        assert!(view.contains(gate), "{view}");
        // 圖只有一個來源：我們自己排的公式（`Laid::pictures`，#1498），其他網址一律不抓
        let pictures = view.split(".image_source(").nth(1).unwrap();
        assert!(
            pictures.trim_start().starts_with("laid.pictures("),
            "{view}"
        );
    }
    let pictures = &NATASHA[NATASHA.find("fn pictures(").unwrap()..];
    let pictures = &pictures[..pictures.find("\n    }\n").unwrap()];
    assert!(pictures.contains("match maths.at(url, size, &color) {"));
    assert!(pictures.contains("None => ImageSource::Custom(Arc::new(|_, _| None)),"));
    assert_eq!(pictures.matches("ImageSource::").count(), 2, "{pictures}");
}

#[test]
fn 手機_還在寫時連結只上色() {
    assert!(RICH.contains("\"a\" -> if (live) listOf(ForegroundColorSpan("));
    assert_eq!(RICH.matches("listOf(Link(").count(), 1);
    assert!(CHAT.contains("live = line < 0 || natTail?.line == line)"));
    assert!(SEAT.contains("live = running)"));
}
