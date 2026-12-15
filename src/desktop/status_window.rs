//! Cross-platform native Iced visual status panel (used by Windows & Ubuntu Linux tray icons,
//! and capturable via `--capture-view status-panel` on every platform).
use super::*;
use appearance::{Colors, compact, page_range, panel, provider_colors, provider_name, secondary};
use iced::{
    Alignment, Border, Color, Element, Fill, Font, Length,
    widget::{Space, button, column, container, image, row, scrollable, text},
};
use menu::{
    AccountCard, Action, Dashboard, Entry, MaestroMenuCard, MaestroSummary, ResetCard,
    ResetsSummary,
};
use projections::BurnBreakdown;
use trogdor::model::StatusBarView;

const PAGE_SIZE: usize = 8;

fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            (!c.is_control() || *c == '\n')
                && !matches!(
                    *c,
                    '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
                )
        })
        .take(1024)
        .collect()
}

fn mini_bars<'a>(values: &[f64], known: bool, height: f32, c: Colors) -> Element<'a, Message> {
    if !known || values.is_empty() {
        return container(text("No history to plot yet").size(10).color(c.muted))
            .center_x(Fill)
            .center_y(height)
            .height(height)
            .style(move |_| container::Style {
                background: Some(c.raised.into()),
                border: iced::Border {
                    width: 1.,
                    color: c.line,
                    radius: 4.into(),
                },
                ..Default::default()
            })
            .into();
    }
    let clean_values: Vec<f64> = values
        .iter()
        .rev()
        .take(60)
        .copied()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|n| if n.is_finite() && n >= 0. { n } else { 0. })
        .collect();
    let max = clean_values
        .iter()
        .copied()
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let mut chart = row![]
        .spacing(if clean_values.len() > 12 { 1 } else { 4 })
        .height(height);
    for value in clean_values {
        let h = if value <= 0.0 {
            1.0
        } else {
            (height * (value / max) as f32).max(2.0)
        };
        let bar = container(Space::new().height(h))
            .width(Fill)
            .height(h)
            .style(move |_| container::Style {
                background: Some(if value > 0.0 { c.accent } else { c.line }.into()),
                ..Default::default()
            });
        chart = chart.push(
            column![Space::new().height(Fill), bar]
                .width(Length::FillPortion(1))
                .height(height),
        );
    }
    chart.into()
}

fn section_lines(entry: &Entry, indent: usize, lines: &mut Vec<(String, bool)>) {
    lines.push((
        format!("{}{}", "  ".repeat(indent.min(2)), clean(&entry.title)),
        !entry.children.is_empty(),
    ));
    for child in &entry.children {
        section_lines(child, indent + 1, lines);
    }
}

