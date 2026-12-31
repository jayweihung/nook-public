//! 互動圖的按鈕（#1452 行動 #376）：會播的圖按下去字要從「播放」變「停」。字是 Rust 給的，
//! 手機的畫面只建一次按鈕，之後要跟著換；回到那一課要先停。

const MATH: &str = include_str!("../../../android/app/src/main/java/org/quarktech/nook/LlmMath.kt");

// mutation：按鈕建好就不換字（原本的錯）、回到那一課沒停 → 紅
#[test]
fn 手機的按鈕跟著換字_回到那一課先停() {
    let press = &MATH[MATH.find("else -> { // 連著的按鈕").unwrap()..];
    let press = &press[..press.find("\n        }\n").unwrap()];
    assert!(
        press.contains("return { j -> button.text = j.optString(\"label\") }"),
        "{press}"
    );
    assert!(MATH.contains("got(set(\"pause\", 0.0))"));
}
