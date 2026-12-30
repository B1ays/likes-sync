//! The first-run steps of a new installation: what the program does, signing in to
//! a service, and which AI features to use. They fill the window instead of its pages.

use crate::ui::TabStop as _;
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::i18n::Msg;
use likes_core::model::{AiLevel, Platform, TagKind};
use likes_core::protocol::{LogLevel, Request};
use likes_core::service::SignIn;
use likes_core::{msg, t};

use super::accounts::{Conn, connection, status_line};
use super::brand::badge;
use super::service::{Way, first_run_ways};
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
    /// The service whose block is unfolded; the others are hidden then.
    open: Option<Platform>,
    /// The last unfolded one: it is still seen while its block folds.
    shown: Option<Platform>,
    /// Its way to sign in whose form is open.
    pub(super) way: Option<Way>,
    /// Height of the block below the service's name, measured as it is drawn.
    body: Rc<Cell<f32>>,
    ai: AiLevel,
    gpu: bool,
}

impl Onboarding {
    /// The block of this service is unfolded.
    pub(super) fn shows(&self, pl: Platform) -> bool {
        self.step == Step::Services && self.open == Some(pl)
    }
}

#[cfg(test)]
impl Onboarding {
    /// The services step with this service unfolded and this way open.
    pub(super) fn show_service(&mut self, pl: Platform, way: Way) {
        *self =
            Self { step: Step::Services, open: Some(pl), shown: Some(pl), ..Default::default() };
        self.way = Some(way);
    }
}

impl Default for Onboarding {
    fn default() -> Self {
        Self {
            step: Step::Welcome,
            open: None,
            shown: None,
            way: None,
            body: Rc::default(),
            ai: AiLevel::Full,
            gpu: true,
        }
    }
}

/// The services as the first-run steps list them: those that need an app of one's
/// own come last.
fn service_list() -> Vec<(Platform, Msg)> {
    let mut list: Vec<Platform> = Platform::all().collect();
    list.sort_by_key(|pl| pl.service().sign_in.iter().all(|w| matches!(w, SignIn::OAuth(_))));
    list.into_iter().map(|pl| (pl, pl.service().feeds_line)).collect()
}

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

/// Megabytes as a person would say them: 74 MB, 600 MB, 1.2 GB.
fn about(mb: u32) -> String {
    if mb >= 1000 {
        t!(onboarding.gb, n = format!("{:.1}", mb as f32 / 1000.).replace('.', t!(format.decimal)))
    } else {
        t!(onboarding.mb, n = if mb >= 500 { (mb + 5) / 10 * 10 } else { mb })
    }
}

/// What the choice still has to download.
fn missing_mb(s: &Shell) -> u32 {
    let installed = s
        .status
        .as_ref()
        .and_then(|st| st.components.as_ref())
        .map(|c| c.installed.clone())
        .unwrap_or_default();
    let wanted = {
        let on_card = s.caps.windows && s.onboarding.gpu;
        s.onboarding.ai.components(on_card.then(|| s.graphics_card()))
    };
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
        .children((0..3).map(|i| {
            div().w(px(28.)).h(px(4.)).rounded_full().bg(if i < number {
                p.accent
            } else {
                p.track
            })
        }))
        .child(
            div()
                .ml(px(7.))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.muted)
                .child(t!(onboarding.step, n = number)),
        );
    let body = match step {
        Step::Welcome => welcome(s, p),
        Step::Services => services(s, p, cx),
        Step::Ai => ai(s, p, cx),
    };
    let steps = div()
        .flex_1()
        .flex()
        .flex_col()
        .map(|d| {
            if compact {
                d.px(px(16.)).pt(px(20.)).pb(px(16.))
            } else {
                d.px(px(64.)).pt(px(if s.framed { 12. } else { 44. })).pb(px(36.))
            }
        })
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
            d.child(
                gradient(cx, Corners::default())
                    .w_full()
                    .h(px(250.))
                    .flex_none()
                    .child(cards(p, true)),
            )
        })
        .child(steps)
}

