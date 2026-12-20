use iced::{
    Alignment, Border, Color, Element, Fill, Font, Length, Shadow, Theme, Vector,
    font::Weight,
    widget::{
        Space, button, checkbox, column, container, pick_list, row, text, text_input, tooltip,
    },
};
use trogdor::model::DesktopTheme;

#[derive(Debug, Clone, Copy)]
pub struct Colors {
    pub background: Color,
    pub well: Color,
    pub surface: Color,
    pub raised: Color,
    pub border_subtle: Color,
    pub ink: Color,
    pub muted: Color,
    pub line: Color,
    pub accent: Color,
    pub primary_bg: Color,
    pub on_accent: Color,
    pub positive: Color,
    pub warning: Color,
    pub negative: Color,
    pub shadow: Color,
}

const fn hex(n: u32) -> Color {
    Color::from_rgb8((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

pub fn colors(choice: DesktopTheme) -> Colors {
    match choice {
        DesktopTheme::Graphite => Colors {
            background: hex(0x0E1217),
            well: hex(0x0A0D12),
            surface: hex(0x171D26),
            raised: hex(0x202834),
            border_subtle: hex(0x273140),
            ink: hex(0xF2F5FA),
            muted: hex(0xA4B2C4),
            line: hex(0x3A4758),
            accent: hex(0xFFA76B),
            primary_bg: hex(0xFFA76B),
            on_accent: hex(0x0E1217),
            positive: hex(0x7CD8AA),
            warning: hex(0xF2C264),
            negative: hex(0xFF9494),
            shadow: Color::from_rgba(0.0, 0.0, 0.0, 0.28),
        },
        DesktopTheme::Paper => Colors {
            background: hex(0xECEFF4),
            well: hex(0xE1E6EE),
            surface: hex(0xFFFFFF),
            raised: hex(0xF4F7FA),
            border_subtle: hex(0xD3DCE6),
            ink: hex(0x151E2B),
            muted: hex(0x4D5B6E),
            line: hex(0xA6B2C2),
            accent: hex(0xA43D12),
            primary_bg: hex(0xA43D12),
            on_accent: hex(0xFFFFFF),
            positive: hex(0x1D6540),
            warning: hex(0x8A4F00),
            negative: hex(0xAE2735),
            shadow: Color::from_rgba(0.06, 0.09, 0.16, 0.07),
        },
        DesktopTheme::Midnight => Colors {
            background: hex(0x0A101E),
            well: hex(0x070C17),
            surface: hex(0x121E33),
            raised: hex(0x1B2C47),
            border_subtle: hex(0x233756),
            ink: hex(0xEFF4FF),
            muted: hex(0xA7B9D6),
            line: hex(0x3E5576),
            accent: hex(0x8FC0FF),
            primary_bg: hex(0x8FC0FF),
            on_accent: hex(0x0A101E),
            positive: hex(0x7FDBBA),
            warning: hex(0xF4CA6E),
            negative: hex(0xFF9EA9),
            shadow: Color::from_rgba(0.0, 0.02, 0.08, 0.34),
        },
        DesktopTheme::DreSynth => Colors {
            background: hex(0x0D0221),
            well: hex(0x0A0118),
            surface: hex(0x12042B),
            raised: hex(0x150530),
            border_subtle: hex(0x0D4A56),
            ink: hex(0xF0E6FF),
            muted: hex(0xA498C8),
            line: hex(0x00D4AA),
            accent: hex(0x00FFCC),
            primary_bg: hex(0x00FFCC),
            on_accent: hex(0x0D0221),
            positive: hex(0x52FF7A),
            warning: hex(0xF5E642),
            negative: hex(0xFF2A6D),
            shadow: Color::from_rgba(0.0, 0.0, 0.06, 0.48),
        },
        DesktopTheme::Pedurple => Colors {
            background: hex(0x1A1A20),
            well: hex(0x14141A),
            surface: hex(0x1F1F26),
            raised: hex(0x2B2735),
            border_subtle: hex(0x3A3A46),
            ink: hex(0xF4F3F7),
            muted: hex(0xA09DAB),
            line: hex(0x7D68AD),
            accent: hex(0xB07CFF),
            primary_bg: hex(0x9146FF),
            on_accent: hex(0xFFFFFF),
            positive: hex(0x3ECF8E),
            warning: hex(0xF5B642),
            negative: hex(0xFF5C6A),
            shadow: Color::from_rgba(0.0, 0.0, 0.04, 0.36),
        },
    }
}

pub fn font_semibold() -> Font {
    Font {
        weight: Weight::Semibold,
        ..Font::DEFAULT
    }
}

pub fn font_mono_bold() -> Font {
    Font {
        weight: Weight::Bold,
        ..Font::MONOSPACE
    }
}

pub fn kicker<'a, M: 'a>(label: impl Into<String>, c: Colors) -> Element<'a, M> {
    text(label.into().to_uppercase())
        .size(10)
        .font(font_semibold())
        .color(c.muted)
        .into()
}

pub fn status_dot<'a, M: 'a>(color: Color, size: f32) -> Element<'a, M> {
    container(Space::new().width(size).height(size))
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: (size * 0.5).into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

pub fn divider<'a, M: 'a>(c: Colors) -> Element<'a, M> {
    container(Space::new().width(Fill).height(1))
        .style(move |_| container::Style {
            background: Some(c.border_subtle.into()),
            ..Default::default()
        })
        .into()
}

pub fn pill<'a, M: 'a>(
    label: impl Into<String>,
    fg: Color,
    bg: Color,
    border: Color,
) -> Element<'a, M> {
    container(text(label.into()).size(11).font(font_semibold()).color(fg))
        .padding([2, 8])
        .style(move |_| container::Style {
            background: Some(bg.into()),
            border: Border {
                radius: 999.into(),
                width: 1.0,
                color: border,
            },
            ..Default::default()
        })
        .into()
}

