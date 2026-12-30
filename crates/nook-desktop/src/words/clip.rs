//! 聽原句：就是那一集的那幾秒，用影音那個藏著的播放器頁放，不剪檔。
//! 只有沒開一集的時候有得按（單字庫頁），所以不會跟影音搶；算在 media_loud 裡，Natasha「一直聊」照影音的規則讓。

use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::{div, prelude::*, rgb, Context, Div, Task, Window};
use nook_core::api::ApiError;
use nook_core::media::{play_js, PlayerMsg};
use nook_core::words::Line;

use crate::theme::{px, tx, Tokens};
use crate::Root;

/// 比平常久就說一聲
const SLOW: Duration = Duration::from_secs(8);
/// 跳到那一秒可能差一點點（毫秒）
const NEAR: i64 = 700;

pub(super) struct Clip {
    /// 那句的字：畫面上哪一顆鈕是它
    text: String,
    video_id: Option<String>,
    from: i64,
    to: i64,
    /// 真的開始出聲了：位置和收到的時刻
    on: Option<(i64, Instant)>,
    since: Instant,
    /// 網址過期，重拿過一次
    retried: bool,
    _tick: Task<()>,
}

/// 收到一次回報之後
#[derive(Debug, PartialEq)]
enum Heard {
    /// 還沒開始，或上一句留下的
    No,
    On,
    Done,
}

impl Clip {
    fn hear(&mut self, ms: i64, playing: bool) -> Heard {
        let here = ms + NEAR >= self.from && ms < self.to;
        match (playing, here, self.on.is_some()) {
            (true, true, _) => {
                self.on = Some((ms, Instant::now()));
                Heard::On
            }
            (_, _, true) => Heard::Done,
            _ => Heard::No,
        }
    }

    fn over(&self) -> bool {
        self.on
            .is_some_and(|(ms, at)| ms + at.elapsed().as_millis() as i64 >= self.to)
    }
}

impl Root {
    /// 播這句；正在播的就是它就停
    pub(super) fn clip_play(&mut self, l: &Line, window: &mut Window, cx: &mut Context<Self>) {
        let same = self.words.clip.as_ref().is_some_and(|c| c.text == l.text);
        self.clip_stop();
        cx.notify();
        let (Some((url, from, to)), Some(api)) = (l.clip(), self.api.clone()) else {
            return;
        };
        if same || self.player_on() {
            return;
        }
        let Some(url) = api.media_url(url) else {
            self.words.clip_err = Some((l.text.clone(), "聲音放不了".into()));
            return;
        };
        if let Some(s) = &self.wiki.speaker {
            s.stop();
        }
        self.player_page(window, cx);
        let _tick = cx.spawn(async move |this, cx| loop {
            (cx.background_executor())
                .timer(Duration::from_millis(33))
                .await;
            let go = this.update(cx, |r, cx| {
                let Some(c) = &r.words.clip else { return false };
                let done = c.over();
                if done {
                    r.clip_stop();
                }
                if done || c_slow(r) {
                    cx.notify();
                }
                !done
            });
            if !go.unwrap_or(false) {
                return;
            }
        });
        self.words.clip = Some(Clip {
            text: l.text.clone(),
            video_id: l.video_id.clone(),
            from,
            to,
            on: None,
            since: Instant::now(),
            retried: false,
            _tick,
        });
        self.sound_js(play_js(&url, from, 1., false));
    }

    /// 停掉；沒在播就不動
    pub(crate) fn clip_stop(&mut self) {
        self.words.clip_err = None;
        if self.words.clip.take().is_some() {
            self.sound_js("window.nook && window.nook.stop()".into());
        }
    }

    pub(crate) fn clip_on(&self) -> bool {
        self.words.clip.is_some()
    }

    /// 播放器頁當掉、開不起來
    pub(crate) fn clip_lost(&mut self, why: &'static str) {
        if let Some(c) = self.words.clip.take() {
            self.words.clip_err = Some((c.text, why.into()));
        }
    }