/// The picture beside the step.
pub(crate) fn side(s: &Shell, p: &Palette, window: &Window, cx: &App) -> Option<Div> {
    if s.compact || f32::from(crate::frame::area(window).size.width) < 900. {
        return None;
    }
    let art = match s.onboarding.step {
        Step::Welcome => cards(p, false),
        Step::Services => liked(p),
        Step::Ai => findings(s, p),
    };
    Some(
        gradient(cx, crate::frame::radii(window, cx))
            .w(px(460.))
            .h_full()
            .flex_none()
            .border_r_1()
            .border_color(p.border)
            .child(art),
    )
}

/// A picture shipped with the program.
fn shipped(bytes: &'static [u8]) -> std::sync::Arc<Image> {
    std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()))
}

/// The muted colors of the icon, as on the sign-in page.
fn gradient(cx: &App, corners: Corners<Pixels>) -> Div {
    use gpui_kit::component::ActiveTheme as _;
    thread_local! {
        static LIGHT: std::sync::Arc<Image> = shipped(include_bytes!("../../assets/app/gradient-light.svg"));
        static DARK: std::sync::Arc<Image> = shipped(include_bytes!("../../assets/app/gradient-dark.svg"));
    }
    let image =
        if cx.theme().is_dark() { DARK.with(|i| i.clone()) } else { LIGHT.with(|i| i.clone()) };
    div().relative().overflow_hidden().child(
        img(image)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded_tl(corners.top_left)
            .rounded_bl(corners.bottom_left)
            .object_fit(ObjectFit::Fill),
    )
}

fn title(s: &Shell, text: &str) -> Div {
    div()
        .text_size(px(if s.compact { 22. } else { 26. }))
        .line_height(relative(1.3))
        .font_weight(FontWeight::BOLD)
        .child(text.to_string())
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
        (
            t!(onboarding.keeps),
            if s.caps.local { t!(onboarding.keeps_note) } else { t!(onboarding.keeps_note_remote) },
        ),
    ];
    div()
        .flex()
        .flex_col()
        .when(!s.compact, |d| d.child(div().mt(px(60.)).child(ui::app_logo(56.))))
        .child(
            head(s, p, t!(onboarding.welcome), t!(onboarding.welcome_note))
                .when(!s.compact, |d| d.mt(px(18.))),
        )
        .children(facts.into_iter().map(|(name, note)| {
            ui::row_divider(p).py(px(12.)).flex().flex_col().gap(px(2.)).child(ui::h2(name)).child(
                div().text_size(px(13.5)).line_height(px(21.)).text_color(p.muted).child(note),
            )
        }))
}

/// Height of a service in the list and of its name above the unfolded block.
const ROW: f32 = 63.;
const UNFOLD: SpringConfig = SpringConfig::new(576., 48., 1.);

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The badge and the name are the same in the list and above the block; what stands
/// under the name and at the end fades from one into the other as `t` goes from 0 to 1.
struct ServiceRow {
    pl: Platform,
    feeds: Div,
    status: Div,
    chevron: Icon,
    back: Div,
}

impl ServiceRow {
    fn draw(self, t: f32) -> Div {
        // one is gone before the other appears: two texts over each other read as noise
        let (before, after) = ((1. - 2. * t).max(0.), (2. * t - 1.).max(0.));
        let layer = |d: Div, opacity: f32| d.absolute().top_0().opacity(opacity);
        // a hidden button must not take clicks
        let end = div()
            .relative()
            .h(px(34.))
            .flex()
            .items_center()
            .justify_end()
            .child(self.back.opacity(after).when(after == 0., |d| d.invisible()));
        div()
            .h(px(ROW))
            .flex_none()
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(badge(self.pl, 36.).rounded(px(7.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.pl.title().to_string()),
                    )
                    .child(
                        div()
                            .relative()
                            .h(px(18.))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .whitespace_nowrap()
                            .child(layer(self.feeds, before))
                            .child(layer(self.status, after)),
                    ),
            )
            .child(end.when(before > 0., |d| {
                d.child(layer(
                    div().h_full().right_0().flex().items_center().child(self.chevron),
                    before,
                ))
            }))
    }
}

