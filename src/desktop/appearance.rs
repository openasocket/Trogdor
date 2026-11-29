use iced::{
    Color, Element, Fill, Theme,
    widget::{button, container, text, tooltip},
};
use trogdor::model::DesktopTheme;

#[derive(Debug, Clone, Copy)]
pub struct Colors {
    pub background: Color,
    pub surface: Color,
    pub raised: Color,
    pub ink: Color,
    pub muted: Color,
    pub line: Color,
    pub accent: Color,
    pub positive: Color,
    pub negative: Color,
}
const fn hex(n: u32) -> Color {
    Color::from_rgb8((n >> 16) as u8, (n >> 8) as u8, n as u8)
}
pub fn colors(choice: DesktopTheme) -> Colors {
    match choice {
        DesktopTheme::Graphite => Colors {
            background: hex(0x11151B),
            surface: hex(0x1B212A),
            raised: hex(0x272F3A),
            ink: hex(0xF1F4F8),
            muted: hex(0xA8B5C6),
            line: hex(0x394655),
            accent: hex(0xFFB078),
            positive: hex(0x87D5AE),
            negative: hex(0xFF9B9B),
        },
        DesktopTheme::Paper => Colors {
            background: hex(0xEEF1F5),
            surface: hex(0xFFFFFF),
            raised: hex(0xE3E9F0),
            ink: hex(0x17202D),
            muted: hex(0x536174),
            line: hex(0xA6B2C2),
            accent: hex(0xA43D12),
            positive: hex(0x216540),
            negative: hex(0xAE2735),
        },
        DesktopTheme::Midnight => Colors {
            background: hex(0x0D1424),
            surface: hex(0x152239),
            raised: hex(0x20334F),
            ink: hex(0xEFF4FF),
            muted: hex(0xAABBD7),
            line: hex(0x3E5576),
            accent: hex(0x9CBFFF),
            positive: hex(0x87D8B9),
            negative: hex(0xFFA4AD),
        },
    }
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
fn mix(a: Color, b: Color, amount: f32) -> Color {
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
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}
fn contrast(a: Color, b: Color) -> f32 {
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
    }
}

/// Selected session card background preserving >= 4.5:1 text/muted/negative contrast on all themes.
pub fn selected_card_bg(choice: DesktopTheme, accent: Color) -> Color {
    let c = colors(choice);
    match choice {
        DesktopTheme::Paper => mix(c.surface, accent, 0.06),
        DesktopTheme::Graphite | DesktopTheme::Midnight => mix(c.raised, accent, 0.14),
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
    c.surface = mix(c.surface, brand, 0.12);
    c.raised = mix(c.raised, brand, 0.12);
    let readable = |color| {
        (0..=100)
            .map(|i| mix(color, c.ink, i as f32 / 100.))
            .find(|fg| {
                [c.background, c.surface, c.raised]
                    .iter()
                    .all(|bg| contrast(*fg, *bg) >= 4.5)
            })
            .unwrap_or(c.ink)
    };
    c.accent = readable(brand);
    c.muted = readable(c.muted);
    c.line = mix(c.line, brand, 0.35);
    c
}
pub fn provider_button(c: Colors, status: button::Status) -> button::Style {
    button::Style {
        background: Some(
            if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                c.raised
            } else {
                c.surface
            }
            .into(),
        ),
        text_color: c.ink,
        border: iced::Border {
            radius: 8.into(),
            width: 1.,
            color: c.accent,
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
            warning: c.accent,
        },
    )
}
pub fn panel<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    c: Colors,
) -> iced::widget::Container<'a, M> {
    container(content)
        .padding(16)
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(c.surface.into()),
            text_color: Some(c.ink),
            border: iced::Border {
                radius: 10.into(),
                width: 1.,
                color: c.line,
            },
            ..Default::default()
        })
}
fn themed_colors(theme: &Theme) -> Colors {
    let background = theme.palette().background;
    colors(if background == colors(DesktopTheme::Paper).background {
        DesktopTheme::Paper
    } else if background == colors(DesktopTheme::Midnight).background {
        DesktopTheme::Midnight
    } else {
        DesktopTheme::Graphite
    })
}
pub fn secondary(theme: &Theme, status: button::Status) -> button::Style {
    let c = themed_colors(theme);
    let disabled = matches!(status, button::Status::Disabled);
    button::Style {
        background: Some(if disabled { c.surface } else { c.raised }.into()),
        text_color: if disabled { c.muted } else { c.ink },
        border: iced::Border {
            radius: 6.into(),
            width: 1.,
            color: if matches!(status, button::Status::Hovered) {
                c.accent
            } else {
                c.line
            },
        },
        ..Default::default()
    }
}
pub fn primary(theme: &Theme, status: button::Status) -> button::Style {
    if matches!(status, button::Status::Disabled) {
        secondary(theme, status)
    } else {
        let mut style = button::primary(theme, status);
        style.border.radius = 6.into();
        style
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
pub fn hint<'a, M: 'a>(
    label: impl Into<String>,
    full: impl Into<String>,
    c: Colors,
) -> Element<'a, M> {
    let clean_label = sanitize_display(&label.into(), 256);
    let clean_full = sanitize_display(&full.into(), 512);
    tooltip(
        text(clean_label).size(13).color(c.ink),
        container(text(clean_full).size(13))
            .padding(10)
            .max_width(650)
            .style(move |_| container::Style {
                background: Some(c.raised.into()),
                text_color: Some(c.ink),
                border: iced::Border {
                    radius: 6.into(),
                    width: 1.,
                    color: c.line,
                },
                ..Default::default()
            }),
        tooltip::Position::FollowCursor,
    )
    .into()
}
pub fn page_range(page: usize, len: usize, size: usize) -> std::ops::Range<usize> {
    let page = page.min(len.saturating_sub(1) / size);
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
                    for bg in [c.background, c.surface, c.raised] {
                        assert!(contrast(fg, bg) >= 4.5, "{theme} {id}: {fg:?} on {bg:?}");
                    }
                }
                assert_eq!(c.positive, colors(theme).positive);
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
            for foreground in [c.ink, c.muted, c.accent, c.positive, c.negative] {
                for background in [c.background, c.surface, c.raised] {
                    let (a, b) = (luminance(foreground), luminance(background));
                    assert!(
                        (a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5,
                        "{theme}: {foreground:?} on {background:?}"
                    );
                }
            }
        }
    }
    #[test]
    fn shrinking_or_empty_collections_keep_pagination_in_bounds() {
        assert_eq!(page_range(99, 0, 5), 0..0);
        assert_eq!(page_range(3, 20, 5), 15..20);
        assert_eq!(page_range(3, 6, 5), 5..6);
        assert_eq!(compact("工作账户abcdef", 5), "工作账户…");
    }
}
