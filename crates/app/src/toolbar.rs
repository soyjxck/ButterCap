//! Title bar, app navigation and the shared profile and appearance menus.
use crate::{
    i18n::tr,
    state::Panel,
    theme::*,
    ui::{Desktop, Layout, Menu},
};
use appearance::Theme;
use buttercap_controller::same_path;
use gpui::{prelude::*, *};

fn brand(theme: Theme, width: f32, height: f32) -> Stateful<Div> {
    let c = theme.colors();
    let ink = if theme == Theme::Dark { c.sun } else { c.text };
    let wordmark = svg()
        .data(include_bytes!("../../../website/assets/ButterCap.svg"))
        .w(px(width * 0.82))
        .aspect_ratio(1150. / 186.)
        .text_color(rgb(ink));
    at(0., 0., width, height)
        .id("wordmark")
        .role(Role::Image)
        .aria_label("ButterCap")
        .flex()
        .items_center()
        .justify_center()
        .child(wordmark)
        .window_control_area(WindowControlArea::Drag)
}

struct Bar {
    brand: f32,
    profiles: f32,
    attach: f32,
    add: f32,
    theme: f32,
    window: f32,
    button: f32,
}
impl Bar {
    fn new(w: f32, count: usize) -> Self {
        let compact = w < 875.;
        let button = (w * 0.04).clamp(36., 48.);
        let window = w - 3. * button - 5.;
        let theme = window - 191.;
        let add = theme - if compact { 45. } else { 113. };
        let attach = add - if compact { 45. } else { 100. } - if count > 0 { 21. } else { 0. };
        Self {
            brand: (w * 0.17).clamp(148., 195.),
            profiles: if w < 750. { 50. } else { 165. },
            attach,
            add,
            theme,
            window,
            button,
        }
    }
}

fn games(this: &Desktop) -> usize {
    let rows = this.model.running_games.iter();
    rows.filter(|row| row.is_game(&this.model)).count()
}