/// Unfolds the service in the list, or folds it back.
fn unfold(s: &mut Shell, pl: Option<Platform>) {
    let o = &mut s.onboarding;
    o.open = pl;
    if pl.is_some() {
        o.shown = pl;
        o.way = None;
        o.body.set(0.);
    }
}

/// The list of services. The chosen one moves to the top of the card and becomes the
/// head of its own block, while the others fade: one spring drives it all.
fn service_card(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let p = *p;
    let connected = |pl: Platform| !matches!(connection(s, pl), Conn::Disconnected);
    let row = |pl: Platform, feeds: Msg, cx: &mut Context<Shell>| {
        let status = || status_line(s, pl, &p).text_size(px(12.));
        ServiceRow {
            pl,
            feeds: if connected(pl) {
                status()
            } else {
                div().text_color(p.muted).child(feeds.get())
            },
            status: status(),
            chevron: ui::icon(IconName::ChevronRight, 18., p.muted),
            back: div().child(ui::button(
                "first-all",
                &p,
                Kind::Normal,
                Some(IconName::ChevronUp),
                if s.compact { t!(onboarding.all) } else { t!(onboarding.all_services) },
                Shell::on(cx, |s, _, _| unfold(s, None)),
            )),
        }
    };
    let services = service_list();
    let rows: Vec<(Platform, Stateful<Div>)> = services
        .iter()
        .copied()
        .enumerate()
        .map(|(i, (pl, feeds))| {
            let hover = p.bg;
            let d = div()
                .id(SharedString::from(format!("first-{}", pl.as_str())))
                .relative()
                .tab_to(&p, p.surf)
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .child(row(pl, feeds, cx).draw(0.))
                // over the row, so that every one is as high as the next
                .when(i > 0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .border_t_1()
                            .border_color(p.divider),
                    )
                })
                .on_click(Shell::on(cx, move |s, _, _| unfold(s, Some(pl))));
            (pl, d)
        })
        .collect();
    let open = s.onboarding.open.is_some();
    let block = s.onboarding.shown.and_then(|pl| {
        let at = services.iter().position(|x| x.0 == pl)?;
        let feeds = services[at].1;
        let body = match connection(s, pl) {
            Conn::Connected(_) => signed_in(pl, feeds, &p, cx),
            _ => first_run_ways(s, pl, &p, cx),
        };
        let height = s.onboarding.body.clone();
        // the wrapper sees the whole block even while the card cuts it
        let body = div().flex_none().child(body).on_children_prepainted(move |b, _, _| {
            if let Some(b) = b.first() {
                height.set(b.size.height.into());
            }
        });
        Some((pl, at, row(pl, feeds, cx), body, s.onboarding.body.clone()))
    });
    ui::card(&p).overflow_hidden().with_spring(
        "first-unfold",
        SpringAnimation::new(UNFOLD).to(if open { 1.0f32 } else { 0. }),
        move |card, t| {
            let t = t.clamp(0., 1.);
            let list = |rows: Vec<(Platform, Stateful<Div>)>| {
                div().flex().flex_col().children(rows.into_iter().map(|r| r.1))
            };
            let Some((pl, at, head, body, height)) = block.filter(|_| open || t > 0.) else {
                return card.child(list(rows));
            };
            if open && t == 1. {
                return card.child(head.draw(1.)).child(body);
            }
            let top = mix(at as f32 * ROW, 0., t);
            let full = |d: Div, y: f32| d.absolute().left_0().right_0().top(px(y));
            let rows =
                rows.into_iter().map(|(x, d)| (x, d.when(x == pl, |d| d.invisible()))).collect();
            // the border of the card is inside its height
            card.relative()
                .h(px(mix(rows_height(), ROW + height.get(), t) + 2.))
                .child(full(list(rows), 0.).opacity((1. - 2. * t).max(0.)))
                .child(full(body, top + ROW).opacity((2. * t - 1.).max(0.)))
                .child(full(div(), top).bg(p.surf).child(head.draw(t)))
        },
    )
}

