//! 館藏的「上傳」（#1494）：選一個檔（或拖進書架），看過書名和誰讀得到，按了「上傳」才讀、才送。
//! 規則、進度和每一句話在 nook_core::upload；傳的時候可以關掉小窗繼續用，標題列看得到幾 %。

use std::fs::File;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::{
    div, prelude::*, relative, rgb, AnyElement, Context, Entity, FontWeight, KeyDownEvent,
    PathPromptOptions, SharedString, Subscription, Window,
};
use nook_core::upload::{Pick, Step, Upload, FOLDER, LOOK_MS, ONE, WHO};

use crate::theme::{px, tx, Tokens};
use crate::{swap, Root};

/// 取消或當作斷線之後再等多久：後端可能已經收好，回來了還是要告訴他
const LATE: Duration = Duration::from_secs(120);

struct Job {
    up: Upload,
    path: PathBuf,
    name: Entity<InputState>,
    _sub: Subscription,
    /// 每按一次上傳加一；舊的那圈看到不一樣就停
    seq: u64,
}

/// 選到的檔，或為什麼不收
pub(crate) struct UpBox {
    job: Result<Job, SharedString>,
    shown: bool,
}

impl UpBox {
    fn step(&self) -> Option<Step> {
        self.job.as_ref().ok().map(|j| j.up.look())
    }

    fn going(&self) -> Option<u8> {
        match self.step() {
            Some(Step::Going(p)) => Some(p),
            _ => None,
        }
    }

    /// 開著小窗，或正在傳：不自己重開（swap.rs）
    pub(crate) fn half(&self) -> bool {
        self.shown || self.going().is_some()
    }
}

impl Root {
    pub(crate) fn upload_shown(&self) -> bool {
        self.upload.as_ref().is_some_and(|u| u.shown)
    }

    /// 書架標題列的鈕：有一本在傳就打開看，沒有就選檔
    pub(crate) fn upload_button(&self, cx: &mut Context<Self>) -> AnyElement {
        // 小窗收起來時，傳到哪、傳好沒都寫在鈕上
        let label: SharedString = match self.upload.as_ref().and_then(UpBox::step) {
            Some(Step::Going(p)) => format!("上傳中 {p}%").into(),
            Some(Step::Done(..)) => "傳好了".into(),
            Some(Step::Failed { .. }) => "沒傳上去".into(),
            _ => "上傳".into(),
        };
        Button::new("shelf-upload")
            .ghost()
            .small()
            .icon(Icon::new(Lucide::Upload))
            .label(label)
            .tooltip("放一本自己的 PDF 或 EPUB 進書庫；拖進書架也可以")
            .on_click(cx.listener(|r, _, window, cx| match &mut r.upload {
                Some(u) => {
                    u.shown = true;
                    cx.notify();
                }
                None => r.upload_pick(window, cx),
            }))
            .into_any_element()
    }