pub fn status_pill<'a, M: 'a>(
    label: impl Into<String>,
    dot_color: Color,
    c: Colors,
) -> Element<'a, M> {
    let bg = mix(c.raised, dot_color, 0.14);
    let border = mix(c.border_subtle, dot_color, 0.42);
    container(
        row![
            status_dot(dot_color, 7.0),
            text(label.into())
                .size(11)
                .wrapping(iced::widget::text::Wrapping::None)
                .font(font_semibold())
                .color(c.ink),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([3, 9])
    .style(move |_| container::Style {
        background: Some(bg.into()),
        border: Border {
            radius: 999.into(),
            width: 1.0,
            color: border,
        },
        ..Default::default()
    })
    .into()
}

pub fn provider_name(id: &str) -> &str {
    match id {
        "claude" => "Claude",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "gemini" => "Gemini",
        "copilot" => "Copilot",
        "grok" => "Grok",
        "opencode" => "OpenCode",
        "openrouter" => "OpenRouter",
        "pi" => "Pi",
        _ => id,
    }
}

pub fn mix(a: Color, b: Color, amount: f32) -> Color {
    Color::from_rgb(
        a.r + (b.r - a.r) * amount,
        a.g + (b.g - a.g) * amount,
        a.b + (b.b - a.b) * amount,
    )
}

fn luminance(c: Color) -> f32 {
    let channel = |n: f32| {
        if n <= 0.04045 {
            n / 12.92
        } else {
            ((n + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.7152 * 0.0 + 0.0722 * channel(c.b)
}

pub(crate) fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// High-contrast ember alert banner palette (border, fill, dot) verified >= 4.5:1 across all themes.
pub fn ember_banner(choice: DesktopTheme) -> (Color, Color, Color) {
    let c = colors(choice);
    match choice {
        DesktopTheme::Graphite => {
            let ember = mix(hex(0xD97757), c.accent, 0.45);
            (ember, mix(c.surface, ember, 0.10), ember)
        }
        DesktopTheme::Paper => {
            let ember = mix(hex(0xD97757), c.accent, 0.55);
            (ember, mix(c.surface, ember, 0.08), ember)
        }
        DesktopTheme::Midnight => {
            let ember = hex(0xE88B5A);
            (ember, mix(c.surface, ember, 0.11), ember)
        }
        DesktopTheme::DreSynth => {
            let ember = hex(0xFF44EE);
            (ember, mix(c.surface, ember, 0.10), ember)
        }
        DesktopTheme::Pedurple => {
            let ember = hex(0xB07CFF);
            (ember, mix(c.surface, ember, 0.10), ember)
        }
    }
}

/// Selected session card background preserving >= 4.5:1 text/muted/negative contrast on all themes.
pub fn selected_card_bg(choice: DesktopTheme, accent: Color) -> Color {
    let c = colors(choice);
    match choice {
        DesktopTheme::Paper => mix(c.surface, accent, 0.06),
        DesktopTheme::Graphite | DesktopTheme::Midnight => mix(c.raised, accent, 0.14),
        DesktopTheme::DreSynth => mix(c.raised, accent, 0.10),
        DesktopTheme::Pedurple => mix(c.surface, accent, 0.09),
    }
}

/// Crew's brand-inspired hue families, adapted to the current native theme.
/// Health keeps its semantic colors and labels; color never replaces the provider name.
pub fn provider_colors(provider: &str, mut c: Colors) -> Colors {
    let brand = hex(match provider {
        "claude" => 0xD97757,
        "codex" => 0x5B9A83,
        "antigravity" => 0x4D8CEC,
        "gemini" => 0x7A7BD0,
        "copilot" => 0x9A78C8,
        "grok" => 0x737C88,
        "opencode" => 0x918A7E,
        "pi" => 0xD6AA50,
        "openrouter" => 0x96A83A,
        _ => 0x85858B,
    });
    c.surface = mix(c.surface, brand, 0.07);
    c.raised = mix(c.raised, brand, 0.10);
    let readable = |color| {
        (0..=100)
            .map(|i| mix(color, c.ink, i as f32 / 100.))
            .find(|fg| {
                [c.background, c.well, c.surface, c.raised]
                    .iter()
                    .all(|bg| contrast(*fg, *bg) >= 4.5)
            })
            .unwrap_or(c.ink)
    };
    c.accent = readable(brand);
    c.muted = readable(c.muted);
    c.border_subtle = mix(c.border_subtle, brand, 0.28);
    c.line = mix(c.line, brand, 0.35);
    c
}

pub fn provider_button(c: Colors, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(if hovered { c.raised } else { c.surface }.into()),
        text_color: c.ink,
        border: Border {
            radius: 10.into(),
            width: 1.0,
            color: if hovered { c.accent } else { c.border_subtle },
        },
        shadow: Shadow {
            color: c.shadow,
            offset: Vector::new(0.0, if hovered { 3.0 } else { 1.5 }),
            blur_radius: if hovered { 10.0 } else { 6.0 },
        },
        ..Default::default()
    }
}

pub fn theme(choice: DesktopTheme) -> Theme {
    let c = colors(choice);
    Theme::custom(
        choice.to_string(),
        iced::theme::Palette {
            background: c.background,
            text: c.ink,
            primary: c.accent,
            success: c.positive,
            danger: c.negative,
            warning: c.warning,
        },
    )
}

pub fn panel<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    c: Colors,
) -> iced::widget::Container<'a, M> {
    container(content)
        .padding(18)
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(c.surface.into()),
            text_color: Some(c.ink),
            border: Border {
                radius: 14.into(),
                width: 1.0,
                color: c.border_subtle,
            },
            shadow: Shadow {
                color: c.shadow,
                offset: Vector::new(0.0, 3.0),
                blur_radius: 14.0,
            },
            ..Default::default()
        })
}