fn rows_height() -> f32 {
    ROW * Platform::all().count() as f32
}

/// The block of a service that is connected.
fn signed_in(pl: Platform, feeds: Msg, p: &Palette, cx: &mut Context<Shell>) -> Div {
    ui::row_divider(p)
        .px(px(16.))
        .py(px(11.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(t!(service.signed_in)),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.muted)
                        .child(t!(onboarding.sync_after, feeds = feeds.get())),
                ),
        )
        .child(ui::button(
            "first-logout",
            p,
            Kind::Danger,
            None,
            t!(common.sign_out),
            Shell::on(cx, move |s, _, cx| s.send(Request::Logout { platform: pl }, cx)),
        ))
}

fn services(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    // the sign-in window reports only to the journal, which these steps do not show
    let failed = s.journal.front().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone());
    div()
        .flex()
        .flex_col()
        .child(head(s, p, t!(onboarding.services), t!(onboarding.services_note)))
        .child(service_card(s, p, cx))
        .children(
            failed
                .map(|text| div().mt(px(12.)).text_size(px(13.)).text_color(p.danger).child(text)),
        )
}

fn ai(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let chosen = s.onboarding.ai;
    let options: Vec<_> = LEVELS
        .into_iter()
        .map(|(level, name, note)| {
            let on = level == chosen;
            let size: u32 = level.components(None).into_iter().map(size_mb).sum();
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
                .tab_to(p, p.bg)
                .cursor_pointer()
                .relative()
                .when(!on, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(-1.))
                            .left(px(-1.))
                            .right(px(-1.))
                            .bottom(px(-1.))
                            .rounded(px(9.))
                            .border_1()
                            .border_color(p.border),
                    )
                })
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
                                .child(
                                    div().flex_none().text_size(px(12.)).text_color(p.muted).child(
                                        if size == 0 {
                                            t!(onboarding.no_download).to_string()
                                        } else {
                                            t!(onboarding.mb, n = size)
                                        },
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(13.5))
                                .line_height(px(21.))
                                .text_color(p.muted)
                                .child(note.get()),
                        ),
                )
                .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                    s.onboarding.ai = level;
                    cx.notify();
                }))
        })
        .collect();
    let gpu = (s.caps.windows && chosen != AiLevel::None).then(|| {
        let card = s.graphics_card();
        let pixai = chosen == AiLevel::Full && card.pixai;
        let size = |card| chosen.components(card).into_iter().map(size_mb).sum::<u32>();
        let size = size(Some(card)) - size(None);
        div()
            .px(px(16.))
            .pt(px(10.))
            .flex()
            .gap(px(12.))
            .child(div().pt(px(2.)).child(
                Switch::new("first-gpu").checked(s.onboarding.gpu).on_click(cx.listener(
                    |s, v: &bool, _, cx| {
                        s.onboarding.gpu = *v;
                        cx.notify();
                    },
                )),
            ))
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
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t!(sorting.use_gpu)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(p.muted)
                                    .child(t!(onboarding.more_mb, n = size)),
                            ),
                    )
                    .child(
                        div().text_size(px(12.)).line_height(px(18.)).text_color(p.muted).child(
                            if pixai { t!(onboarding.pixai_note) } else { t!(onboarding.gpu_note) },
                        ),
                    ),
            )
    });
    div()
        .flex()
        .flex_col()
        .child(head(
            s,
            p,
            t!(onboarding.ai),
            if s.caps.local { t!(onboarding.ai_note) } else { t!(onboarding.ai_note_remote) },
        ))
        .child(div().flex().flex_col().gap(px(10.)).children(options).children(gpu))
}