    fn upload_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.is_none() {
            return;
        }
        let Some(doing) = swap::picker() else { return };
        let got = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("選這個".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let _doing = doing;
            if let Ok(Ok(Some(paths))) = got.await {
                let _ = this.update_in(cx, |r, window, cx| r.upload_take(&paths, window, cx));
            }
        })
        .detach();
    }

    /// 選好、拖進來的檔：只看檔名和大小，還不讀內容
    pub(crate) fn upload_take(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api.is_none() || paths.is_empty() {
            return;
        }
        // 上一本還在傳：打開它，不換掉
        if let Some(u) = self.upload.as_mut().filter(|u| u.going().is_some()) {
            u.shown = true;
            cx.notify();
            return;
        }
        let pick = match paths {
            [one] => match std::fs::metadata(one) {
                Ok(m) if m.is_dir() => Err(FOLDER.to_owned()),
                Ok(m) => {
                    let file = one.file_name().unwrap_or_default().to_string_lossy();
                    Pick::new(&file, m.len()).map(|p| (p, one.clone()))
                }
                Err(e) => Err(format!("打不開這個檔：{e}")),
            },
            _ => Err(ONE.to_owned()),
        };
        let job = pick.map_err(SharedString::from).map(|(pick, path)| {
            let named = pick.name.clone();
            let name = cx.new(|cx| InputState::new(window, cx).default_value(named));
            let _sub = cx.subscribe_in(&name, window, |r, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    r.upload_start(window, cx);
                }
            });
            name.update(cx, |s, cx| s.focus(window, cx));
            Job {
                up: Upload::new(pick),
                path,
                name,
                _sub,
                seq: 0,
            }
        });
        self.upload = Some(UpBox { job, shown: true });
        cx.notify();
    }

    /// 按了「上傳」「重送」：這時才開檔
    fn upload_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(Ok(j)) = self.upload.as_mut().map(|u| u.job.as_mut()) else {
            return;
        };
        let (name, path) = (j.name.read(cx).value(), j.path.clone());
        j.up.start(api.clone(), &name, move || File::open(path));
        j.seq += 1;
        let seq = j.seq;
        // 書名那格收起來了，焦點要留在 App 裡，Esc 才收得到
        window.focus(&self.focus, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (mut was, mut moving) = (None, Instant::now());
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(LOOK_MS))
                    .await;
                let more = this.update(cx, |r, cx| {
                    let Some(Ok(j)) = r.upload.as_ref().map(|u| u.job.as_ref()) else {
                        return false;
                    };
                    if j.seq != seq || !r.same_api(&api) {
                        return false;
                    }
                    let now = j.up.look();
                    if was.as_ref() != Some(&now) {
                        cx.notify();
                    }
                    was = Some(now.clone());
                    match now {
                        Step::Going(_) => moving = Instant::now(),
                        Step::Done(..) => {
                            r.load_shelf(cx);
                            return false;
                        }
                        Step::SignedOut => {
                            r.expired();
                            return false;
                        }
                        _ => {}
                    }
                    moving.elapsed() < LATE
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// 關掉小窗：在傳就只收起來、繼續傳，其他的整個不要了
    fn close_upload(&mut self, cx: &mut Context<Self>) {
        match self.upload.as_mut().filter(|u| u.going().is_some()) {
            Some(u) => u.shown = false,
            None => self.upload = None,
        }
        cx.notify();
    }

    pub(crate) fn upload_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let close = ev.keystroke.key == "escape" && self.upload_shown();
        if close {
            self.close_upload(cx);
        }
        close
    }

    pub(crate) fn upload_view(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let u = self.upload.as_ref().filter(|u| u.shown)?;
        let small = |s: SharedString| div().text_size(tx(12.)).line_height(tx(19.)).child(s);
        let row = || div().flex().items_center().justify_end().gap(px(8.));
        let another = |cx: &mut Context<Self>| {
            Button::new("upload-another")
                .ghost()
                .label("選別的檔")
                .on_click(cx.listener(|r, _, window, cx| {
                    r.upload_pick(window, cx);
                }))
        };
        let send = |label: &'static str, cx: &mut Context<Self>| {
            Button::new("upload-go")
                .primary()
                .label(label)
                .on_click(cx.listener(|r, _, window, cx| r.upload_start(window, cx)))
        };
        let body: Vec<AnyElement> = match &u.job {
            Err(why) => vec![
                small(why.clone())
                    .text_color(rgb(t.warn))
                    .into_any_element(),
                row().child(another(cx)).into_any_element(),
            ],
            Ok(j) => {
                let step = j.up.look();
                let editing = matches!(step, Step::Ready(_) | Step::Failed { .. });
                let title = j.name.read(cx).value();
                let head = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .map(|d| match editing {
                        true => d.child(small("書名".into())).child(Input::new(&j.name)),
                        false => d.child(div().text_size(tx(14.)).child(title.clone())),
                    })
                    .child(small(j.up.pick.line().into()).text_color(rgb(t.muted)));
                let mut v = vec![head.into_any_element()];
                match step {
                    Step::Ready(note) => {
                        v.push(
                            small(WHO.into())
                                .text_color(rgb(t.muted))
                                .into_any_element(),
                        );
                        v.extend(
                            note.map(|n| {
                                small(n.into()).text_color(rgb(t.warn)).into_any_element()
                            }),
                        );
                        let go = row().child(another(cx)).child(send("上傳", cx));
                        v.push(go.into_any_element());
                    }
                    Step::Going(p) => {
                        let line = match p {
                            100 => "都送出去了，等書庫收好".to_owned(),
                            _ => format!("上傳中 {p}%，可以關掉這個視窗去做別的"),
                        };
                        v.push(
                            div()
                                .h(px(4.))
                                .w_full()
                                .rounded(px(2.))
                                .bg(rgb(t.hover))
                                .child(
                                    div()
                                        .h_full()
                                        .rounded(px(2.))
                                        .w(relative(f32::from(p) / 100.))
                                        .bg(rgb(t.accent)),
                                )
                                .into_any_element(),
                        );
                        v.push(
                            small(line.into())
                                .text_color(rgb(t.muted))
                                .into_any_element(),
                        );
                        // 都送出去之後取消不了
                        v.extend((p < 100).then(|| {
                            let stop = Button::new("upload-stop").ghost().label("取消上傳");
                            row()
                                .child(stop.on_click(cx.listener(|r, _, _, cx| {
                                    if let Some(Ok(j)) = r.upload.as_ref().map(|u| u.job.as_ref()) {
                                        j.up.stop();
                                        cx.notify();
                                    }
                                })))
                                .into_any_element()
                        }));
                    }
                    Step::Done(id, words) => {
                        let words = words.unwrap_or_else(|| "傳好了，在書架上".into());
                        v.push(
                            small(words.into())
                                .flex()
                                .items_center()
                                .text_color(rgb(t.accent))
                                .into_any_element(),
                        );
                        let kind = j.up.pick.kind;
                        let open = Button::new("upload-open").primary().label("打開");
                        v.push(
                            row()
                                .child(another(cx))
                                .child(open.on_click(cx.listener(move |r, _, _, cx| {
                                    r.upload = None;
                                    r.open(id as u64, kind, title.clone(), None, cx);
                                })))
                                .into_any_element(),
                        );
                    }
                    Step::Failed { why, again, relink } => {
                        v.push(small(why.into()).text_color(rgb(t.warn)).into_any_element());
                        // 連結到一半的那行字（在瀏覽器按同意…）
                        let note = self.settings.link.clone().filter(|_| relink);
                        v.extend(
                            note.map(|n| small(n).text_color(rgb(t.muted)).into_any_element()),
                        );
                        let link = Button::new("upload-link").primary().label("重新連結");
                        v.push(
                            row()
                                .child(another(cx))
                                .when(again, |d| d.child(send("重送", cx)))
                                .when(relink, |d| {
                                    d.child(link.on_click(cx.listener(|r, _, _, cx| r.sign_in(cx))))
                                })
                                .into_any_element(),
                        );
                    }
                    Step::SignedOut => {}
                }
                v
            }
        };
        let panel = div()
            .id("upload-panel")
            .absolute()
            .top(px(96.))
            .left_0()
            .right_0()
            .mx_auto()
            .w(px(480.))
            .max_w(relative(0.94))
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .bg(rgb(t.card))
            .rounded(px(crate::ui::CARD_R))
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(tx(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("上傳到書庫"),
                    )
                    .child(
                        Button::new("upload-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("關閉")
                            .accessibility_label("關閉")
                            .on_click(cx.listener(|r, _, _, cx| r.close_upload(cx))),
                    ),
            )
            .children(body);
        Some(
            crate::ui::scrim(
                "upload-scrim",
                cx.listener(|r, _, _, cx| r.close_upload(cx)),
            )
            .child(panel)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{offline, root};

    fn why(r: &Root) -> Option<String> {
        r.upload.as_ref()?.job.as_ref().err().map(|s| s.to_string())
    }

    /// 選了、拖進來都還沒傳；不收的講得出原因；關掉就不留
    #[gpui_kit::test]
    fn a_dropped_file_waits_for_the_press(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        offline(&r, cx);
        let dir = std::env::temp_dir().join(format!("nook-up-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| {
            let p = dir.join(name);
            std::fs::write(&p, "x").unwrap();
            p
        };
        let (pdf, txt) = (file("甲.pdf"), file("乙.txt"));
        let mut take = |paths: &[PathBuf]| {
            r.update_in(cx, |r, w, cx| r.upload_take(paths, w, cx));
            r.read_with(cx, |r, _| (why(r), r.upload.as_ref().and_then(UpBox::step)))
        };
        assert_eq!(take(&[pdf.clone(), txt.clone()]).0.as_deref(), Some(ONE));
        assert_eq!(take(std::slice::from_ref(&dir)).0.as_deref(), Some(FOLDER));
        assert!(take(&[txt]).0.is_some_and(|s| s.contains("TXT")));
        assert_eq!(take(&[pdf]), (None, Some(Step::Ready(None))), "還沒按");
        r.update(cx, |r, cx| r.close_upload(cx));
        assert!(r.read_with(cx, |r, _| r.upload.is_none()));
        let _ = std::fs::remove_dir_all(dir);
    }
}