pub fn sub_card<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    c: Colors,
) -> iced::widget::Container<'a, M> {
    container(content)
        .padding([12, 14])
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(c.raised.into()),
            text_color: Some(c.ink),
            border: Border {
                radius: 11.into(),
                width: 1.0,
                color: c.border_subtle,
            },
            ..Default::default()
        })
}

/// Subtle accent-tinted highlight card for hero onboarding/summary callouts.
/// Preserves >= 4.5:1 WCAG AA contrast for `c.ink` and `c.muted` across all 5 themes.
pub fn hero_card_bg(c: Colors, accent: Color) -> Color {
    mix(c.surface, accent, 0.06)
}

pub fn hero_card<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    accent: Color,
    c: Colors,
) -> iced::widget::Container<'a, M> {
    let bg = hero_card_bg(c, accent);
    let border_col = mix(c.border_subtle, accent, 0.36);
    container(content)
        .padding([14, 16])
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(bg.into()),
            text_color: Some(c.ink),
            border: Border {
                radius: 13.into(),
                width: 1.0,
                color: border_col,
            },
            shadow: Shadow {
                color: c.shadow,
                offset: Vector::new(0.0, 2.0),
                blur_radius: 10.0,
            },
            ..Default::default()
        })
}

/// Welcoming, balanced empty-state card (never a hollow void or dead-end one-liner).
pub fn empty_state_card<'a, M: 'a>(
    badge: impl Into<String>,
    title: impl Into<String>,
    body: impl Into<String>,
    c: Colors,
) -> Element<'a, M> {
    hero_card(
        column![
            status_pill(badge, c.accent, c),
            text(title.into())
                .size(16)
                .font(font_semibold())
                .color(c.ink),
            text(body.into())
                .size(12)
                .color(c.muted)
                .align_x(Alignment::Center),
        ]
        .spacing(8)
        .max_width(420)
        .align_x(Alignment::Center),
        c.accent,
        c,
    )
    .padding([24, 24])
    .center_x(Fill)
    .into()
}

pub fn well_box<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    c: Colors,
) -> iced::widget::Container<'a, M> {
    container(content)
        .padding([9, 12])
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(c.well.into()),
            text_color: Some(c.ink),
            border: Border {
                radius: 9.into(),
                width: 1.0,
                color: c.border_subtle,
            },
            ..Default::default()
        })
}

/// Editorial card with a crisp 3.5px colored left rail and subtle surface tint.
pub fn rail_card<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    rail_color: Color,
    c: Colors,
) -> iced::widget::Container<'a, M> {
    let rail = container(Space::new().width(3.5).height(Fill)).style(move |_| container::Style {
        background: Some(rail_color.into()),
        ..Default::default()
    });
    container(
        row![
            rail,
            container(content)
                .padding([12, 14])
                .width(Fill)
                .height(Fill)
        ]
        .width(Fill)
        .height(Fill),
    )
    .clip(true)
    .width(Fill)
    .style(move |_| container::Style {
        background: Some(c.surface.into()),
        text_color: Some(c.ink),
        border: Border {
            radius: 12.into(),
            width: 1.0,
            color: c.border_subtle,
        },
        shadow: Shadow {
            color: c.shadow,
            offset: Vector::new(0.0, 2.0),
            blur_radius: 8.0,
        },
        ..Default::default()
    })
}