pub fn show(this: &Desktop, window: &Window, cx: &mut Context<Desktop>, w: f32, h: f32) -> Div {
    let theme = this.model.theme;
    let count = games(this);
    let c = theme.colors();
    let b = Bar::new(w, count);
    let mut bar = at(0., 0., w, h)
        .bg(rgb(c.bar))
        .border_b_1()
        .border_color(rgb(c.outline))
        .child(brand(theme, b.brand, h))
        .child(
            at(
                b.brand + b.profiles,
                0.,
                (b.attach - b.brand - b.profiles).max(0.),
                h,
            )
            .window_control_area(WindowControlArea::Drag),
        );
    for x in [b.brand, b.add, b.theme, b.window] {
        bar = bar.child(at(x, h * 0.24, 1., h * 0.52).bg(rgb(c.outline)));
    }
    let cell = |x, width| at(x + 2., 4., width - 4., h - 8.);
    let item = |cx: &mut Context<Desktop>,
                id: &'static str,
                caption: &str,
                icon: Glyph,
                full: bool,
                click: fn(&mut Desktop, &mut Window, &mut Context<Desktop>)| {
        button(cx, theme, id, "", Kind::Bare, true, click)
            .px(px(3.))
            .size_full()
            .aria_label(tr(caption).to_owned())
            .tooltip(hint(tr(caption), theme))
            .gap(px(6.))
            .child(glyph(icon, c.text, 19.))
            .when(full, |el| {
                el.child(
                    label(tr(caption), 14., FontWeight::SEMIBOLD, c.text)
                        .min_w_0()
                        .truncate(),
                )
            })
    };
    let profiles = item(
        cx,
        "profiles",
        "Game profiles",
        Glyph::Grid,
        w >= 750.,
        |this, _, _| this.menu = Some(Menu::Profiles),
    )
    .aria_expanded(this.menu == Some(Menu::Profiles))
    .child(glyph(Glyph::Down, c.text, 15.));
    let attach = item(
        cx,
        "attach",
        "Attach",
        Glyph::Game,
        w >= 875.,
        |this, _, _| this.model.open_running(),
    )
    .when(count > 0, |el| {
        el.aria_description(format!("{}: {count}", tr("Running games")))
            .child(
                div()
                    .rounded_full()
                    .size(px(19.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .items_center()
                    .bg(rgb(c.text))
                    .child(label(count.to_string(), 10., FontWeight::BOLD, c.bar)),
            )
    });
    let add = item(
        cx,
        "add-game",
        "Add game",
        Glyph::Plus,
        w >= 875.,
        |this, _, _| this.model.choose_game(),
    );
    let appearance = item(cx, "theme", "Theme", Glyph::Theme, true, |this, _, _| {
        this.menu = Some(Menu::Themes)
    })
    .aria_expanded(this.menu == Some(Menu::Themes))
    .child(glyph(Glyph::Down, c.text, 15.));
    let settings = item(
        cx,
        "settings",
        "Settings",
        Glyph::Settings,
        false,
        |this, _, _| this.model.panel = Panel::Settings,
    );
    let guide = item(cx, "guide", "Guide", Glyph::Help, false, |this, _, _| {
        this.model.panel = Panel::Guide
    })
    .when(this.model.updates.available(), |el| {
        el.child(at(25., 5., 7., 7.).rounded_full().bg(rgb(c.warning)))
    });
    let max = window.is_maximized();
    let minimize = item(
        cx,
        "minimize",
        "Minimize",
        Glyph::Minus,
        false,
        |_, window, _| window.minimize_window(),
    );
    let zoom = item(
        cx,
        "zoom",
        if max { "Restore" } else { "Maximize" },
        if max { Glyph::Restore } else { Glyph::Max },
        false,
        |_, window, _| window.zoom_window(),
    );
    let close = item(cx, "close", "Close", Glyph::Close, false, |_, window, _| {
        window.remove_window()
    });
    bar.child(cell(b.brand, b.profiles).child(profiles))
        .child(cell(b.attach, b.add - b.attach).child(attach))
        .child(cell(b.add, b.theme - b.add).child(add))
        .child(cell(b.theme, 111.).child(appearance))
        .child(cell(b.theme + 111., 40.).child(settings))
        .child(cell(b.theme + 151., 40.).child(guide))
        .child(cell(b.window, b.button).child(minimize))
        .child(cell(b.window + b.button, b.button).child(zoom))
        .child(cell(b.window + 2. * b.button, b.button).child(close))
}

pub fn menu(
    this: &mut Desktop,
    cx: &mut Context<Desktop>,
    menu: Menu,
    w: f32,
    h: f32,
    layout: &Layout,
) -> Div {
    let theme = this.model.theme;
    let c = theme.colors();
    let b = Bar::new(w, games(this));
    let top = layout.y + layout.h * 0.28;
    let (name, x, y, width) = match menu {
        Menu::Themes => ("Theme", b.theme, layout.bar + 2., 210.),
        Menu::Profiles => ("Game profiles", b.brand, layout.bar + 2., 424.),
        Menu::Targets => ("Game profiles", layout.x, top, 424.),
        Menu::Renderer => ("Demo renderer", layout.x + layout.w - 180., top, 180.),
    };
    let mut list = popup(theme)
        .id("menu")
        .role(Role::Menu)
        .aria_label(tr(name).to_owned())
        .track_focus(&this.overlay_focus)
        .absolute()
        .top(px(y))
        .left(px(x.min(w - width - 10.)))
        .w(px(width));
    match menu {
        Menu::Themes => {
            for t in Theme::ALL {
                let palette = t.colors();
                let selected = t == theme;
                list=list.child(button(cx,theme,t.name(),"",Kind::Bare,true,move |this,_,_| {
                    this.menu=None;
                    this.model.set_theme(t);
                    if t.save(&this.model.folder).is_err() {
                        this.model.inform("Couldn’t save ButterCap.theme. This theme applies for this session only.");
                    }
                }).role(Role::MenuItemRadio).aria_toggled(selected.into())
                .aria_label(tr(t.name()).to_owned()).justify_start().h(px(41.)).gap(px(10.))
                .child(div().size(px(23.)).flex_none().bg(rgb(palette.canvas)).border_1().border_color(rgb(c.outline))
                    .rounded_full().flex().items_center().justify_center().child(div().rounded_full().size(px(11.)).bg(rgb(palette.sun))))
                .child(label(tr(t.name()),14.,FontWeight::SEMIBOLD,c.text).flex_1().truncate())
                .when(selected,|el|el.child(glyph(Glyph::Check,c.text,18.))));
            }
        }
        Menu::Renderer => {
            for (gl, name) in [(false, "Direct3D 11"), (true, "OpenGL")] {
                list = list.child(
                    button(
                        cx,
                        theme,
                        name,
                        name,
                        Kind::Choice(this.model.orbit_gl() == gl),
                        true,
                        move |this, _, _| {
                            this.model.set_orbit_gl(gl);
                            this.menu = None;
                        },
                    )
                    .role(Role::MenuItemRadio)
                    .h(px(36.)),
                );
            }
        }
        Menu::Profiles | Menu::Targets => {
            let targets = this.model.targets.iter();
            let keys = targets.map(|t| format!("{:?} {}", t.id(), t.path.display()));
            this.list.track(keys, cx);
            let mut rows = div()
                .id("profile-scroll")
                .track_scroll(this.list.scroll())
                .max_h(px((h - y - 30.).min(416.)))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.));
            for (i, (target, [focus, _])) in
                this.model.targets.iter().zip(this.list.rows()).enumerate()
            {
                let selected = target.id() == this.model.active.id()
                    && same_path(&target.path, &this.model.active.path);
                let title = target.title();
                let detail = this.model.detail(target);
                rows = rows.child(
                    button(
                        cx,
                        theme,
                        ("profile", i),
                        "",
                        Kind::Bare,
                        true,
                        move |this, _, _| {
                            this.model.select(i);
                            this.menu = None;
                        },
                    )
                    .role(Role::MenuItemRadio)
                    .aria_toggled(selected.into())
                    .track_focus(focus)
                    .aria_label(title.clone())
                    .aria_description(detail.clone())
                    .h(px(54.))
                    .justify_start()
                    .gap(px(12.))
                    .when(selected, |el| el.bg(rgb(c.hover)))
                    .tooltip(hint(
                        format!("{}\n{}", target.path.display(), detail),
                        theme,
                    ))
                    .child(glyph(Glyph::Game, c.text, 21.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(label(title, 15., FontWeight::BOLD, c.text).truncate())
                            .child(label(detail, 12., FontWeight::NORMAL, c.secondary).truncate()),
                    )
                    .when(selected, |el| el.child(glyph(Glyph::Check, c.text, 18.))),
                );
            }
            list = list.child(rows);
        }
    }
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .id("menu-mask")
                .absolute()
                .inset_0()
                .occlude()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                })),
        )
        .child(list)
}