fn footer(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let back = |step: Step, cx: &mut Context<Shell>| {
        ui::button(
            "first-back",
            p,
            Kind::Normal,
            Some(IconName::ArrowLeft),
            t!(onboarding.back),
            go(cx, step),
        )
        .into_any_element()
    };
    let small = |text: String| {
        div().text_size(px(12.)).line_height(px(18.)).text_color(p.muted).child(text)
    };
    let row = div().flex().items_center().justify_between().gap(px(12.));
    match s.onboarding.step {
        Step::Welcome => row
            .child(if s.compact { div() } else { small(t!(onboarding.takes).into()) })
            .child(ui::button(
                "first-start",
                p,
                Kind::Primary,
                None,
                t!(onboarding.start),
                go(cx, Step::Services),
            )),
        Step::Services => {
            let (kind, label) = if s.accounts.iter().any(|a| a.connected) {
                (Kind::Primary, t!(onboarding.next))
            } else {
                (Kind::Normal, t!(onboarding.skip))
            };
            row.child(back(Step::Welcome, cx)).child(ui::button(
                "first-next",
                p,
                kind,
                None,
                label,
                go(cx, Step::Ai),
            ))
        }
        Step::Ai => {
            let mb = missing_mb(s);
            let label = if mb == 0 { t!(common.done) } else { t!(onboarding.download) };
            let size = (mb > 0).then(|| {
                let size = about(mb);
                small(if s.compact {
                    t!(onboarding.will_download_short, size = size)
                } else {
                    t!(onboarding.will_download, size = size)
                })
            });
            div().flex().flex_col().gap(px(18.)).children(size).child(
                row.child(back(Step::Services, cx)).child(ui::button(
                    "first-finish",
                    p,
                    Kind::Primary,
                    None,
                    label,
                    Shell::on(cx, finish),
                )),
            )
        }
    }
}

