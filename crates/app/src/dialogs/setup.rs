use super::{ATTACH_WARNING, body, close, column, heading, note, row, rule, warning};
use crate::{
    i18n::tr,
    state::Controller,
    theme::{Glyph, Kind, PRESETS, button, glyph, hint, label},
    ui::Desktop,
};
use buttercap_controller::{LaunchMode, Profile, format_rate};
use gpui::{Div, FontWeight, div, prelude::*, px};

const INTEGRATION: &str = "The game or its plug-in must load the ButterCap DLL.";
const VULKAN: &str =
    "The game keeps its current renderer. Select Vulkan in the game for live control.";
const STARTUP: &str = "Changes apply at launch only. No live control or frame data.";
const INTEGER_FPS: &str = "Godot requires a whole FPS value.";
const HOOK_APIS: &str = "DirectDraw  ·  Direct3D 8–12  ·  OpenGL";

fn running_status(model: &Controller) -> (&'static str, &'static str) {
    let mode = model.mode();
    if model.detached() {
        ("Detached", "Choose Attach to resume live control.")
    } else if model.active.session.is_some() {
        (
            "Live",
            "All connected instances of this EXE share the saved limit.",
        )
    } else if mode == LaunchMode::Integrated {
        ("Waiting for renderer", INTEGRATION)
    } else if mode.uses_dxgi_injection() {
        ("Waiting for renderer", HOOK_APIS)
    } else if mode.uses_dxgi_proxy() {
        (
            "Waiting for renderer",
            "dxgi.dll  ·  Direct3D 10–12  ·  Present",
        )
    } else if mode.live() {
        ("Waiting for renderer", VULKAN)
    } else {
        ("Game option", STARTUP)
    }
}

fn description(current: LaunchMode) -> String {
    use LaunchMode::*;
    let vulkan_option = "The game must support Vulkan and allow this launch option.";
    let (detail, extra) = match current {
        DxgiInjection => (
            "ButterCap loads a graphics hook into the game at launch.",
            ATTACH_WARNING,
        ),
        DxgiProxy => (
            "The game loads the local dxgi.dll. It forwards calls to Windows and paces DXGI frames.",
            "",
        ),
        Integrated => (INTEGRATION, ""),
        Vulkan => (VULKAN, ""),
        UnityVulkan => (vulkan_option, "-force-vulkan"),
        UnrealVulkan => (vulkan_option, "-vulkan"),
        GodotVulkan => (vulkan_option, "--rendering-driver vulkan"),
        GodotLimit => (INTEGER_FPS, STARTUP),
        UnrealLimit => ("The game may ignore t.MaxFPS.", STARTUP),
    };
    if extra.is_empty() {
        tr(detail).to_owned()
    } else if current == GodotLimit {
        format!("--max-fps  ·  {}\n{}", tr(detail), tr(extra))
    } else {
        format!("{}\n{}", tr(detail), tr(extra))
    }
}

