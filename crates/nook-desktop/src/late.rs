//! 等太久：每一頁拿資料超過 8 秒還沒回來，說一聲、給「再試一次」（手機版同一套：NookActivity.say）。
//! 再試一次不等上一次，晚回來的那次照號碼丟掉。
//! 開頁先放上次存的內容（nook_core::kept），新的回來再換；沒更新成就在上面寫一行（[`Root::old_line`]）

use crate::theme::{px, Tokens};
use crate::Root;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::Sizable;
use gpui_kit::prelude::*;
use gpui_kit::AsyncApp;
use gpui_kit::{div, rgb, Context, Div, SharedString, WeakEntity};
use nook_core::api::{ApiError, Client};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

const SLOW: Duration = Duration::from_secs(8);

/// 每一處這次是第幾次、從什麼時候開始等
#[derive(Default)]
pub(crate) struct Waits(HashMap<&'static str, (u64, Instant)>);

impl Waits {
    fn start(&mut self, key: &'static str) -> u64 {
        let n = self.0.get(key).map_or(1, |w| w.0 + 1);
        self.0.insert(key, (n, Instant::now()));
        n
    }

    fn newest(&self, key: &str, n: u64) -> bool {
        self.0.get(key).is_some_and(|w| w.0 == n)
    }

    pub(crate) fn late(&self, key: &str) -> bool {
        self.0.get(key).is_some_and(|w| w.1.elapsed() >= SLOW)
    }
}

impl Root {
    /// 開始拿：回這次的號碼，到時候重畫一次讓 [`Self::late`] 出現
    pub(crate) fn wait(&mut self, key: &'static str, cx: &mut Context<Self>) -> u64 {
        let n = self.waits.start(key);
        // 又去拿了：上一次沒更新成那句收掉
        if let Some(why) = self.old.get_mut(key) {
            *why = None;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            let _ = this.update(cx, |r, cx| {
                if r.waits.newest(key, n) {
                    cx.notify();
                }
            });
        })
        .detach();
        n
    }

    /// 不等了：還在路上的那次回來也丟掉
    pub(crate) fn give_up(&mut self, key: &'static str) {
        self.waits.start(key);
    }

    /// 還是最後一次的：不是就丟掉
    pub(crate) fn newest(&self, key: &str, n: u64) -> bool {
        self.waits.newest(key, n)
    }

    /// 還在等的地方放這個：超過 8 秒才有東西
    pub(crate) fn late(
        &self,
        key: &'static str,
        t: &Tokens,
        cx: &mut Context<Self>,
        again: impl Fn(&mut Root, &mut Context<Root>) + 'static,
    ) -> Option<Div> {
        self.waits.late(key).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(8.))
                .text_color(rgb(t.muted))
                .child("比平常久，還在讀取…")
                .child(retry(key, cx, again))
        })
    }
}

/// 正放著上次內容的那幾頁；Some 是沒更新成的原因
pub(crate) type Old = HashMap<&'static str, Option<SharedString>>;

/// 這一頁還沒有東西時，先放上次存的（沒存過就照舊等）。`put` 放進畫面，回來之後才去問後端
pub(crate) async fn show_last<T: Send + 'static>(
    this: &WeakEntity<Root>,
    cx: &mut AsyncApp,
    api: &Arc<Client>,
    key: &'static str,
    n: u64,
    get: impl FnOnce(&Client) -> Result<T, ApiError> + Send + 'static,
    put: impl FnOnce(&mut Root, T, &mut Context<Root>),
) {
    let a = api.clone();
    let got = cx
        .background_executor()
        .spawn(async move { get(&a.last()) })
        .await;
    let Ok(got) = got else { return };
    let _ = this.update(cx, |r, cx| {
        if r.same_api(api) && r.newest(key, n) {
            r.old.insert(key, None);
            put(r, got, cx);
            cx.notify();
        }
    });
}

impl Root {
    /// 沒更新成：正放著上次內容的話記下原因、內容留著，回 true；不是就照各頁原本的說
    pub(crate) fn old_kept(&mut self, key: &'static str, e: &ApiError) -> bool {
        match self.old.get_mut(key) {
            Some(why) => {
                *why = Some(e.to_string().into());
                true
            }
            None => false,
        }
    }

    /// 放著上次的內容時要說的：更新比平常久、或沒更新成才有
    pub(crate) fn old_say(&self, key: &'static str) -> Option<SharedString> {
        match self.old.get(key)? {
            Some(e) => Some(format!("沒更新成（{e}），先看上次的內容").into()),
            None => (self.waits.late(key)).then(|| "比平常久，還在更新，先看上次的內容".into()),
        }
    }

    /// 內容上面那一行：[`Root::old_say`] 和「再試一次」
    pub(crate) fn old_line(
        &self,
        key: &'static str,
        t: &Tokens,
        cx: &mut Context<Self>,
        again: impl Fn(&mut Root, &mut Context<Root>) + 'static,
    ) -> Option<Div> {
        let say = self.old_say(key)?;
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .text_color(rgb(t.muted))
                .child(say)
                .child(retry(key, cx, again)),
        )
    }
}

/// 「再試一次」
pub(crate) fn retry(
    key: &'static str,
    cx: &mut Context<Root>,
    again: impl Fn(&mut Root, &mut Context<Root>) + 'static,
) -> Button {
    Button::new((key, 8usize))
        .secondary()
        .small()
        .label("再試一次")
        .on_click(cx.listener(move |r, _, _, cx| again(r, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只認最後一次_沒開始等的不算久() {
        let mut w = Waits::default();
        assert!(!w.late("shelf") && !w.newest("shelf", 0));
        let a = w.start("shelf");
        let b = w.start("shelf");
        assert!(!w.newest("shelf", a) && w.newest("shelf", b) && !w.late("shelf"));
        w.0.insert("shelf", (b, Instant::now() - SLOW));
        assert!(w.late("shelf") && !w.late("media"));
    }
}