/// Scroll-safe list-row card with a rounded vertical provider accent bar (never collapses inside `scrollable`).
pub fn rail_row<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    rail_color: Color,
    bar_height: f32,
    c: Colors,
) -> iced::widget::Container<'a, M> {
    let bar =
        container(Space::new().width(3.5).height(bar_height)).style(move |_| container::Style {
            background: Some(rail_color.into()),
            border: Border {
                radius: 2.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    container(
        row![bar, container(content).width(Fill)]
            .spacing(12)
            .align_y(Alignment::Center)
            .width(Fill),
    )
    .padding([10, 14])
    .width(Fill)
    .style(move |_| container::Style {
        background: Some(c.raised.into()),
        text_color: Some(c.ink),
        border: Border {
            radius: 11.into(),
            width: 1.0,
            color: c.border_subtle,
        },
        ..Default::default()
    })
}

/// Subtle warning-tinted surface for inline Drain-then-Flip strips, guaranteed >= 4.5:1 contrast.
pub fn drain_strip_bg(c: Colors) -> Color {
    mix(c.surface, c.warning, 0.07)
}

/// Recessed segmented control track (`well` pill) for navigation and sub-tab switches.
pub fn segmented_track<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    c: Colors,
) -> iced::widget::Container<'a, M> {
    container(content)
        .padding(4)
        .style(move |_| container::Style {
            background: Some(c.well.into()),
            border: Border {
                radius: 12.into(),
                width: 1.0,
                color: c.border_subtle,
            },
            ..Default::default()
        })
}

/// Compact segmented chart-style switcher matching `timeframe_selector` styling.
pub fn chart_switcher<'a, T: Copy + PartialEq + 'a, M: Clone + 'a>(
    options: &[(T, &'static str)],
    active: T,
    on_select: impl Fn(T) -> M,
    c: Colors,
) -> Element<'a, M> {
    let mut items = row![].spacing(2);
    for &(opt, label) in options {
        let is_active = opt == active;
        items = items.push(
            iced::widget::button(text(label).size(11).font(if is_active {
                font_semibold()
            } else {
                iced::Font::DEFAULT
            }))
            .padding([4, 9])
            .style(segment_button(is_active))
            .on_press(on_select(opt)),
        );
    }
    segmented_track(items, c).into()
}

/// Clean 2-row capacity gauge: label + bold mono value ABOVE a 6px rounded bar
/// (dashed track when capacity is unknown/uncapped — zero text clipping!).
pub fn quota_gauge<'a, M: 'a>(
    label: impl Into<String>,
    value_text: impl Into<String>,
    pct: Option<f32>,
    value_color: Color,
    fill_color: Color,
    c: Colors,
) -> Element<'a, M> {
    let header = row![
        text(label.into()).size(11).color(c.muted),
        Space::new().width(Fill),
        text(value_text.into())
            .size(11)
            .font(font_mono_bold())
            .color(value_color),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Fill);

    let track: Element<'a, M> = match pct.filter(|r| r.is_finite() && (0.0..=1.0).contains(r)) {
        Some(ratio) => {
            let fill_ratio = ratio.clamp(0.0, 1.0);
            let filled = ((fill_ratio * 1000.0).round() as u16).clamp(0, 1000);
            let empty = 1000u16.saturating_sub(filled);
            let mut bar = row![].width(Fill).height(6);
            if filled > 0 {
                bar = bar.push(
                    container(Space::new().width(Fill).height(6))
                        .width(Length::FillPortion(filled))
                        .style(move |_| container::Style {
                            background: Some(fill_color.into()),
                            border: Border {
                                radius: 3.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                );
            }
            if empty > 0 {
                bar = bar.push(Space::new().width(Length::FillPortion(empty)));
            }
            container(bar)
                .width(Fill)
                .height(6)
                .clip(true)
                .style(move |_| container::Style {
                    background: Some(c.well.into()),
                    border: Border {
                        radius: 3.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .into()
        }
        None => {
            let mut dashes = row![].spacing(4).width(Fill).height(6);
            for _ in 0..8 {
                dashes = dashes.push(
                    container(Space::new().width(Fill).height(2))
                        .width(Fill)
                        .style(move |_| container::Style {
                            background: Some(c.border_subtle.into()),
                            border: Border {
                                radius: 1.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                );
            }
            container(dashes)
                .width(Fill)
                .height(6)
                .align_y(Alignment::Center)
                .into()
        }
    };

    column![header, track].spacing(4).width(Fill).into()
}

pub fn semantic_quota_color(pct_used: f32, default_accent: Color, c: Colors) -> Color {
    if pct_used >= 90.0 {
        c.negative
    } else if pct_used >= 70.0 {
        c.warning
    } else {
        default_accent
    }
}

fn themed_colors(theme: &Theme) -> Colors {
    let background = theme.palette().background;
    colors(if background == colors(DesktopTheme::Paper).background {
        DesktopTheme::Paper
    } else if background == colors(DesktopTheme::Midnight).background {
        DesktopTheme::Midnight
    } else if background == colors(DesktopTheme::DreSynth).background {
        DesktopTheme::DreSynth
    } else if background == colors(DesktopTheme::Pedurple).background {
        DesktopTheme::Pedurple
    } else {
        DesktopTheme::Graphite
    })
}

pub fn nav_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let c = themed_colors(theme);
        if active {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(mix(c.raised, c.accent, if hovered { 0.20 } else { 0.13 }).into()),
                text_color: c.ink,
                border: Border {
                    radius: 8.into(),
                    width: 1.0,
                    color: mix(c.border_subtle, c.accent, if hovered { 0.85 } else { 0.62 }),
                },
                shadow: Shadow {
                    color: c.shadow,
                    offset: Vector::new(0.0, 1.0),
                    blur_radius: 4.0,
                },
                ..Default::default()
            }
        } else {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: if hovered {
                    Some(mix(c.well, c.raised, 0.72).into())
                } else {
                    None
                },
                text_color: if hovered { c.ink } else { c.muted },
                border: Border {
                    radius: 8.into(),
                    width: 0.0,
                    color: Color::TRANSPARENT,
                },
                ..Default::default()
            }
        }
    }
}

pub fn segment_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let c = themed_colors(theme);
        if active {
            button::Style {
                background: Some(c.raised.into()),
                text_color: c.ink,
                border: Border {
                    radius: 8.into(),
                    width: 1.0,
                    color: mix(c.line, c.accent, 0.30),
                },
                ..Default::default()
            }
        } else {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: if hovered {
                    Some(mix(c.well, c.raised, 0.60).into())
                } else {
                    None
                },
                text_color: if hovered { c.ink } else { c.muted },
                border: Border {
                    radius: 8.into(),
                    width: 0.0,
                    color: Color::TRANSPARENT,
                },
                ..Default::default()
            }
        }
    }
}