fn modes(model: &Controller, cx: &mut Context<Desktop>) -> Div {
    use LaunchMode::*;
    let theme = model.theme;
    let c = theme.colors();
    let mut content = column(9.);
    if model.running() {
        let (title, description) = running_status(model);
        return content.child(heading(title, c)).child(note(description, c));
    }

    let current = model.mode();
    let vulkan = match current {
        GodotLimit => GodotVulkan,
        UnrealLimit => UnrealVulkan,
        _ => Vulkan,
    };
    let startup = if current == UnrealVulkan {
        UnrealLimit
    } else {
        GodotLimit
    };
    let methods = [
        ("Live Vulkan", vulkan, current.uses_vulkan()),
        ("Runtime hook", DxgiInjection, current == DxgiInjection),
        ("DXGI proxy", DxgiProxy, current == DxgiProxy),
        ("DX / OpenGL", Integrated, current == Integrated),
        ("Game option", startup, !current.live()),
    ];

    let choose = |cx: &mut Context<Desktop>, name: &'static str, mode, selected| {
        button(
            cx,
            theme,
            name,
            tr(name),
            Kind::Choice(selected),
            model.setup.is_some(),
            move |this, _, _| {
                if !selected {
                    this.model.choose_mode(mode);
                }
            },
        )
        .aria_selected(selected)
        .flex_1()
        .min_w_0()
        .px(px(4.))
        .text_size(px(13.))
        .truncate()
        .tooltip(hint(tr(name), theme))
    };
    let mut methods_row = row(6.);
    for (name, mode, selected) in methods {
        methods_row = methods_row.child(choose(cx, name, mode, selected));
    }
    content = content.child(methods_row);
    match current {
        DxgiInjection => content = content.child(heading(HOOK_APIS, c)),
        DxgiProxy => {
            let installed = model
                .dxgi_proxy_state()
                .is_ok_and(|state| state == buttercap_controller::DxgiProxyState::Installed);
            let (action, description) = if installed {
                (
                    "Remove proxy",
                    "Restore the original dxgi.dll and remove the proxy settings.",
                )
            } else {
                (
                    "Install proxy",
                    "Close the game first. Install dxgi.dll beside the EXE.",
                )
            };
            let change = button(
                cx,
                theme,
                "dxgi-proxy",
                tr(action),
                Kind::Secondary,
                model.setup.is_some(),
                move |this, _, _| {
                    if installed {
                        this.model.remove_dxgi_proxy();
                    } else {
                        this.model.install_dxgi_proxy();
                    }
                },
            )
            .tooltip(hint(tr(description), theme));
            content = content.child(
                row(8.)
                    .justify_between()
                    .child(heading("dxgi.dll  ·  DXGI Present / Present1", c))
                    .child(change),
            );
        }
        Integrated => {
            let mut integration = row(8.)
                .justify_between()
                .child(heading("ButterCap SDK  ·  ReShade", c));
            if let Some(game) = &model.setup {
                let bits = game.bits();
                let (title, arch) = if bits == 64 {
                    ("View x64 DLLs", "x64")
                } else {
                    ("View x86 DLLs", "x86")
                };
                let path = model.folder.join("graphics").join(arch);
                let open = button(
                    cx,
                    theme,
                    "graphics-folder",
                    tr(title),
                    Kind::Secondary,
                    true,
                    move |this, _, _| {
                        if crate::platform::show_graphics(&this.model.folder, bits).is_err() {
                            let message = "Could not open the graphics folder. Extract the complete ButterCap ZIP.";
                            this.model.setup_error = Some(message.into());
                        }
                    },
                );
                integration =
                    integration.child(open.tooltip(hint(path.display().to_string(), theme)));
            }
            content = content.child(integration);
        }
        _ => {
            let modes: &[(LaunchMode, &str)] = if current.uses_vulkan() {
                &[
                    (Vulkan, "Default"),
                    (UnityVulkan, "Unity"),
                    (UnrealVulkan, "Unreal"),
                    (GodotVulkan, "Godot"),
                ]
            } else {
                &[(GodotLimit, "Godot 4.2+"), (UnrealLimit, "Unreal Engine")]
            };

            let mut engines = row(6.);
            for &(mode, name) in modes {
                engines = engines.child(choose(cx, name, mode, current == mode));
            }
            content = content.child(engines);
        }
    }
    content.child(note(&description(current), c))
}

fn game_info(model: &Controller) -> Div {
    let theme = model.theme;
    let c = theme.colors();
    let mut game = row(12.).child(glyph(Glyph::Game, c.text, 21.)).child(
        column(2.)
            .id("selected-game")
            .flex_1()
            .min_w_0()
            .child(label(model.active.title(), 16., FontWeight::BOLD, c.text).truncate())
            .child(note(&model.active.location(), c).truncate())
            .tooltip(hint(model.active.path.display().to_string(), theme)),
    );
    if let Some(image) = &model.setup {
        game = game.child(note(if image.bits() == 64 { "x64" } else { "x86" }, c));
    }
    game
}