    /// 播放器頁的回報（沒開一集的時候）
    pub(crate) fn clip_msg(&mut self, m: PlayerMsg, cx: &mut Context<Self>) {
        let Some(c) = self.words.clip.as_mut() else {
            return;
        };
        match m {
            PlayerMsg::Ready | PlayerMsg::Esc => return,
            PlayerMsg::Time { ms, playing, .. } => {
                let was = c.on.is_some();
                match c.hear(ms, playing) {
                    Heard::On if was => return,
                    Heard::Done => self.clip_stop(),
                    Heard::On | Heard::No => {}
                }
            }
            PlayerMsg::Ended if c.on.is_some() => self.clip_stop(),
            PlayerMsg::Ended => {}
            // 網址過期、斷線：重拿一次那集簽好的網址
            PlayerMsg::Error(2 | 4) if !c.retried && c.video_id.is_some() => {
                c.retried = true;
                c.on = None;
                self.clip_renew(cx);
            }
            PlayerMsg::Error(0) => self.clip_lost("沒有播出來，再按一次"),
            PlayerMsg::Error(_) => self.clip_lost("現在聽不到，連上網路再試"),
        }
        cx.notify();
    }

    fn clip_renew(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(c)) = (self.api.clone(), &self.words.clip) else {
            return;
        };
        let Some(vid) = c.video_id.clone() else {
            return;
        };
        let text = c.text.clone();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.media_one(&vid) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let c = r.words.clip.as_ref().filter(|c| c.text == text);
                let Some(from) = c.map(|c| c.from).filter(|_| r.same_api(&api)) else {
                    return;
                };
                match got {
                    Ok(Some(a)) => match a.audio_url.as_deref().and_then(|u| api.media_url(u)) {
                        Some(url) => r.sound_js(play_js(&url, from, 1., false)),
                        None => r.clip_lost("那集沒有能播的音檔了"),
                    },
                    Ok(None) => r.clip_lost("那集已經不在了"),
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(_) => r.clip_lost("現在聽不到，連上網路再試"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 正在播的就是這句（這首）
    pub(super) fn clip_is(&self, l: &Line) -> bool {
        self.words.clip.as_ref().is_some_and(|c| c.text == l.text)
    }

    /// 「聽原句」「聽歌」；沒有聲音的句子就不出
    pub(super) fn clip_button(
        &self,
        id: impl Into<gpui_kit::ElementId>,
        l: &Line,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        l.clip()?;
        let c = self.words.clip.as_ref().filter(|c| c.text == l.text);
        let wait = c.is_some_and(|c| c.on.is_none());
        let line = l.clone();
        let note = match &self.words.clip_err {
            Some((text, why)) if *text == l.text => Some(why.clone()),
            _ if wait && c.is_some_and(|c| c.since.elapsed() >= SLOW) => {
                Some("比平常久，還在載…".into())
            }
            _ => None,
        };
        let b = Button::new(id)
            .secondary()
            .small()
            // 載入中也要按得到「停」，所以不用 loading（那會連按都不收）
            .map(|b| match (wait, c.is_some()) {
                (true, _) => b.icon(Spinner::new()),
                (_, true) => b.icon(IconName::Pause),
                _ => b.icon(IconName::Play),
            })
            .label(if c.is_some() { "停" } else { l.play_label() })
            .on_click(cx.listener(move |r, _, window, cx| r.clip_play(&line, window, cx)));
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(b)
                .children(note.map(|n| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(n))),
        )
    }
}

/// 剛好滿 8 秒的那一下要重畫
fn c_slow(r: &Root) -> bool {
    let c = r.words.clip.as_ref().filter(|c| c.on.is_none());
    c.is_some_and(|c| {
        let e = c.since.elapsed();
        e >= SLOW && e < SLOW + Duration::from_millis(200)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(from: i64, to: i64) -> Clip {
        Clip {
            text: "x".into(),
            video_id: None,
            from,
            to,
            on: None,
            since: Instant::now(),
            retried: false,
            _tick: Task::ready(()),
        }
    }

    #[test]
    fn 上一句留下的回報不算_念完那幾秒就停() {
        let mut c = clip(8_500, 13_500);
        // 換句前那句的位置、剛載好停在 0
        assert_eq!(c.hear(27_100, true), Heard::No);
        assert_eq!(c.hear(0, false), Heard::No);
        assert!(!c.over());
        // 跳過去可能早一點點
        assert_eq!(c.hear(8_460, true), Heard::On);
        assert!(!c.over());
        c.on = Some((8_460, Instant::now() - Duration::from_millis(5_100)));
        assert!(c.over());
        // 回報說已經過了、被別的停掉了
        assert_eq!(c.hear(13_600, true), Heard::Done);
        c.on = Some((9_000, Instant::now()));
        assert_eq!(c.hear(9_100, false), Heard::Done);
    }
}
