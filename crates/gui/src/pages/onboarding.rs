//! The first-run steps of a new installation: what the program does, signing in to
//! a service, and which AI features to use. They fill the window instead of its pages.

use gpui_kit::component::IconName;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::i18n::Msg;
use likes_core::model::{AiLevel, Platform, TagKind};
use likes_core::protocol::LogLevel;
use likes_core::{msg, t};

use super::accounts::{Conn, connection, status_line};
use super::brand::badge;
use crate::components::size_mb;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Kind};

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Welcome,
    Services,
    Ai,
}

/// The choices made so far; saved by the last step.
pub(crate) struct Onboarding {
    step: Step,
    /// The service whose sign-in form is unfolded.
    open: Option<Platform>,
    ai: AiLevel,
    gpu: bool,
}

impl Default for Onboarding {
    fn default() -> Self {
        Self { step: Step::Welcome, open: None, ai: AiLevel::Full, gpu: true }
    }
}

/// Bluesky and Pixiv before Tumblr, which needs an app of one's own.
const SERVICES: [(Platform, Msg); 5] = [
    (Platform::Reddit, msg!(onboarding.reddit)),
    (Platform::X, msg!(onboarding.x)),
    (Platform::Bluesky, msg!(onboarding.bluesky)),
    (Platform::Pixiv, msg!(onboarding.pixiv)),
    (Platform::Tumblr, msg!(onboarding.tumblr)),
];

const LEVELS: [(AiLevel, Msg, Msg); 3] = [
    (AiLevel::None, msg!(ai.none), msg!(onboarding.ai_none)),
    (AiLevel::Basic, msg!(ai.basic), msg!(onboarding.ai_basic)),
    (AiLevel::Full, msg!(ai.full), msg!(onboarding.ai_full)),
];

fn go(cx: &mut Context<Shell>, step: Step) -> ui::Handler {
    Shell::on(cx, move |s, _, _| {
        s.onboarding.step = step;
        s.main_scroll.set_offset(point(px(0.), px(0.)));
    })
}

/// Megabytes as a person would say them: 166 MB, 690 MB, 1.2 GB.
fn about(mb: u32) -> String {
    if mb >= 1000 {
        t!(onboarding.gb, n = format!("{:.1}", mb as f32 / 1000.).replace('.', t!(format.decimal)))
    } else {
        t!(onboarding.mb, n = if mb >= 500 { (mb + 5) / 10 * 10 } else { mb })
    }
}

/// What the choice still has to download.
fn missing_mb(s: &Shell) -> u32 {
    let installed = s.status.as_ref().and_then(|st| st.components.as_ref()).map(|c| c.installed.clone()).unwrap_or_default();
    let wanted = s.onboarding.ai.components(s.caps.windows && s.onboarding.gpu);
    wanted.into_iter().filter(|c| !installed.contains(c)).map(size_mb).sum()
}

fn finish(s: &mut Shell, _: &mut Window, cx: &mut Context<Shell>) {
    let mut st = s.settings.clone();
    st.onboarding = false;
    st.classifier.ai = s.onboarding.ai;
    st.classifier.gpu = s.caps.windows && s.onboarding.gpu && s.onboarding.ai != AiLevel::None;
    s.settings = st.clone();
    s.page = Page::Overview;
    s.main_scroll.set_offset(point(px(0.), px(0.)));
    s.save_settings(st, cx);
}

/// The steps' texts and controls; scrolled like a page.
pub(crate) fn render(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let compact = s.compact;
    let step = s.onboarding.step;
    let number = step as usize + 1;
    let bar = div()
        .flex()
        .items_center()
        .gap(px(5.))
        .children((0..3).map(|i| div().w(px(28.)).h(px(4.)).rounded_full().bg(if i < number { p.accent } else { p.track })))
        .child(div().ml(px(7.)).text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.muted).child(t!(onboarding.step, n = number)));
    let body = match step {
        Step::Welcome => welcome(s, p),
        Step::Services => services(s, p, cx),
        Step::Ai => ai(s, p, cx),
    };
    let steps = div()
        .flex_1()
        .flex()
        .flex_col()
        .map(|d| if compact { d.px(px(16.)).pt(px(20.)).pb(px(16.)) } else { d.px(px(64.)).pt(px(44.)).pb(px(36.)) })
        .child(bar)
        .child(body)
        .child(div().flex_1().min_h(px(24.)))
        .child(footer(s, p, cx));
    div()
        .min_h_full()
        .flex()
        .flex_col()
        // a phone has no room beside the texts: the picture goes above the first one
        .when(compact && step == Step::Welcome, |d| {
            d.child(gradient(s, cx).w_full().h(px(250.)).flex_none().child(cards(p, true)))
        })
        .child(steps)
}