fn rate_presets(model: &Controller, cx: &mut Context<Desktop>) -> Div {
    let theme = model.theme;
    let request = model.profile().request();
    let mut presets = row(6.);
    for rate in std::iter::once(0).chain(PRESETS) {
        let text = if rate == 0 {
            tr("Off").to_owned()
        } else {
            rate.to_string()
        };
        let selected = request == rate * 1000;
        presets = presets.child(
            button(
                cx,
                theme,
                format!("rate-{rate}"),
                text,
                Kind::Choice(selected),
                true,
                move |this, _, _| {
                    if rate == 0 {
                        this.model.set(Profile {
                            enabled: false,
                            ..this.model.profile()
                        });
                    } else {
                        this.model.rate(rate * 1000);
                    }
                },
            )
            .aria_selected(selected)
            .flex_1()
            .min_w_0()
            .px(px(3.))
            .truncate(),
        );
    }
    presets
}

pub(super) fn show(model: &Controller, cx: &mut Context<Desktop>) -> Div {
    let c = model.theme.colors();
    let profile = model.profile();
    let summary = if profile.enabled {
        format!(
            "{}   ·   {} FPS",
            tr("Frame limit"),
            format_rate(profile.milli_fps)
        )
    } else {
        format!("{}   ·   {}", tr("Frame limit"), tr("Off"))
    };
    let mut content = column(12.)
        .child(game_info(model))
        .child(rule(c))
        .child(modes(model, cx))
        .child(rule(c))
        .child(heading(&summary, c))
        .child(rate_presets(model, cx));
    let mode = model.mode();
    let arguments = mode.arguments(model.base_request());
    let disabled = !mode.live() && !profile.enabled;
    if let Some(message) = &model.setup_error {
        content = content.child(warning(message, c));
    } else {
        let guidance = if model.steam_waiting() {
            "Steam says the game is running. Choose Later to save without starting another copy."
        } else if disabled {
            "Choose a limit for the next launch."
        } else if arguments.is_err() {
            INTEGER_FPS
        } else {
            "For a custom rate, edit the number on the dashboard."
        };
        content = content.child(
            column(3.)
                .child(warning(
                    "Use only in permitted offline games without anti-cheat.",
                    c,
                ))
                .child(note(guidance, c)),
        );
    }
    let can_launch = model.setup.is_some() && !disabled && arguments.is_ok();
    let footer = actions(model, cx, can_launch, &arguments.unwrap_or_default());
    body("game-setup", content, footer, c)
}

fn actions(
    model: &Controller,
    cx: &mut Context<Desktop>,
    can_launch: bool,
    arguments: &[String],
) -> Div {
    let theme = model.theme;
    let mut footer = row(7.)
        .flex_wrap()
        .child(
            button(
                cx,
                theme,
                "forget-profile",
                tr("Forget profile"),
                Kind::Bare,
                true,
                |this, _, _| this.model.forget_game(),
            )
            .tooltip(hint(
                tr("Remove the limit and profile without closing the game."),
                theme,
            )),
        )
        .child(
            button(
                cx,
                theme,
                "advanced",
                tr("Advanced"),
                Kind::Secondary,
                model.setup.is_some(),
                |this, _, _| this.model.open_options(),
            )
            .tooltip(hint(
                format!(
                    "{}  ·  {}  ·  ReShade",
                    tr("Frame generation"),
                    tr("Launcher")
                ),
                theme,
            )),
        )
        .child(div().flex_1());
    if model.running() {
        footer = footer.child(
            button(
                cx,
                theme,
                "done",
                tr("Done"),
                Kind::Primary,
                true,
                |this, _, _| close(this),
            )
            .min_w(px(96.)),
        );
    } else {
        footer = footer.child(button(
            cx,
            theme,
            "later",
            tr("Later"),
            Kind::Bare,
            true,
            |this, _, _| close(this),
        ));
        if model.setup_error.is_some() {
            footer = footer.child(button(
                cx,
                theme,
                "check-again",
                tr("Check again"),
                Kind::Primary,
                true,
                |this, _, _| this.model.setup_game(),
            ));
        } else {
            let launch = button(
                cx,
                theme,
                "launch-game",
                tr("Launch game"),
                Kind::Primary,
                can_launch,
                |this, _, _| {
                    this.model.launch_game();
                },
            )
            .min_w(px(124.))
            .tooltip(hint(
                format!(
                    "{}\n{}\n{}",
                    tr("Launch game"),
                    model.active.path.display(),
                    arguments.join(" ")
                ),
                theme,
            ));
            footer = footer.child(launch);
        }
    }
    footer
}