pub fn secondary(theme: &Theme, status: button::Status) -> button::Style {
    let c = themed_colors(theme);
    let disabled = matches!(status, button::Status::Disabled);
    let hovered = matches!(status, button::Status::Hovered);
    let pressed = matches!(status, button::Status::Pressed);
    button::Style {
        background: Some(
            if disabled {
                c.surface
            } else if pressed {
                mix(c.raised, c.well, 0.35)
            } else if hovered {
                mix(c.raised, c.accent, 0.08)
            } else {
                c.raised
            }
            .into(),
        ),
        text_color: if disabled { c.muted } else { c.ink },
        border: Border {
            radius: 8.into(),
            width: 1.0,
            color: if disabled {
                c.border_subtle
            } else if hovered || pressed {
                c.accent
            } else {
                mix(c.border_subtle, c.line, 0.75)
            },
        },
        ..Default::default()
    }
}

fn primary_state_bg(c: Colors, status: button::Status) -> Color {
    // When primary label text is lighter than the button fill (Paper, Pedurple), darken toward
    // black on hover/press so contrast strictly increases (>= 4.5:1) instead of lightening.
    let target = if luminance(c.on_accent) > luminance(c.primary_bg) {
        Color::BLACK
    } else {
        c.background
    };
    match status {
        button::Status::Hovered => mix(c.primary_bg, target, 0.12),
        button::Status::Pressed => mix(c.primary_bg, target, 0.22),
        _ => c.primary_bg,
    }
}

pub fn primary(theme: &Theme, status: button::Status) -> button::Style {
    if matches!(status, button::Status::Disabled) {
        secondary(theme, status)
    } else {
        let c = themed_colors(theme);
        let bg = primary_state_bg(c, status);
        let hovered = matches!(status, button::Status::Hovered);
        button::Style {
            background: Some(bg.into()),
            text_color: c.on_accent,
            border: Border {
                radius: 8.into(),
                width: 0.0,
                color: Color::TRANSPARENT,
            },
            shadow: Shadow {
                color: c.shadow,
                offset: Vector::new(0.0, if hovered { 3.0 } else { 1.5 }),
                blur_radius: if hovered { 10.0 } else { 5.0 },
            },
            ..Default::default()
        }
    }
}

/// High-contrast checkbox style holding >= 3.0:1 WCAG UI component border contrast when unchecked
/// and >= 4.5:1 checkmark contrast when checked across all 5 desktop themes.
pub fn checkbox_style(theme: &Theme, status: checkbox::Status) -> checkbox::Style {
    let c = themed_colors(theme);
    let (is_checked, hovered, disabled) = match status {
        checkbox::Status::Active { is_checked } => (is_checked, false, false),
        checkbox::Status::Hovered { is_checked } => (is_checked, true, false),
        checkbox::Status::Disabled { is_checked } => (is_checked, false, true),
    };
    let unchecked_border = if disabled {
        c.line
    } else if hovered {
        c.accent
    } else {
        c.muted
    };
    checkbox::Style {
        background: if is_checked {
            if disabled {
                mix(c.primary_bg, c.surface, 0.45)
            } else if hovered {
                primary_state_bg(c, button::Status::Hovered)
            } else {
                c.primary_bg
            }
        } else if hovered {
            mix(c.well, c.accent, 0.10)
        } else {
            c.well
        }
        .into(),
        icon_color: c.on_accent,
        border: Border {
            radius: 5.into(),
            width: if is_checked { 1.0 } else { 1.5 },
            color: if is_checked {
                if disabled {
                    mix(c.primary_bg, c.surface, 0.45)
                } else {
                    c.primary_bg
                }
            } else {
                unchecked_border
            },
        },
        text_color: Some(if disabled { c.muted } else { c.ink }),
    }
}

