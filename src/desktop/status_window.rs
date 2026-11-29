//! Cross-platform native Iced visual status panel (used by Windows & Ubuntu Linux tray icons,
//! and capturable via `--capture-view status-panel` on every platform).
use super::*;
use appearance::{
    Colors, compact, page_range, panel, primary, provider_colors, provider_name, secondary,
};
use iced::{
    Alignment, Element, Fill, Length,
    widget::{Space, button, column, container, image, row, scrollable, text},
};
use menu::{AccountCard, Action, Dashboard, Entry};

const PAGE_SIZE: usize = 8;

fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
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

fn gauge_bar<'a>(percent: Option<f64>, fresh: bool, c: Colors) -> Element<'a, Message> {
    if percent.is_some() {
        return accounts::capacity_bar(percent, fresh, 8., c);
    }
    // Unknown or uncapped capacity renders a dashed track, never a numeric 0% or 100% bar.
    let mut dashes = row![].spacing(4).height(8.).align_y(Alignment::Center);
    for _ in 0..8 {
        dashes = dashes.push(
            container(Space::new().height(2.))
                .width(Length::FillPortion(1))
                .height(2.)
                .style(move |_| container::Style {
                    background: Some(c.muted.into()),
                    ..Default::default()
                }),
        );
    }
    container(dashes)
        .padding([0, 4])
        .width(Fill)
        .height(8.)
        .center_y(8.)
        .style(move |_| container::Style {
            background: Some(c.raised.into()),
            border: iced::Border {
                width: 1.,
                color: c.line,
                radius: 4.into(),
            },
            ..Default::default()
        })
        .into()
}

fn account_card<'a>(card: &AccountCard, base: Colors) -> Element<'a, Message> {
    let c = provider_colors(&card.provider, base);
    let mut body = column![
        text(compact(&clean(&card.name), 44)).size(15),
        text(format!(
            "{} · {}{}",
            provider_name(&card.provider),
            card.owner,
            if card.active { " · ACTIVE" } else { "" }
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
                    "Uncapped"
                } else {
                    "No reported capacity"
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
                    text(status).size(9).color(c.muted),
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
        button(text(action_label).size(12))
            .padding([6, 10])
            .width(Fill)
            .style(secondary)
            .on_press(Message::TrayAction(Action::Account(card.key.clone()))),
    );
    panel(body, c).into()
}

impl App {
    pub(super) fn status_panel_view(&self) -> Element<'_, Message> {
        let model: Dashboard = self.menu_dashboard();
        let c = appearance::colors(model.theme);
        let range = page_range(self.tray_page, model.accounts.len(), PAGE_SIZE);
        let page = range.start / PAGE_SIZE;

        let header = row![
            image(self.wordmark.clone()).width(36).height(36),
            column![
                text("TROGDOR").size(20).font(iced::Font::MONOSPACE),
                text(compact(&clean(&model.heading), 40))
                    .size(11)
                    .color(c.accent),
            ]
            .spacing(1)
            .width(Fill),
            button("Refresh")
                .padding([8, 12])
                .style(secondary)
                .on_press(Message::TrayAction(Action::Refresh)),
            button("Close")
                .padding([8, 10])
                .style(secondary)
                .on_press(Message::CloseTrayPanel),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut list = column![].spacing(10);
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
                block =
                    block.push(
                        text(line)
                            .size(11)
                            .color(if bold { c.accent } else { c.muted }),
                    );
            }
            list = list.push(block);
        }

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

        let nav = row![
            button("Accounts")
                .padding([8, 10])
                .width(Length::FillPortion(1))
                .style(primary)
                .on_press(Message::TrayAction(Action::Accounts)),
            button("Routing")
                .padding([8, 10])
                .width(Length::FillPortion(1))
                .style(secondary)
                .on_press(Message::TrayAction(Action::Routing)),
            button("Handoffs")
                .padding([8, 10])
                .width(Length::FillPortion(1))
                .style(secondary)
                .on_press(Message::TrayAction(Action::Handoffs)),
            button("Settings")
                .padding([8, 10])
                .width(Length::FillPortion(1))
                .style(secondary)
                .on_press(Message::TrayAction(Action::Settings)),
        ]
        .spacing(6);

        container(
            column![
                container(header).id("tray-header"),
                text(compact(&clean(&model.summary), 64)).size(14),
                column![
                    text(clean(&model.next_label)).size(10).color(c.muted),
                    text(clean(&model.next)).size(11),
                ]
                .spacing(2),
                scrollable(list.padding(iced::Padding {
                    top: 0.,
                    right: 12.,
                    bottom: 0.,
                    left: 0.,
                }))
                .height(Fill)
                .width(Fill),
                container(pager).id("tray-pager"),
                container(nav).id("tray-nav"),
            ]
            .spacing(8),
        )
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