fn dot<'a>(color: Color, size: f32) -> Element<'a, Message> {
    container(Space::new().width(size).height(size))
        .width(size)
        .height(size)
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: (size * 0.45).into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn aggregate_burn_card<'a>(burn: &BurnBreakdown, c: Colors) -> Element<'a, Message> {
    let provider_segments: Vec<(Color, f32)> = burn
        .providers
        .iter()
        .map(|p| (provider_colors(&p.provider, c).accent, p.share as f32))
        .collect();

    let mut body = column![
        row![
            text("AGGREGATE TOKEN BURN").size(10).color(c.muted),
            Space::new().width(Fill),
            text(clean(&burn.status_pill)).size(10).color(
                if burn.mode == projections::BurnAttributionMode::LivePace {
                    c.accent
                } else {
                    c.muted
                },
            ),
        ]
        .align_y(Alignment::Center),
        text(compact(&clean(&burn.headline), 42))
            .size(18)
            .font(Font::MONOSPACE),
        text(clean(&burn.provider_heading)).size(10).color(c.muted),
        charts::stacked_bar(&provider_segments, 10., c),
    ]
    .spacing(5);

    if !burn.providers.is_empty() {
        let mut legend = row![].spacing(10).align_y(Alignment::Center);
        for p in burn.providers.iter().take(4) {
            let pc = provider_colors(&p.provider, c).accent;
            legend = legend.push(
                row![
                    dot(pc, 7.),
                    text(format!(
                        "{} {:.0}%",
                        compact(&clean(&p.label), 14),
                        p.share * 100.0
                    ))
                    .size(10)
                    .font(Font::MONOSPACE),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
        }
        if burn.providers.len() > 4 {
            legend = legend.push(
                text(format!("+{}", burn.providers.len() - 4))
                    .size(10)
                    .color(c.muted),
            );
        }
        body = body.push(legend);
    }

    body = body.push(text(clean(&burn.account_heading)).size(10).color(c.muted));

    if burn.accounts.is_empty() {
        body = body.push(
            text("No token burn recorded across monitored accounts yet.")
                .size(11)
                .color(c.muted),
        );
    } else {
        for item in burn.accounts.iter().take(6) {
            let pc = provider_colors(&item.provider, c).accent;
            let row_content = row![
                dot(if item.live { pc } else { c.muted }, 7.),
                text(compact(&clean(&item.label), 16)).size(11).width(114),
                charts::rank_bar(item.bar_ratio as f32, pc, true, 6., c),
                text(format!(
                    "{} · {:.0}%",
                    clean(&item.rate_label),
                    item.share * 100.0
                ))
                .size(10)
                .font(Font::MONOSPACE)
                .color(if item.live { c.ink } else { c.muted })
                .width(96)
                .align_x(Alignment::End),
            ]
            .spacing(6)
            .align_y(Alignment::Center);

            if let Some(key) = &item.key {
                body = body.push(
                    button(row_content)
                        .padding([2, 4])
                        .width(Fill)
                        .style(button::text)
                        .on_press(Message::TrayAction(Action::Account(key.clone()))),
                );
            } else {
                body = body.push(container(row_content).padding([2, 4]).width(Fill));
            }
        }
    }

    panel(body, c).into()
}

fn gauge_bar<'a>(percent: Option<f64>, fresh: bool, c: Colors) -> Element<'a, Message> {
    if percent.is_some() {
        return accounts::capacity_bar(percent, fresh, 8., c);
    }
    charts::dashed_track(8., c)
}

pub(super) fn remaining_bar_spec(
    used_pct: Option<f64>,
    fresh: bool,
    c: Colors,
) -> Option<(f32, iced::Color)> {
    let used = used_pct.filter(|n| n.is_finite() && (0.0..=100.0).contains(n))?;
    let rem_pct = (100.0 - used).clamp(0.0, 100.0) as f32;
    let fill = if fresh {
        appearance::semantic_quota_color(used as f32, c.accent, c)
    } else {
        c.muted
    };
    Some((rem_pct, fill))
}

fn remaining_bar<'a>(used_pct: Option<f64>, fresh: bool, c: Colors) -> Element<'a, Message> {
    match remaining_bar_spec(used_pct, fresh, c) {
        Some((rem_pct, fill)) => iced::widget::progress_bar(0.0..=100.0, rem_pct)
            .girth(8.0)
            .style(move |_| iced::widget::progress_bar::Style {
                background: c.well.into(),
                bar: fill.into(),
                border: iced::Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
            })
            .into(),
        None => charts::dashed_track(8., c),
    }
}

fn account_card<'a>(card: &AccountCard, base: Colors) -> Element<'a, Message> {
    let c = provider_colors(&card.provider, base);
    let badge = if card.burning {
        format!(" · BURNING {}", clean(&card.live_rate))
    } else if card.active {
        " · ACTIVE".into()
    } else {
        String::new()
    };
    let mut body = column![
        text(compact(&clean(&card.name), 44)).size(15),
        text(format!(
            "{} · {}{}",
            compact(&clean(provider_name(&card.provider)), 20),
            card.owner,
            badge
        ))
        .size(11)
        .color(c.accent),
        text(compact(&clean(&card.headline), 52)).size(17),
        text(compact(&clean(&card.detail), 62))
            .size(11)
            .color(c.muted),
        mini_bars(&card.history, card.history_known, 26., c),
        text(compact(&clean(&card.history_label), 60))
            .size(10)
            .color(c.muted),
    ]
    .spacing(4);

    let gauges: Vec<_> = card.gauges.iter().take(4).collect();
    for chunk in gauges.chunks(2) {
        let mut line = row![].spacing(10);
        for g in chunk {
            let pct = g
                .percent
                .filter(|p| p.is_finite() && (0.0..=100.0).contains(p));
            let status = if pct.is_none() {
                if g.value == "No key cap" {
                    if g.fresh {
                        "Uncapped"
                    } else {
                        "Last known · uncapped"
                    }
                } else {
                    "No reported capacity"
                }
            } else if card.provider == "openrouter" {
                if g.fresh {
                    "Spent share · current"
                } else {
                    "Spent share · last known"
                }
            } else if g.fresh {
                "Current"
            } else {
                "Last known · refresh needed"
            };
            line = line.push(
                column![
                    text(compact(&clean(&g.label), 30)).size(10).color(c.muted),
                    text(compact(&clean(&g.value), 24))
                        .size(12)
                        .color(if g.fresh { c.ink } else { c.muted }),
                    gauge_bar(pct, g.fresh, c),
                    text(status).size(10).color(c.muted),
                ]
                .spacing(2)
                .width(Length::FillPortion(1)),
            );
        }
        if chunk.len() == 1 {
            line = line.push(Space::new().width(Length::FillPortion(1)));
        }
        body = body.push(line);
    }

    let action_label = if card.gauges.len() > 4 {
        format!("Open account · {} more limits", card.gauges.len() - 4)
    } else {
        "Open account details".into()
    };
    body = body.push(
        button(
            text(action_label)
                .size(12)
                .width(Fill)
                .align_x(Alignment::Center),
        )
        .padding([6, 10])
        .width(Fill)
        .style(secondary)
        .on_press(Message::TrayAction(Action::Account(card.key.clone()))),
    );
    panel(body, c).into()
}

fn resets_panel_body<'a>(r: &ResetsSummary, c: Colors) -> Element<'a, Message> {
    let kpis = panel(
        column![
            row![
                text("RESET TRACKER & PREDICTOR")
                    .size(10)
                    .font(appearance::font_semibold())
                    .color(c.muted)
                    .width(Fill),
                button(text("Open Resets →").size(11))
                    .padding([4, 8])
                    .style(secondary)
                    .on_press(Message::TrayAction(Action::Resets)),
            ]
            .align_y(Alignment::Center),
            row![
                column![
                    text(r.imminent_count.to_string())
                        .size(16)
                        .font(appearance::font_mono_bold())
                        .color(if r.imminent_count > 0 {
                            c.warning
                        } else {
                            c.ink
                        }),
                    text("Imminent <=12h").size(10).color(c.muted),
                ]
                .width(Length::FillPortion(1)),
                column![
                    text(r.banked_credits.to_string())
                        .size(16)
                        .font(appearance::font_mono_bold())
                        .color(if r.banked_credits > 0 {
                            c.positive
                        } else {
                            c.ink
                        }),
                    text("Banked credits").size(10).color(c.muted),
                ]
                .width(Length::FillPortion(1)),
                column![
                    text(r.harvest_candidates.to_string())
                        .size(16)
                        .font(appearance::font_mono_bold())
                        .color(if r.harvest_candidates > 0 {
                            c.accent
                        } else {
                            c.ink
                        }),
                    text("Harvest ready").size(10).color(c.muted),
                ]
                .width(Length::FillPortion(1)),
            ]
            .spacing(8),
        ]
        .spacing(6),
        c,
    );

    let mut body = column![kpis].spacing(8);

    if !r.global_waves.is_empty() {
        let mut waves = column![
            text("GLOBAL PROVIDER RESET WAVES (24H / 48H)")
                .size(10)
                .font(appearance::font_semibold())
                .color(c.muted),
        ]
        .spacing(6);
        for w in &r.global_waves {
            let pc = provider_colors(&w.provider, c).accent;
            waves = waves.push(
                column![
                    row![
                        dot(pc, 7.),
                        text(format!(
                            "{} · {}",
                            compact(&clean(&w.name), 14),
                            compact(&clean(&w.trend), 14)
                        ))
                        .size(11)
                        .width(156),
                        charts::rank_bar(
                            (w.prob_48h / 100.0).clamp(0.0, 1.0) as f32,
                            pc,
                            true,
                            6.,
                            c
                        ),
                        text(format!("{:.0}% / {:.0}%", w.prob_24h, w.prob_48h))
                            .size(10)
                            .font(Font::MONOSPACE)
                            .width(74)
                            .align_x(Alignment::End),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    text(compact(&clean(&w.next_window), 54))
                        .size(10)
                        .color(c.muted),
                ]
                .spacing(2),
            );
        }
        body = body.push(panel(waves, c));
    }

    if r.personal.is_empty() {
        body = body.push(panel(
            text("No connected accounts with quota reset windows yet.")
                .size(12)
                .color(c.muted),
            c,
        ));
    } else {
        for item in &r.personal {
            body = body.push(reset_item_card(item, c));
        }
    }
    body.into()
}

fn reset_item_card<'a>(item: &ResetCard, base: Colors) -> Element<'a, Message> {
    let c = provider_colors(&item.provider, base);
    let mut meta = vec![provider_name(&item.provider).to_string()];
    if item.is_active_default {
        meta.push("Active default".into());
    }
    if let Some(h) = &item.harvest_tag {
        meta.push(clean(h));
    }
    if item.banked_credits > 0 {
        meta.push(format!("{} banked", item.banked_credits));
    }
    panel(
        column![
            row![
                text(compact(&clean(&item.label), 28))
                    .size(13)
                    .font(appearance::font_semibold())
                    .width(Fill),
                text(compact(&clean(&item.countdown), 18))
                    .size(11)
                    .font(appearance::font_mono_bold())
                    .color(c.accent),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text(meta.join(" · ")).size(10).color(c.muted),
            remaining_bar(item.primary_used_pct, item.fresh, c),
            row![
                text(compact(&clean(&item.reset_detail), 44))
                    .size(10)
                    .color(c.muted)
                    .width(Fill),
                button(text("Inspect").size(10))
                    .padding([3, 8])
                    .style(secondary)
                    .on_press(Message::TrayAction(Action::Account(item.key.clone()))),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(4),
        c,
    )
    .into()
}

fn maestro_panel_body<'a>(m: &MaestroSummary, c: Colors) -> Element<'a, Message> {
    let header_card = panel(
        column![
            row![
                text(format!(
                    "MAESTRO FLEET · {} · Auto {}",
                    clean(&m.connection_label),
                    if m.auto_switch { "On" } else { "Off" }
                ))
                .size(10)
                .font(appearance::font_semibold())
                .color(if m.connected { c.positive } else { c.warning })
                .width(Fill),
                button(text("Open Maestro →").size(11))
                    .padding([4, 8])
                    .style(secondary)
                    .on_press(Message::TrayAction(Action::Maestro)),
            ]
            .align_y(Alignment::Center),
            row![
                column![
                    text(m.total_configured.to_string())
                        .size(15)
                        .font(appearance::font_mono_bold()),
                    text("Configured").size(10).color(c.muted),
                ]
                .width(Length::FillPortion(1)),
                column![
                    text(m.running_count.to_string())
                        .size(15)
                        .font(appearance::font_mono_bold())
                        .color(if m.running_count > 0 {
                            c.positive
                        } else {
                            c.ink
                        }),
                    text("Running").size(10).color(c.muted),
                ]
                .width(Length::FillPortion(1)),
                column![
                    text(m.near_limit_count.to_string())
                        .size(15)
                        .font(appearance::font_mono_bold())
                        .color(if m.near_limit_count > 0 {
                            c.warning
                        } else {
                            c.ink
                        }),
                    text("Near limit").size(10).color(c.muted),
                ]
                .width(Length::FillPortion(1)),
                column![
                    text(format!("{} / {}", m.queued_switches, m.completed_switches))
                        .size(15)
                        .font(appearance::font_mono_bold())
                        .color(if m.queued_switches > 0 {
                            c.accent
                        } else {
                            c.ink
                        }),
                    text("Queued/Done").size(10).color(c.muted),
                ]
                .width(Length::FillPortion(1)),
            ]
            .spacing(6),
        ]
        .spacing(6),
        c,
    );

    let mut body = column![header_card].spacing(8);
    if m.agents.is_empty() {
        body = body.push(panel(
            text("No Maestro agents discovered yet. Open Maestro to connect shims or refresh.")
                .size(12)
                .color(c.muted),
            c,
        ));
    } else {
        for agent in &m.agents {
            body = body.push(maestro_agent_card(agent, c));
        }
    }
    body.into()
}

fn maestro_agent_card<'a>(agent: &MaestroMenuCard, base: Colors) -> Element<'a, Message> {
    let c = provider_colors(&agent.provider, base);
    let status_col = if agent.queued_summary.is_some() {
        base.warning
    } else if agent.running {
        base.positive
    } else {
        c.muted
    };
    let name_line = match &agent.group {
        Some(g) => format!(
            "{} · {}",
            compact(&clean(&agent.name), 22),
            compact(&clean(g), 14)
        ),
        None => compact(&clean(&agent.name), 32),
    };
    let mut col = column![
        row![
            text(name_line)
                .size(13)
                .font(appearance::font_semibold())
                .width(Fill),
            text(compact(&clean(&agent.status_label), 16))
                .size(10)
                .font(appearance::font_semibold())
                .color(status_col),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        text(format!(
            "{} → {}{}",
            compact(provider_name(&agent.provider), 14),
            compact(&clean(&agent.bound_account), 24),
            if agent.shared_login {
                " · Shared login"
            } else {
                ""
            }
        ))
        .size(11)
        .color(c.accent),
        row![
            container(remaining_bar(agent.quota_pct, agent.quota_fresh, c)).width(Fill),
            text(compact(&clean(&agent.quota_label), 22))
                .size(10)
                .font(Font::MONOSPACE)
                .color(if agent.quota_fresh { c.ink } else { c.muted }),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        text(compact(&clean(&agent.turns_summary), 54))
            .size(10)
            .color(c.muted),
    ]
    .spacing(4);
    if let Some(q) = &agent.queued_summary {
        col = col.push(
            text(compact(&clean(q), 54))
                .size(10)
                .font(appearance::font_semibold())
                .color(base.warning),
        );
    }
    panel(col, c).into()
}

fn compact_account_card<'a>(card: &AccountCard, base: Colors) -> Element<'a, Message> {
    let c = provider_colors(&card.provider, base);
    let role_lbl = if card.burning {
        format!("BURNING {}", clean(&card.live_rate))
    } else if card.active {
        "ACTIVE".into()
    } else {
        "STANDBY".into()
    };
    let role_col = if card.burning || card.active {
        base.positive
    } else {
        c.muted
    };
    panel(
        column![
            row![
                text(compact(&clean(&card.name), 28))
                    .size(13)
                    .font(appearance::font_semibold())
                    .width(Fill),
                text(role_lbl)
                    .size(10)
                    .font(appearance::font_semibold())
                    .color(role_col),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text(format!(
                "{} · {}{}",
                compact(provider_name(&card.provider), 16),
                card.owner,
                if card.shared_login {
                    " · Shared login"
                } else {
                    ""
                }
            ))
            .size(10)
            .color(if card.shared_login {
                base.warning
            } else {
                c.accent
            }),
            text(compact(&clean(&card.quota_summary), 44))
                .size(12)
                .font(appearance::font_mono_bold())
                .color(if card.quota_fresh { c.ink } else { c.muted }),
            remaining_bar(card.primary_used_pct, card.quota_fresh, c),
            row![
                text(compact(&clean(&card.reset_summary), 40))
                    .size(10)
                    .color(c.muted)
                    .width(Fill),
                button(text("Details").size(10))
                    .padding([3, 8])
                    .style(secondary)
                    .on_press(Message::TrayAction(Action::Account(card.key.clone()))),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(4),
        c,
    )
    .into()
}

impl App {
    pub(super) fn status_panel_view(&self) -> Element<'_, Message> {
        let model: Dashboard = self.menu_dashboard();
        let c = appearance::colors(model.theme);
        let active_view = self.tray_view;
        let range = page_range(self.tray_page, model.accounts.len(), PAGE_SIZE);
        let page = range.start / PAGE_SIZE;

        let header = row![
            image(self.wordmark.clone()).width(34).height(34),
            column![
                row![
                    text("TROGDOR").size(18).font(appearance::font_mono_bold()),
                    text("·").size(12).color(c.muted),
                    text(icon::TAGLINE).size(11).color(c.accent),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                text(compact(&clean(&model.heading), 44))
                    .size(11)
                    .color(c.muted),
            ]
            .spacing(2)
            .width(Fill),
            button("Refresh")
                .padding([7, 11])
                .style(secondary)
                .on_press(Message::TrayAction(Action::Refresh)),
            button("Close")
                .padding([7, 10])
                .style(secondary)
                .on_press(Message::CloseTrayPanel),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut tabs_row = row![].spacing(4).width(Fill);
        for v in StatusBarView::ALL {
            let is_selected = active_view == v;
            let is_default = model.default_view == v;
            let lbl = if is_default {
                format!("{} ★", v.short_label())
            } else {
                v.short_label().to_string()
            };
            tabs_row = tabs_row.push(
                button(
                    text(lbl)
                        .size(11)
                        .font(if is_selected {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        })
                        .width(Fill)
                        .align_x(Alignment::Center),
                )
                .padding([5, 6])
                .width(Length::FillPortion(1))
                .style(appearance::segment_button(is_selected))
                .on_press(Message::TrayView(v)),
            );
        }
        let is_current_default = active_view == model.default_view;
        let switcher_bar = row![
            appearance::segmented_track(tabs_row, c).width(Fill),
            button(
                text(if is_current_default {
                    "Default ★"
                } else {
                    "Set default"
                })
                .size(11)
                .font(appearance::font_semibold())
            )
            .padding([6, 9])
            .style(secondary)
            .on_press_maybe((!is_current_default).then_some(Message::TrayAction(
                Action::SetStatusBarDefault(active_view)
            ))),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let mut list = column![].spacing(10);
        match active_view {
            StatusBarView::TokenBurn => {
                if page == 0 && !model.accounts.is_empty() {
                    list = list.push(aggregate_burn_card(&model.burn_breakdown, c));
                }
                for card in &model.accounts[range.clone()] {
                    list = list.push(account_card(card, c));
                }
                if model.accounts.is_empty() {
                    list = list.push(panel(
                        text("No monitored accounts yet. Open Accounts to connect one.")
                            .size(13)
                            .color(c.muted),
                        c,
                    ));
                }
                for section in &model.sections {
                    let mut lines = vec![];
                    section_lines(section, 0, &mut lines);
                    let mut block = column![].spacing(3);
                    for (line, bold) in lines {
                        block = block.push(text(line).size(11).color(if bold {
                            c.accent
                        } else {
                            c.muted
                        }));
                    }
                    list = list.push(block);
                }
            }
            StatusBarView::Resets => {
                list = list.push(resets_panel_body(&model.resets, c));
            }
            StatusBarView::Maestro => {
                list = list.push(maestro_panel_body(&model.maestro, c));
            }
            StatusBarView::Accounts => {
                for card in &model.accounts[range.clone()] {
                    list = list.push(compact_account_card(card, c));
                }
                if model.accounts.is_empty() {
                    list = list.push(panel(
                        text("No monitored accounts yet. Open Accounts to connect one.")
                            .size(13)
                            .color(c.muted),
                        c,
                    ));
                }
            }
        }

        let show_pager = matches!(
            active_view,
            StatusBarView::TokenBurn | StatusBarView::Accounts
        );
        let total = model.accounts.len();
        let showing = format!(
            "Accounts {}–{} of {}",
            if range.is_empty() { 0 } else { range.start + 1 },
            range.end,
            total
        );
        let pager = row![
            button("Previous")
                .padding([7, 10])
                .style(secondary)
                .on_press_maybe((page > 0).then(|| Message::TrayPage(page - 1))),
            Space::new().width(Fill),
            text(showing).size(11).color(c.muted),
            Space::new().width(Fill),
            button("Next")
                .padding([7, 10])
                .style(secondary)
                .on_press_maybe((range.end < total).then(|| Message::TrayPage(page + 1))),
        ]
        .align_y(Alignment::Center);

        let nav = appearance::segmented_track(
            row![
                button(
                    text("Accounts")
                        .size(11)
                        .font(appearance::font_semibold())
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([7, 6])
                .width(Length::FillPortion(1))
                .style(appearance::nav_button(true))
                .on_press(Message::TrayAction(Action::Accounts)),
                button(
                    text("Resets")
                        .size(11)
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([7, 6])
                .width(Length::FillPortion(1))
                .style(appearance::nav_button(false))
                .on_press(Message::TrayAction(Action::Resets)),
                button(
                    text("Maestro")
                        .size(11)
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([7, 6])
                .width(Length::FillPortion(1))
                .style(appearance::nav_button(false))
                .on_press(Message::TrayAction(Action::Maestro)),
                button(
                    text("Policies")
                        .size(11)
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([7, 6])
                .width(Length::FillPortion(1))
                .style(appearance::nav_button(false))
                .on_press(Message::TrayAction(Action::Routing)),
                button(
                    text("Settings")
                        .size(11)
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([7, 6])
                .width(Length::FillPortion(1))
                .style(appearance::nav_button(false))
                .on_press(Message::TrayAction(Action::Settings)),
            ]
            .spacing(4),
            c,
        )
        .width(Fill);

        let mut root_col = column![
            container(header).id("tray-header"),
            text(compact(&clean(&model.summary), 64)).size(13),
            container(switcher_bar).id("tray-switcher"),
        ]
        .spacing(8);

        if active_view == StatusBarView::TokenBurn {
            root_col = root_col.push(
                column![
                    text(clean(&model.next_label)).size(10).color(c.muted),
                    text(clean(&model.next)).size(11),
                ]
                .spacing(2),
            );
        }

        root_col = root_col.push(
            scrollable(list.padding(iced::Padding {
                top: 0.,
                right: 12.,
                bottom: 0.,
                left: 0.,
            }))
            .height(Fill)
            .width(Fill),
        );
        if show_pager {
            root_col = root_col.push(container(pager).id("tray-pager"));
        }
        root_col = root_col.push(container(nav).id("tray-nav"));

        container(root_col)
            .padding(14)
            .width(Fill)
            .height(Fill)
            .style(move |_| container::Style {
                background: Some(c.background.into()),
                text_color: Some(c.ink),
                ..Default::default()
            })
            .id("viewport")
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_bar_spec_keeps_healthy_accounts_accent_and_exhausted_accounts_red() {
        for theme in trogdor::model::DesktopTheme::ALL {
            let c = appearance::provider_colors("claude", appearance::colors(theme));
            // 0% used (100% remaining) -> full bar in healthy provider accent, NEVER red!
            let (rem_zero, col_zero) = remaining_bar_spec(Some(0.0), true, c).expect("0% used");
            assert_eq!(rem_zero, 100.0);
            assert_eq!(col_zero, c.accent);
            assert_ne!(col_zero, c.negative);

            // 75% used (25% remaining) -> 25% bar in warning amber.
            let (rem_warn, col_warn) = remaining_bar_spec(Some(75.0), true, c).expect("75% used");
            assert_eq!(rem_warn, 25.0);
            assert_eq!(col_warn, c.warning);

            // 95% used (5% remaining) -> 5% bar in danger red.
            let (rem_crit, col_crit) = remaining_bar_spec(Some(95.0), true, c).expect("95% used");
            assert_eq!(rem_crit, 5.0);
            assert_eq!(col_crit, c.negative);

            // Stale 95% used -> muted bar regardless of percentage.
            let (rem_stale, col_stale) =
                remaining_bar_spec(Some(95.0), false, c).expect("stale 95% used");
            assert_eq!(rem_stale, 5.0);
            assert_eq!(col_stale, c.muted);

            // Hostile / unreported inputs -> None (renders dashed neutral track).
            assert!(remaining_bar_spec(None, true, c).is_none());
            assert!(remaining_bar_spec(Some(f64::NAN), true, c).is_none());
            assert!(remaining_bar_spec(Some(-5.0), true, c).is_none());
            assert!(remaining_bar_spec(Some(105.0), true, c).is_none());
        }
    }
}