/// Crisp recessed text-input style with clear focus ring across all 5 desktop themes.
pub fn input_style(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let c = themed_colors(theme);
    let (border_color, bg) = match status {
        text_input::Status::Focused { .. } => (c.accent, c.well),
        text_input::Status::Hovered => (mix(c.line, c.accent, 0.55), c.well),
        text_input::Status::Disabled => (c.border_subtle, c.surface),
        text_input::Status::Active => (c.line, c.well),
    };
    text_input::Style {
        background: bg.into(),
        border: Border {
            radius: 8.into(),
            width: 1.0,
            color: border_color,
        },
        icon: c.muted,
        placeholder: c.muted,
        value: c.ink,
        selection: mix(c.accent, c.well, 0.55),
    }
}

/// Refined dropdown trigger style matching `secondary` button elevation.
pub fn pick_list_style(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let c = themed_colors(theme);
    let border_color = match status {
        pick_list::Status::Opened { .. } | pick_list::Status::Hovered => c.accent,
        pick_list::Status::Active => mix(c.border_subtle, c.line, 0.75),
    };
    pick_list::Style {
        text_color: c.ink,
        placeholder_color: c.muted,
        handle_color: c.muted,
        background: c.raised.into(),
        border: Border {
            radius: 8.into(),
            width: 1.0,
            color: border_color,
        },
    }
}

/// Opaque elevated dropdown menu style with crisp border and shadow across all 5 themes.
pub fn pick_list_menu_style(theme: &Theme) -> iced::widget::overlay::menu::Style {
    let c = themed_colors(theme);
    let surface = tooltip_surface(c, c.line);
    iced::widget::overlay::menu::Style {
        background: surface.background.unwrap_or_else(|| c.raised.into()),
        border: Border {
            radius: 9.into(),
            width: 1.0,
            color: c.line,
        },
        text_color: c.ink,
        selected_text_color: c.on_accent,
        selected_background: c.primary_bg.into(),
        shadow: surface.shadow,
    }
}

fn is_unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
        )
}

pub fn sanitize_display(value: &str, limit: usize) -> String {
    value
        .chars()
        .filter(|&c| !is_unsafe_char(c))
        .take(limit)
        .collect()
}

pub fn compact(value: &str, limit: usize) -> String {
    let flat = value
        .chars()
        .map(|c| if is_unsafe_char(c) { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if flat.chars().count() <= limit {
        flat
    } else {
        format!(
            "{}…",
            flat.chars()
                .take(limit.saturating_sub(1))
                .collect::<String>()
        )
    }
}

/// Opaque floating tooltip surface with crisp border and drop shadow so hover text
/// never overlays unreadably on top of underlying UI widgets or charts in any theme.
pub fn tooltip_surface(c: Colors, border_color: Color) -> container::Style {
    let is_light = luminance(c.background) > 0.5;
    let bg = if is_light {
        c.surface
    } else {
        mix(c.raised, c.ink, 0.04)
    };
    let shadow_color = if is_light {
        Color::from_rgba(0.06, 0.09, 0.16, 0.18)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.52)
    };
    container::Style {
        background: Some(Color { a: 1.0, ..bg }.into()),
        text_color: Some(c.ink),
        border: Border {
            radius: 7.into(),
            width: 1.0,
            color: border_color,
        },
        shadow: Shadow {
            color: shadow_color,
            offset: Vector::new(0.0, 3.0),
            blur_radius: 12.0,
        },
        ..Default::default()
    }
}

/// Canonical styled tooltip: opaque background, border, drop shadow, viewport snapping,
/// and sanitized wrapped text. All desktop tooltips must route through `appearance::tip*`
/// or `appearance::hint` (enforced by unit tests) so bare transparent text never occurs.
pub fn tip<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    label: impl Into<String>,
    pos: tooltip::Position,
    c: Colors,
) -> Element<'a, M> {
    tip_styled(content, label, pos, c.line, 380.0, c)
}

/// Styled tooltip with a custom semantic border color (e.g. `c.warning`) and max width.
pub fn tip_styled<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    label: impl Into<String>,
    pos: tooltip::Position,
    border_color: Color,
    max_width: f32,
    c: Colors,
) -> Element<'a, M> {
    let clean_tip = sanitize_display(&label.into(), 512);
    tooltip(
        content,
        container(text(clean_tip).size(12).color(c.ink))
            .padding([6, 10])
            .max_width(max_width)
            .style(move |_| tooltip_surface(c, border_color)),
        pos,
    )
    .gap(6)
    .snap_within_viewport(true)
    .into()
}

pub fn hint<'a, M: 'a>(
    label: impl Into<String>,
    full: impl Into<String>,
    c: Colors,
) -> Element<'a, M> {
    hint_colored(label, c.ink, full, c)
}

/// Inline trigger label tinted with `label_color` while preserving unmodified `base_c.ink`
/// and `tooltip_surface(base_c, base_c.line)` (>= 7.0:1 WCAG AAA contrast) on the floating tooltip.
pub fn hint_colored<'a, M: 'a>(
    label: impl Into<String>,
    label_color: Color,
    full: impl Into<String>,
    base_c: Colors,
) -> Element<'a, M> {
    let clean_label = sanitize_display(&label.into(), 256);
    let clean_full = sanitize_display(&full.into(), 512);
    tooltip(
        text(clean_label).size(13).color(label_color),
        container(text(clean_full).size(13).color(base_c.ink))
            .padding(10)
            .max_width(650)
            .style(move |_| tooltip_surface(base_c, base_c.line)),
        tooltip::Position::FollowCursor,
    )
    .gap(6)
    .snap_within_viewport(true)
    .into()
}