/// The picture beside the step.
pub(crate) fn side(s: &Shell, p: &Palette, window: &Window, cx: &App) -> Option<Div> {
    if s.compact || f32::from(window.viewport_size().width) < 900. {
        return None;
    }
    let art = match s.onboarding.step {
        Step::Welcome => cards(p, false),
        Step::Services => liked(p),
        Step::Ai => findings(s, p),
    };
    Some(gradient(s, cx).w(px(460.)).h_full().flex_none().border_r_1().border_color(p.border).child(art))
}

/// A picture shipped with the program.
fn shipped(bytes: &'static [u8]) -> std::sync::Arc<Image> {
    std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()))
}

/// The muted colors of the icon, as on the sign-in page.
fn gradient(_: &Shell, cx: &App) -> Div {
    use gpui_kit::component::ActiveTheme as _;
    thread_local! {
        static LIGHT: std::sync::Arc<Image> = shipped(include_bytes!("../../assets/app/gradient-light.svg"));
        static DARK: std::sync::Arc<Image> = shipped(include_bytes!("../../assets/app/gradient-dark.svg"));
    }
    let image = if cx.theme().is_dark() { DARK.with(|i| i.clone()) } else { LIGHT.with(|i| i.clone()) };
    div()
        .relative()
        .overflow_hidden()
        .child(img(image).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Fill))
}

fn title(s: &Shell, text: &str) -> Div {
    div().text_size(px(if s.compact { 22. } else { 26. })).line_height(relative(1.3)).font_weight(FontWeight::BOLD).child(text.to_string())
}

fn lead(p: &Palette, text: impl Into<SharedString>) -> Div {
    div().text_size(px(14.5)).line_height(px(22.)).text_color(p.muted).child(text.into())
}