/// A card of an imaginary library.
fn sample(
    p: &Palette,
    folder: &str,
    pl: Platform,
    height: f32,
    color: usize,
    tags: &[(TagKind, &'static str)],
) -> Div {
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
                .child(
                    div()
                        .absolute()
                        .right(px(6.))
                        .bottom(px(6.))
                        .child(badge(pl, 24.).rounded(px(5.))),
                ),
        )
        .child(
            div()
                .pt(px(7.))
                .px(px(2.))
                .pb(px(2.))
                .flex()
                .gap(px(4.))
                .children(tags.iter().map(|&(kind, name)| ui::tag_chip(p, kind, name))),
        )
}

fn cards(p: &Palette, phone: bool) -> Div {
    use TagKind::{Character, General};
    let left = [
        sample(
            p,
            t!(folders.art),
            Platform::X,
            210.,
            1,
            &[(Character, "Robin Hood"), (General, "portrait")],
        ),
        sample(
            p,
            t!(folders.art),
            Platform::REDDIT,
            230.,
            0,
            &[(Character, "Alice"), (General, "rain")],
        ),
        sample(p, t!(folders.photos), Platform::TUMBLR, 210., 4, &[(General, "night")]),
    ];
    let right = [
        sample(
            p,
            t!(folders.comics),
            Platform::PIXIV,
            200.,
            2,
            &[(Character, "Mad Hatter"), (General, "sky")],
        ),
        sample(
            p,
            t!(folders.memes),
            Platform::REDDIT,
            190.,
            3,
            &[(General, "meme"), (General, "english text")],
        ),
        sample(
            p,
            t!(folders.art),
            Platform::BLUESKY,
            230.,
            1,
            &[(Character, "Snow Queen"), (General, "hat")],
        ),
        sample(
            p,
            t!(folders.art),
            Platform::X,
            200.,
            0,
            &[(Character, "White Rabbit"), (General, "clock")],
        ),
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
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(art)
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
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(badge(Platform::X, 28.).rounded(px(6.)))
                .child(
                    div()
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("@artist_name"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(t!(onboarding.liked_post)),
                        ),
                ),
        )
        .child(div().h(px(220.)).rounded(px(6.)).bg(p.thumbs[0]))
        .child(img(HEART.with(|h| h.clone())).size(px(20.)));
    let arrow = div()
        .size(px(34.))
        .rounded_full()
        .bg(p.surf)
        .flex()
        .items_center()
        .justify_center()
        .child(ui::icon(IconName::ArrowDown, 16., p.text));
    let file = ui::card(p)
        .w_full()
        .p(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().size(px(52.)).flex_none().rounded(px(6.)).bg(p.thumbs[0]))
        .child(
            div()
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("x_1234567890_0.jpg"),
                )
                .child(
                    div().text_size(px(12.)).text_color(p.muted).child(t!(onboarding.in_library)),
                ),
        );
    centered(
        div()
            .w(px(300.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .child(post)
            .child(arrow)
            .child(file),
    )
}

/// What the chosen features find out about a picture.
fn findings(s: &Shell, p: &Palette) -> Div {
    let level = s.onboarding.ai;
    let full = level == AiLevel::Full;
    let nothing = || div().text_color(p.muted).child("—");
    let chips = |list: &[(TagKind, &'static str)]| {
        if full {
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .children(list.iter().map(|&(k, n)| ui::tag_chip(p, k, n)))
        } else {
            nothing()
        }
    };
    let rows = [
        (
            t!(storage.folder),
            if level == AiLevel::None { nothing() } else { div().child(t!(folders.art)) },
        ),
        (t!(library.characters), chips(&[(TagKind::Character, "Alice")])),
        (t!(library.fandom), chips(&[(TagKind::Fandom, "Alice in Wonderland")])),
        (
            t!(library.tags),
            chips(&[
                (TagKind::General, "rain"),
                (TagKind::General, "hat"),
                (TagKind::General, "umbrella"),
            ]),
        ),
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
        .child(
            div()
                .py(px(12.))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .child("x_1234567890_0.jpg"),
        )
        .children(rows.into_iter().map(|(name, value)| {
            ui::row_divider(p)
                .h(px(39.))
                .flex()
                .items_center()
                .text_size(px(13.))
                .child(
                    div()
                        .w(px(100.))
                        .flex_none()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.muted)
                        .child(name),
                )
                .child(value)
        }));
    centered(div().flex().flex_col().items_center().gap(px(12.)).child(card).child(
        div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).child(t!(onboarding.findings)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use likes_core::model::{Card, Component};

    #[::std::prelude::v1::test]
    fn sizes_match_the_components() {
        let size = |level: AiLevel, gpu: bool| {
            level.components(gpu.then(Card::default)).into_iter().map(size_mb).sum::<u32>()
        };
        assert_eq!(
            [size(AiLevel::None, true), size(AiLevel::Basic, false), size(AiLevel::Full, false)],
            [0, 74, 600]
        );
        assert_eq!(about(size(AiLevel::Basic, false)), "74 МБ");
        assert_eq!(about(size(AiLevel::Full, false)), "600 МБ");
        assert_eq!(about(size(AiLevel::Full, true)), "1,0 ГБ");
        // a good card matters only where tags are found
        let best = Card { pixai: true, tensor_rt: true };
        let on_best = |level: AiLevel| level.components(Some(best)).len();
        assert_eq!(on_best(AiLevel::Basic), AiLevel::Basic.components(Some(Card::default())).len());
        // all but the one downloaded only on request
        assert_eq!(on_best(AiLevel::Full), Component::ALL.len() - 1);
    }
}