pub fn page_range(page: usize, len: usize, size: usize) -> std::ops::Range<usize> {
    if size == 0 || len == 0 {
        return 0..0;
    }
    let page = page.min((len - 1) / size);
    let start = page * size;
    start..(start + size).min(len)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_palette_keeps_text_contrast_across_themes_and_states() {
        for theme in DesktopTheme::ALL {
            for id in [
                "claude",
                "codex",
                "antigravity",
                "gemini",
                "copilot",
                "grok",
                "opencode",
                "pi",
                "openrouter",
                "unknown",
            ] {
                let c = provider_colors(id, colors(theme));
                for fg in [c.ink, c.muted, c.accent] {
                    for bg in [c.background, c.well, c.surface, c.raised] {
                        assert!(contrast(fg, bg) >= 4.5, "{theme} {id}: {fg:?} on {bg:?}");
                    }
                }
                assert_eq!(c.positive, colors(theme).positive);
                assert_eq!(c.warning, colors(theme).warning);
                assert_eq!(c.negative, colors(theme).negative);
            }
        }
    }
    #[test]
    fn themes_keep_text_and_status_legible_on_every_surface() {
        for theme in DesktopTheme::ALL {
            let c = colors(theme);
            let (_, banner_bg, _) = ember_banner(theme);
            assert!(
                contrast(c.ink, banner_bg) >= 4.5,
                "{theme}: ink on ember banner"
            );
            assert!(
                contrast(c.muted, banner_bg) >= 4.5,
                "{theme}: muted on ember banner"
            );
            let drain_bg = drain_strip_bg(c);
            assert!(
                contrast(c.ink, drain_bg) >= 4.5,
                "{theme}: ink on drain strip"
            );
            assert!(
                contrast(c.muted, drain_bg) >= 4.5,
                "{theme}: muted on drain strip"
            );
            for id in ["claude", "codex", "antigravity", "grok"] {
                let pc = provider_colors(id, c);
                let sel_bg = selected_card_bg(theme, pc.accent);
                for fg in [c.ink, c.muted, c.negative] {
                    assert!(
                        contrast(fg, sel_bg) >= 4.5,
                        "{theme} {id}: {fg:?} on selected_card_bg"
                    );
                }
            }
            for foreground in [c.ink, c.muted, c.accent, c.positive, c.warning, c.negative] {
                for background in [c.background, c.well, c.surface, c.raised] {
                    let (a, b) = (luminance(foreground), luminance(background));
                    assert!(
                        (a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5,
                        "{theme}: {foreground:?} on {background:?}"
                    );
                }
            }
            let hover_bg = primary_state_bg(c, button::Status::Hovered);
            let pressed_bg = primary_state_bg(c, button::Status::Pressed);
            assert!(
                contrast(c.on_accent, c.primary_bg) >= 4.5,
                "{theme}: on_accent on primary_bg"
            );
            assert!(
                contrast(c.on_accent, hover_bg) >= 4.5,
                "{theme}: on_accent on primary hover"
            );
            assert!(
                contrast(c.on_accent, pressed_bg) >= 4.5,
                "{theme}: on_accent on primary pressed"
            );
            assert_eq!(themed_colors(&super::theme(theme)).background, c.background);
            // Semantic chart/legend roles must remain visually distinct on every theme.
            let rgb_dist = |a: Color, b: Color| {
                ((a.r - b.r).powi(2) + (a.g - b.g).powi(2) + (a.b - b.b).powi(2)).sqrt()
            };
            assert!(
                rgb_dist(c.accent, c.positive) > 0.25,
                "{theme}: accent and positive must stay distinct"
            );
            assert!(
                rgb_dist(c.accent, c.muted) > 0.16,
                "{theme}: accent and muted must stay distinct"
            );
        }
    }
    #[test]
    fn shrinking_or_empty_collections_keep_pagination_in_bounds() {
        assert_eq!(page_range(0, 10, 0), 0..0);
        assert_eq!(page_range(99, 0, 0), 0..0);
        assert_eq!(page_range(99, 0, 5), 0..0);
        assert_eq!(page_range(3, 20, 5), 15..20);
        assert_eq!(page_range(3, 6, 5), 5..6);
        assert_eq!(compact("工作账户abcdef", 5), "工作账户…");
    }

    #[test]
    fn no_desktop_module_overrides_colors_ink_to_tint_tooltips() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/desktop");
        let mut offenders = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("read src/desktop") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|s| s.to_str()) != Some("rs") {
                continue;
            }
            if path.file_name().and_then(|s| s.to_str()) == Some("appearance.rs") {
                continue;
            }
            let src = std::fs::read_to_string(&path).expect("read desktop source");
            if src.contains("Colors {") && src.contains("ink:") {
                for (idx, line) in src.lines().enumerate() {
                    if line.contains("Colors {") {
                        offenders.push(format!("{}:{}", path.display(), idx + 1));
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "Do not mutate Colors.ink in desktop modules (use appearance::hint_colored to preserve >= 7.0:1 tooltip contrast): {offenders:?}"
        );
    }

    #[test]
    fn tooltip_surface_is_opaque_and_high_contrast_across_all_themes() {
        for theme in DesktopTheme::ALL {
            let base = colors(theme);
            for c in [
                base,
                provider_colors("claude", base),
                provider_colors("codex", base),
                provider_colors("antigravity", base),
                provider_colors("grok", base),
                provider_colors("openrouter", base),
            ] {
                let style = tooltip_surface(c, c.line);
                let Some(iced::Background::Color(bg)) = style.background else {
                    panic!("{theme}: tooltip surface must have a solid background color");
                };
                assert_eq!(bg.a, 1.0, "{theme}: tooltip background must be 100% opaque");
                let fg = style
                    .text_color
                    .expect("tooltip surface must set explicit text_color");
                assert!(
                    contrast(fg, bg) >= 7.0,
                    "{theme}: tooltip text contrast {:.2} below WCAG AAA (7.0)",
                    contrast(fg, bg)
                );
                assert!(
                    style.border.width >= 1.0,
                    "{theme}: tooltip must have a visible border"
                );
                assert!(
                    style.shadow.blur_radius >= 8.0 && style.shadow.color.a > 0.0,
                    "{theme}: tooltip must cast a separating elevation shadow"
                );
            }
        }
    }

    #[test]
    fn all_desktop_tooltips_use_styled_appearance_helpers() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/desktop");
        let mut offenders = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("read src/desktop") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|s| s.to_str()) != Some("rs") {
                continue;
            }
            if path.file_name().and_then(|s| s.to_str()) == Some("appearance.rs") {
                continue;
            }
            let src = std::fs::read_to_string(&path).expect("read desktop source");
            for (idx, line) in src.lines().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                let bytes = line.as_bytes();
                let mut pos = 0;
                while let Some(found) = line[pos..].find("tooltip(") {
                    let abs = pos + found;
                    let prev = abs.checked_sub(1).map(|i| bytes[i]);
                    let is_raw_call =
                        !matches!(prev, Some(b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_'));
                    if is_raw_call {
                        offenders.push(format!("{}:{}", path.display(), idx + 1));
                    }
                    pos = abs + "tooltip(".len();
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "Found raw unstyled tooltip(...) calls outside appearance.rs (use appearance::tip / appearance::tip_styled / appearance::hint): {offenders:?}"
        );
    }

    #[test]
    fn checkbox_and_hero_surfaces_meet_wcag_contrast_across_all_themes() {
        for choice in DesktopTheme::ALL {
            let c = colors(choice);
            let iced_theme = theme(choice);
            let unchecked =
                checkbox_style(&iced_theme, checkbox::Status::Active { is_checked: false });
            for bg in [c.background, c.well, c.surface, c.raised] {
                assert!(
                    contrast(unchecked.border.color, bg) >= 3.0,
                    "{choice}: unchecked checkbox border contrast {:.2} below WCAG 3.0:1 UI minimum on {bg:?}",
                    contrast(unchecked.border.color, bg)
                );
            }
            let checked =
                checkbox_style(&iced_theme, checkbox::Status::Active { is_checked: true });
            let iced::Background::Color(checked_bg) = checked.background else {
                panic!("{choice}: checked checkbox must use solid background");
            };
            assert!(
                contrast(checked.icon_color, checked_bg) >= 4.5,
                "{choice}: checked checkbox icon contrast {:.2} below WCAG AA 4.5:1",
                contrast(checked.icon_color, checked_bg)
            );
            let hero_bg = hero_card_bg(c, c.accent);
            assert!(
                contrast(c.ink, hero_bg) >= 4.5 && contrast(c.muted, hero_bg) >= 4.5,
                "{choice}: hero_card_bg must keep >= 4.5:1 ink and muted text contrast"
            );
        }
    }

    #[test]
    fn all_desktop_checkboxes_use_high_contrast_checkbox_style() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/desktop");
        let mut offenders = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("read src/desktop") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|s| s.to_str()) != Some("rs") {
                continue;
            }
            if path.file_name().and_then(|s| s.to_str()) == Some("appearance.rs") {
                continue;
            }
            let src = std::fs::read_to_string(&path).expect("read desktop source");
            let lines: Vec<&str> = src.lines().collect();
            for (idx, line) in lines.iter().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                if let Some(pos) = line.find("checkbox(") {
                    let prev = pos.checked_sub(1).map(|i| line.as_bytes()[i]);
                    let is_call = !matches!(
                        prev,
                        Some(b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b':')
                    );
                    if is_call {
                        let window_end = (idx + 14).min(lines.len());
                        let snippet = lines[idx..window_end].join("\n");
                        if !snippet.contains("checkbox_style") {
                            offenders.push(format!("{}:{}", path.display(), idx + 1));
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "Found unstyled checkbox(...) calls (missing .style(appearance::checkbox_style) for >= 3.0:1 unchecked contrast): {offenders:?}"
        );
    }
}