fn head(s: &Shell, p: &Palette, name: &str, text: &str) -> Div {
    div()
        .mt(px(if s.compact { 18. } else { 28. }))
        .mb(px(20.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(title(s, name))
        .child(lead(p, text.to_string()))
}

fn welcome(s: &Shell, p: &Palette) -> Div {
    let facts = [
        (t!(onboarding.downloads), t!(onboarding.downloads_note)),
        (t!(onboarding.finds), t!(onboarding.finds_note)),
        (t!(onboarding.keeps), if s.caps.local { t!(onboarding.keeps_note) } else { t!(onboarding.keeps_note_remote) }),
    ];
    div()
        .flex()
        .flex_col()
        .when(!s.compact, |d| d.child(div().mt(px(60.)).child(ui::app_logo(56.))))
        .child(head(s, p, t!(onboarding.welcome), t!(onboarding.welcome_note)).when(!s.compact, |d| d.mt(px(18.))))
        .children(facts.into_iter().map(|(name, note)| {
            ui::row_divider(p)
                .py(px(12.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(ui::h2(name))
                .child(div().text_size(px(13.5)).line_height(px(21.)).text_color(p.muted).child(note))
        }))
}

fn services(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let rows = SERVICES.into_iter().enumerate().map(|(i, (pl, feeds))| {
        let connected = !matches!(connection(s, pl), Conn::Disconnected);
        let form = if connected { None } else { super::service::first_run_form(s, pl, p, cx) };
        let open = form.is_some() && s.onboarding.open == Some(pl);
        let unfolds = form.is_some();
        let label = if open { t!(onboarding.fold) } else { t!(common.sign_in) };
        let action = Shell::on(cx, move |s, window, cx| {
            if unfolds {
                s.onboarding.open = if s.onboarding.open == Some(pl) { None } else { Some(pl) };
            } else {
                super::service::sign_in(s, pl, window, cx);
            }
        });
        let end = if connected {
            ui::icon(IconName::Check, 18., p.ok).into_any_element()
        } else {
            ui::button(SharedString::from(format!("first-{}", pl.as_str())), p, Kind::Normal, None, label, action).into_any_element()
        };
        div()
            .when(i > 0, |d| d.border_t_1().border_color(p.divider))
            .px(px(14.))
            .py(px(13.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(badge(pl, 36.).rounded(px(7.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(pl.title()))
                            .child(if connected {
                                status_line(s, pl, p).text_size(px(12.))
                            } else {
                                div().text_size(px(12.)).text_color(p.muted).child(feeds.get())
                            }),
                    )
                    .child(end),
            )
            .children(form.filter(|_| open).map(|f| f.when(!s.compact, |d| d.pl(px(48.)))))
    });
    let rows: Vec<Div> = rows.collect();
    // the sign-in window reports only to the journal, which these steps do not show
    let failed = s.journal.front().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone());
    div()
        .flex()
        .flex_col()
        .child(head(s, p, t!(onboarding.services), t!(onboarding.services_note)))
        .child(ui::card(p).children(rows))
        .children(failed.map(|text| div().mt(px(12.)).text_size(px(13.)).text_color(p.danger).child(text)))
}

fn ai(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let chosen = s.onboarding.ai;
    let options: Vec<_> = LEVELS
        .into_iter()
        .map(|(level, name, note)| {
            let on = level == chosen;
            let size: u32 = level.components(false).into_iter().map(size_mb).sum();
            let border = if on { p.accent } else { p.border };
            div()
                .id(SharedString::from(format!("ai-{}", level as u8)))
                .flex()
                .gap(px(12.))
                .px(px(16.))
                .py(px(12.))
                // as thick as the mark of the chosen one, so that nothing moves
                .border_2()
                .border_color(if on { border } else { transparent_black() })
                .rounded(px(10.))
                .bg(p.surf)
                .cursor_pointer()
                .relative()
                .when(!on, |d| d.child(div().absolute().top(px(-1.)).left(px(-1.)).right(px(-1.)).bottom(px(-1.)).rounded(px(9.)).border_1().border_color(p.border)))
                .child(
                    div()
                        .mt(px(2.))
                        .size(px(18.))
                        .flex_none()
                        .rounded_full()
                        .border_color(if on { p.accent } else { p.muted })
                        .map(|d| if on { d.border(px(5.5)) } else { d.border(px(1.5)) }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(ui::h2(name.get()))
                                .child(div().flex_none().text_size(px(12.)).text_color(p.muted).child(if size == 0 {
                                    t!(onboarding.no_download).to_string()
                                } else {
                                    t!(onboarding.mb, n = size)
                                })),
                        )
                        .child(div().text_size(px(13.5)).line_height(px(21.)).text_color(p.muted).child(note.get())),
                )
                .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                    s.onboarding.ai = level;
                    cx.notify();
                }))
        })
        .collect();
    let gpu = (s.caps.windows && chosen != AiLevel::None).then(|| {
        div()
            .px(px(16.))
            .pt(px(10.))
            .flex()
            .gap(px(12.))
            .child(div().pt(px(2.)).child(Switch::new("first-gpu").checked(s.onboarding.gpu).on_click(cx.listener(|s, v: &bool, _, cx| {
                s.onboarding.gpu = *v;
                cx.notify();
            }))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(t!(sorting.use_gpu)))
                            .child(
                                div().flex_none().text_size(px(12.)).text_color(p.muted)
                                    .child(t!(onboarding.more_mb, n = size_mb(likes_core::model::Component::DirectMl))),
                            ),
                    )
                    .child(div().text_size(px(12.)).line_height(px(18.)).text_color(p.muted).child(t!(onboarding.gpu_note))),
            )
    });
    div()
        .flex()
        .flex_col()
        .child(head(s, p, t!(onboarding.ai), if s.caps.local { t!(onboarding.ai_note) } else { t!(onboarding.ai_note_remote) }))
        .child(div().flex().flex_col().gap(px(10.)).children(options).children(gpu))
}

fn footer(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let back = |step: Step, cx: &mut Context<Shell>| {
        ui::button("first-back", p, Kind::Normal, Some(IconName::ArrowLeft), t!(onboarding.back), go(cx, step)).into_any_element()
    };
    let small = |text: String| div().text_size(px(12.)).line_height(px(18.)).text_color(p.muted).child(text);
    let row = div().flex().items_center().justify_between().gap(px(12.));
    match s.onboarding.step {
        Step::Welcome => row
            .child(if s.compact { div() } else { small(t!(onboarding.takes).into()) })
            .child(ui::button("first-start", p, Kind::Primary, None, t!(onboarding.start), go(cx, Step::Services))),
        Step::Services => {
            let (kind, label) = if s.accounts.iter().any(|a| a.connected) { (Kind::Primary, t!(onboarding.next)) } else { (Kind::Normal, t!(onboarding.skip)) };
            row.child(back(Step::Welcome, cx)).child(ui::button("first-next", p, kind, None, label, go(cx, Step::Ai)))
        }
        Step::Ai => {
            let mb = missing_mb(s);
            let label = if mb == 0 { t!(common.done) } else { t!(onboarding.download) };
            let size = (mb > 0).then(|| {
                let size = about(mb);
                small(if s.compact { t!(onboarding.will_download_short, size = size) } else { t!(onboarding.will_download, size = size) })
            });
            div()
                .flex()
                .flex_col()
                .gap(px(18.))
                .children(size)
                .child(row.child(back(Step::Services, cx)).child(ui::button("first-finish", p, Kind::Primary, None, label, Shell::on(cx, finish))))
        }
    }
}

/// A card of an imaginary library.
fn sample(p: &Palette, folder: &str, pl: Platform, height: f32, color: usize, tags: &[(TagKind, &'static str)]) -> Div {
    ui::card(p)
        .p(px(6.))
        .child(
            div()
                .relative()
                .h(px(height))
                .rounded(px(6.))
                .bg(p.thumbs[color])
                .child(
                    div()
                        .absolute()
                        .left(px(6.))
                        .top(px(6.))
                        .h(px(20.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(p.surf)
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(folder.to_string()),
                )
                .child(div().absolute().right(px(6.)).bottom(px(6.)).child(badge(pl, 24.).rounded(px(5.)))),
        )
        .child(
            div().pt(px(7.)).px(px(2.)).pb(px(2.)).flex().gap(px(4.)).children(tags.iter().map(|&(kind, name)| ui::tag_chip(p, kind, name))),
        )
}

fn cards(p: &Palette, phone: bool) -> Div {
    use TagKind::{Character, General};
    let left = [
        sample(p, t!(folders.art), Platform::X, 210., 1, &[(Character, "Robin Hood"), (General, "portrait")]),
        sample(p, t!(folders.art), Platform::Reddit, 230., 0, &[(Character, "Alice"), (General, "rain")]),
        sample(p, t!(folders.photos), Platform::Tumblr, 210., 4, &[(General, "night")]),
    ];
    let right = [
        sample(p, t!(folders.comics), Platform::Pixiv, 200., 2, &[(Character, "Mad Hatter"), (General, "sky")]),
        sample(p, t!(folders.memes), Platform::Reddit, 190., 3, &[(General, "meme"), (General, "english text")]),
        sample(p, t!(folders.art), Platform::Bluesky, 230., 1, &[(Character, "Snow Queen"), (General, "hat")]),
        sample(p, t!(folders.art), Platform::X, 200., 0, &[(Character, "White Rabbit"), (General, "clock")]),
    ];
    let column = || div().flex_1().min_w_0().max_w(px(196.)).flex().flex_col().gap(px(14.));
    div()
        .absolute()
        .top(px(-46.))
        .left_0()
        .right_0()
        .px(px(if phone { 20. } else { 27. }))
        .flex()
        .items_start()
        .justify_center()
        .gap(px(14.))
        .child(column().children(left))
        .child(column().mt(px(-70.)).children(right))
}

/// Puts the art in the middle of the panel.
fn centered(art: Div) -> Div {
    div().absolute().top_0().left_0().size_full().flex().flex_col().items_center().justify_center().child(art)
}

fn liked(p: &Palette) -> Div {
    thread_local! {
        static HEART: std::sync::Arc<Image> = shipped(include_bytes!("../../assets/app/heart.svg"));
    }
    let post = ui::card(p)
        .w_full()
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div().flex().items_center().gap(px(10.)).child(badge(Platform::X, 28.).rounded(px(6.))).child(
                div()
                    .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("@artist_name"))
                    .child(div().text_size(px(12.)).text_color(p.muted).child(t!(onboarding.liked_post))),
            ),
        )
        .child(div().h(px(220.)).rounded(px(6.)).bg(p.thumbs[0]))
        .child(img(HEART.with(|h| h.clone())).size(px(20.)));
    let arrow = div().size(px(34.)).rounded_full().bg(p.surf).flex().items_center().justify_center().child(ui::icon(IconName::ArrowDown, 16., p.text));
    let file = ui::card(p)
        .w_full()
        .p(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().size(px(52.)).flex_none().rounded(px(6.)).bg(p.thumbs[0]))
        .child(
            div()
                .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child("x_1234567890_0.jpg"))
                .child(div().text_size(px(12.)).text_color(p.muted).child(t!(onboarding.in_library))),
        );
    centered(div().w(px(300.)).flex().flex_col().items_center().gap(px(14.)).child(post).child(arrow).child(file))
}

/// What the chosen features find out about a picture.
fn findings(s: &Shell, p: &Palette) -> Div {
    let level = s.onboarding.ai;
    let full = level == AiLevel::Full;
    let nothing = || div().text_color(p.muted).child("—");
    let chips = |list: &[(TagKind, &'static str)]| {
        if full { div().flex().flex_wrap().gap(px(4.)).children(list.iter().map(|&(k, n)| ui::tag_chip(p, k, n))) } else { nothing() }
    };
    let rows = [
        (t!(storage.folder), if level == AiLevel::None { nothing() } else { div().child(t!(folders.art)) }),
        (t!(library.characters), chips(&[(TagKind::Character, "Alice")])),
        (t!(library.fandom), chips(&[(TagKind::Fandom, "Alice in Wonderland")])),
        (t!(library.tags), chips(&[(TagKind::General, "rain"), (TagKind::General, "hat"), (TagKind::General, "umbrella")])),
        (t!(onboarding.captions), if full { div().child("hello!") } else { nothing() }),
    ];
    let bubble = div()
        .absolute()
        .top(px(18.))
        .right(px(16.))
        .h(px(33.))
        .px(px(13.))
        .flex()
        .items_center()
        .rounded(px(16.))
        .bg(p.surf)
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .child("hello!");
    let card = ui::card(p)
        .w(px(328.))
        .p(px(14.))
        .child(div().relative().h(px(236.)).rounded(px(6.)).bg(p.thumbs[0]).child(bubble))
        .child(div().py(px(12.)).text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child("x_1234567890_0.jpg"))
        .children(rows.into_iter().map(|(name, value)| {
            ui::row_divider(p)
                .h(px(39.))
                .flex()
                .items_center()
                .text_size(px(13.))
                .child(div().w(px(100.)).flex_none().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.muted).child(name))
                .child(value)
        }));
    centered(div().flex().flex_col().items_center().gap(px(12.)).child(card).child(
        div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).child(t!(onboarding.findings)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::std::prelude::v1::test]
    fn sizes_match_the_components() {
        let size = |level: AiLevel, gpu| level.components(gpu).into_iter().map(size_mb).sum::<u32>();
        assert_eq!([size(AiLevel::None, true), size(AiLevel::Basic, false), size(AiLevel::Full, false)], [0, 166, 692]);
        assert_eq!(about(size(AiLevel::Basic, false)), "166 МБ");
        assert_eq!(about(size(AiLevel::Full, false)), "690 МБ");
        assert_eq!(about(size(AiLevel::Full, true)), "1,2 ГБ");
    }
}
