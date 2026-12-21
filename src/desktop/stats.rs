//! Stats & Records page: all-time observed & persisted token burn peaks (per minute, hour,
//! day, 7-day week, 30-day month), 16-week thermal Burninator activity heatmap, 12-month burn
//! trajectory, GPU provider share donut, 11-trophy Celebrations Hall of Fame, and live
//! celebration event timeline with fleet/Maestro context snapshots.

use super::*;
use appearance::{
    Colors, compact, font_mono_bold, font_semibold, hero_card, kicker, pill, primary,
    provider_colors, provider_name, rail_row, secondary, status_dot, status_pill, sub_card,
    well_box,
};
use iced::{
    Alignment, Border, Color, Element, Fill, Font, Length,
    widget::{Space, button, column, container, row, scrollable, shader, stack, text, tooltip},
};
use trogdor::model::{CelebrationEventRecord, CelebrationStat, MilestoneRecords, PeakRecord};

pub const BURNINATION_SLUG: &str = "burnination";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatsTab {
    #[default]
    Overview,
    Celebrations,
    History,
}

#[derive(Debug, Clone, Copy)]
struct CelebrationCatalogEntry {
    slug: &'static str,
    title: &'static str,
    trigger_hint: &'static str,
    tier_label: &'static str,
    kind: Option<celebrations::CelebrationKind>,
}

fn celebration_catalog() -> Vec<CelebrationCatalogEntry> {
    let mut items = vec![CelebrationCatalogEntry {
        slug: BURNINATION_SLUG,
        title: "1M+ Burnination Splash",
        trigger_hint: "Live burn surges past 1M tokens/min",
        tier_label: "Signature",
        kind: None,
    }];
    for kind in celebrations::CelebrationKind::ALL {
        items.push(CelebrationCatalogEntry {
            slug: kind.slug(),
            title: kind.title(),
            trigger_hint: kind.trigger_hint(),
            tier_label: if kind.is_spectacle() {
                "Spectacle"
            } else {
                "Flourish"
            },
            kind: Some(kind),
        });
    }
    items
}

fn format_timestamp_full(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return "Not recorded".into();
    }
    chrono::DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%b %-d, %Y · %-I:%M %p")
                .to_string()
        })
        .unwrap_or_else(|| "Unknown".into())
}

fn format_timestamp_short(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return "—".into();
    }
    chrono::DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%b %-d · %-I:%M %p")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}

fn format_date_only(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return "—".into();
    }
    chrono::DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%b %-d, %Y")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}

fn format_usd(usd: f64) -> String {
    let v = if usd.is_finite() && usd > 0.0 {
        usd
    } else {
        0.0
    };
    if v >= 1_000_000.0 {
        format!("${:.2}M", v / 1_000_000.0)
    } else if v >= 1_000.0 {
        format!("${:.1}k", v / 1_000.0)
    } else {
        format!("${:.2}", v)
    }
}

fn format_tokens_compact(n: u64) -> String {
    if n >= 1_000_000_000_000 {
        format!("{:.2}T", n as f64 / 1e12)
    } else if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

fn format_rate_compact(v: f64) -> String {
    let v = if v.is_finite() && v > 0.0 { v } else { 0.0 };
    if v >= 1_000_000_000.0 {
        format!("{:.2}B", v / 1e9)
    } else if v >= 1_000_000.0 {
        format!("{:.2}M", v / 1e6)
    } else if v >= 1_000.0 {
        format!("{:.1}K", v / 1e3)
    } else {
        format!("{:.0}", v)
    }
}

/// Deterministic, explicitly isolated demo stats used ONLY in `--demo` mode so previewing
/// the Stats page renders realistic peaks, heatmap variance, and celebration trophies without
/// ever touching live user preferences.
pub(super) fn demo_stats_records(now: i64) -> MilestoneRecords {
    let day = 86_400_000_i64;
    let mut rec = MilestoneRecords {
        best_tpm: 1_684_000.0,
        highest_token_tier: 1_000_000_000,
        highest_streak_tier: 30,
        dragon_breath_hearth: false,
        peak_minute: PeakRecord {
            tokens: 1_684_000,
            recorded_at_ms: now - 2 * day - 7_200_000,
            active_accounts: 5,
            active_providers: 3,
            maestro_agents_running: 4,
            maestro_agents_total: 8,
        },
        peak_hour: PeakRecord {
            tokens: 46_200_000,
            recorded_at_ms: now - 2 * day - 5_400_000,
            active_accounts: 5,
            active_providers: 3,
            maestro_agents_running: 4,
            maestro_agents_total: 8,
        },
        peak_day: PeakRecord {
            tokens: 284_500_000,
            recorded_at_ms: now - 5 * day,
            active_accounts: 5,
            active_providers: 3,
            maestro_agents_running: 5,
            maestro_agents_total: 8,
        },
        peak_week: PeakRecord {
            tokens: 1_240_000_000,
            recorded_at_ms: now - 4 * day,
            active_accounts: 5,
            active_providers: 3,
            maestro_agents_running: 5,
            maestro_agents_total: 8,
        },
        peak_month: PeakRecord {
            tokens: 3_890_000_000,
            recorded_at_ms: now - day,
            active_accounts: 5,
            active_providers: 3,
            maestro_agents_running: 5,
            maestro_agents_total: 8,
        },
        best_streak_days: 34,
        ..Default::default()
    };

    let events = [
        CelebrationEventRecord {
            slug: "streak".into(),
            headline: "30-DAY GOLDEN HEARTH".into(),
            badge: "30D Streak".into(),
            detail: "Thirty consecutive days stoking the golden hearth core.".into(),
            triggered_at_ms: now - 14 * day,
            live_burn_tpm: 420_000.0,
            cumulative_tokens: 1_850_000_000,
            accounts_monitored: 4,
            accounts_ready: 4,
            providers_active: 3,
            maestro_agents_total: 6,
            maestro_agents_running: 2,
            streak_days: 30,
        },
        CelebrationEventRecord {
            slug: "cottages".into(),
            headline: "1B TOKENS BURNINATED".into(),
            badge: "1B Milestone".into(),
            detail: "Thatched-roof token cottages never stood a chance.".into(),
            triggered_at_ms: now - 10 * day,
            live_burn_tpm: 810_000.0,
            cumulative_tokens: 1_012_000_000,
            accounts_monitored: 5,
            accounts_ready: 4,
            providers_active: 3,
            maestro_agents_total: 7,
            maestro_agents_running: 3,
            streak_days: 24,
        },
        CelebrationEventRecord {
            slug: "phoenix".into(),
            headline: "DRAGON REBORN".into(),
            badge: "100% Ready".into(),
            detail: "Codex personal quota cleared the ashes and snapped back to 100%.".into(),
            triggered_at_ms: now - 6 * day,
            live_burn_tpm: 315_000.0,
            cumulative_tokens: 2_640_000_000,
            accounts_monitored: 5,
            accounts_ready: 5,
            providers_active: 3,
            maestro_agents_total: 8,
            maestro_agents_running: 3,
            streak_days: 28,
        },
        CelebrationEventRecord {
            slug: "relay".into(),
            headline: "DRAGON TORCH RELAY".into(),
            badge: "Rollover".into(),
            detail: "Switched Codex Reviewer cleanly from work to personal.".into(),
            triggered_at_ms: now - 3 * day,
            live_burn_tpm: 690_000.0,
            cumulative_tokens: 3_410_000_000,
            accounts_monitored: 5,
            accounts_ready: 4,
            providers_active: 3,
            maestro_agents_total: 8,
            maestro_agents_running: 4,
            streak_days: 31,
        },
        CelebrationEventRecord {
            slug: BURNINATION_SLUG.into(),
            headline: "1M+ BURNINATION".into(),
            badge: "1.42M tok/min".into(),
            detail: "Live fleet burn surged past one million tokens a minute.".into(),
            triggered_at_ms: now - 2 * day - 8_000_000,
            live_burn_tpm: 1_420_000.0,
            cumulative_tokens: 3_720_000_000,
            accounts_monitored: 5,
            accounts_ready: 5,
            providers_active: 3,
            maestro_agents_total: 8,
            maestro_agents_running: 4,
            streak_days: 32,
        },
        CelebrationEventRecord {
            slug: "personal-best".into(),
            headline: "NEW PERSONAL BEST".into(),
            badge: "1.68M tok/min".into(),
            detail: "Overhead PR locked out — three white lights, good lift!".into(),
            triggered_at_ms: now - 2 * day - 7_200_000,
            live_burn_tpm: 1_684_000.0,
            cumulative_tokens: 3_780_000_000,
            accounts_monitored: 5,
            accounts_ready: 5,
            providers_active: 3,
            maestro_agents_total: 8,
            maestro_agents_running: 4,
            streak_days: 32,
        },
        CelebrationEventRecord {
            slug: "convection".into(),
            headline: "HEARTH DRAFT STOKED".into(),
            badge: "265k tok/min".into(),
            detail: "Live token burn roaring above 100k tok/min on the grate.".into(),
            triggered_at_ms: now - 14_400_000,
            live_burn_tpm: 265_000.0,
            cumulative_tokens: 3_890_000_000,
            accounts_monitored: 5,
            accounts_ready: 4,
            providers_active: 3,
            maestro_agents_total: 8,
            maestro_agents_running: 2,
            streak_days: 34,
        },
    ];
    for ev in events {
        rec.record_celebration_event(ev);
    }
    rec
}

/// Deterministic 365-day burn series strictly for `--demo` visualization captures when demo
/// snapshots have empty local logs. Never used in live mode.
fn demo_daily_series_365() -> Vec<u64> {
    let mut out = vec![0u64; 365];
    for (i, slot) in out.iter_mut().enumerate().skip(210) {
        let wave = ((i * 37 + 19) % 100) as u64;
        let ramp = ((i - 210) as u64 * 520_000).min(68_000_000);
        if i >= 331 {
            // Active 34-day streak at tail (~3.89B across final 30 days)
            *slot = 34_000_000 + ramp + wave * 560_000;
        } else if wave > 22 {
            *slot = 10_000_000 + (ramp / 2) + wave * 420_000;
        }
    }
    out[360] = 284_500_000;
    out
}

fn heatmap_cell_color(tokens: u64, max_day: u64, c: Colors) -> Color {
    if tokens == 0 || max_day == 0 {
        return c.well;
    }
    let ratio = (tokens as f32 / max_day as f32).clamp(0.0, 1.0);
    if ratio < 0.18 {
        appearance::mix(c.well, c.accent, 0.28)
    } else if ratio < 0.42 {
        appearance::mix(c.well, c.accent, 0.54)
    } else if ratio < 0.72 {
        appearance::mix(c.accent, c.warning, 0.42)
    } else {
        c.accent
    }
}

fn monthly_buckets_12(daily_365: &[u64]) -> Vec<u64> {
    let mut months = Vec::with_capacity(12);
    let len = daily_365.len();
    for m in 0..12 {
        let end = len.saturating_sub((11 - m) * 30);
        let start = end.saturating_sub(30);
        let sum = if start < end {
            daily_365[start..end]
                .iter()
                .copied()
                .fold(0u64, u64::saturating_add)
        } else {
            0
        };
        months.push(sum);
    }
    months
}

fn merged_peak(persisted: &PeakRecord, observed: (u64, i64)) -> PeakRecord {
    if observed.0 > persisted.tokens {
        PeakRecord {
            tokens: observed.0,
            recorded_at_ms: observed.1,
            ..persisted.clone()
        }
    } else {
        persisted.clone()
    }
}

impl App {
    pub(super) fn stats_view(&self, c: Colors) -> Element<'_, Message> {
        let now = now_ms();
        let usage = self.usage_snapshot_arc();
        let records = if self.args.demo {
            demo_stats_records(now)
        } else {
            self.milestone_records.clone()
        };

        let observed_peaks = usage
            .as_ref()
            .map(|s| s.metrics.observed_burn_peaks(now))
            .unwrap_or_default();

        let (accounts_monitored, accounts_ready, providers_active, maestro_total, maestro_running) =
            if self.args.demo {
                let (a, r, p, mt, mr) = self.fleet_stats_snapshot();
                (a.max(5), r.max(4), p.max(3), mt.max(8), mr.max(4))
            } else {
                self.fleet_stats_snapshot()
            };

        let catalog = celebration_catalog();
        let unlocked_count = catalog
            .iter()
            .filter(|entry| {
                records
                    .celebration_stats
                    .get(entry.slug)
                    .is_some_and(|st| st.count > 0)
            })
            .count();
        let history_count = records.celebration_history.len();

        let daily_365: Vec<u64> = if self.args.demo {
            let live_daily = usage
                .as_ref()
                .map(|s| &s.metrics.daily_burn_365d)
                .filter(|v| v.iter().any(|&x| x > 0));
            match live_daily {
                Some(v) => v.clone(),
                None => demo_daily_series_365(),
            }
        } else {
            usage
                .as_ref()
                .map(|s| {
                    if !s.metrics.daily_burn_365d.is_empty() {
                        s.metrics.daily_burn_365d.clone()
                    } else {
                        s.metrics.daily_burn.clone()
                    }
                })
                .unwrap_or_default()
        };

        let cumulative_tokens = if self.args.demo {
            daily_365
                .iter()
                .copied()
                .fold(0u64, u64::saturating_add)
                .max(records.peak_month.tokens)
        } else {
            self.cumulative_observed_tokens()
                .max(records.peak_month.tokens)
                .max(records.peak_week.tokens)
                .max(records.peak_day.tokens)
        };

        let active_days = if self.args.demo {
            daily_365.iter().filter(|&&v| v > 0).count() as u32
        } else {
            observed_peaks.active_days
        };
        let current_streak = if self.args.demo {
            34
        } else {
            self.current_streak_days()
        };
        let best_streak = records
            .best_streak_days
            .max(observed_peaks.longest_streak_days)
            .max(current_streak);

        let tab_btn = |tab: StatsTab, label: String| {
            let active = self.stats_tab == tab;
            button(text(label).size(12).font(if active {
                font_semibold()
            } else {
                Font::DEFAULT
            }))
            .padding([6, 12])
            .style(appearance::segment_button(active))
            .on_press(Message::StatsTab(tab))
        };

        let tabs = appearance::segmented_track(
            row![
                tab_btn(StatsTab::Overview, "Overview".into()),
                tab_btn(
                    StatsTab::Celebrations,
                    format!("Celebrations ({unlocked_count}/{})", catalog.len()),
                ),
                tab_btn(StatsTab::History, format!("Event Log ({history_count})")),
            ]
            .spacing(3),
            c,
        );

        let fleet_subtitle = if maestro_total > 0 {
            format!(
                "Monitored to date · {accounts_monitored} accounts · {providers_active} providers · {maestro_running}/{maestro_total} Maestro agents live"
            )
        } else {
            format!(
                "Monitored to date · {accounts_monitored} accounts · {providers_active} providers · {active_days} active days"
            )
        };

        let header = row![
            column![
                text("Stats & Records").size(20).font(font_semibold()),
                text(fleet_subtitle).size(11).color(c.muted),
            ]
            .spacing(2)
            .width(Fill),
            tabs,
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let body: Element<'_, Message> = match self.stats_tab {
            StatsTab::Overview => self.stats_overview_body(
                &records,
                &observed_peaks,
                usage.as_deref(),
                &daily_365,
                cumulative_tokens,
                active_days,
                current_streak,
                best_streak,
                unlocked_count,
                catalog.len(),
                accounts_monitored,
                accounts_ready,
                providers_active,
                maestro_total,
                maestro_running,
                now,
                c,
            ),
            StatsTab::Celebrations => self.stats_celebrations_body(&records, &catalog, c),
            StatsTab::History => self.stats_history_body(&records, c),
        };

        appearance::panel(column![header, body].spacing(12).height(Fill), c)
            .height(Fill)
            .into()
    }

    #[allow(clippy::too_many_arguments)]
    fn stats_overview_body<'a>(
        &'a self,
        records: &MilestoneRecords,
        observed: &trogdor::analytics::ObservedBurnPeaks,
        usage: Option<&trogdor::crew::Snapshot>,
        daily_365: &[u64],
        cumulative_tokens: u64,
        active_days: u32,
        current_streak: u32,
        best_streak: u32,
        unlocked_count: usize,
        total_celebrations_catalog: usize,
        accounts_monitored: u16,
        accounts_ready: u16,
        providers_active: u16,
        maestro_total: u16,
        maestro_running: u16,
        now: i64,
        c: Colors,
    ) -> Element<'a, Message> {
        let mut peak_min = merged_peak(&records.peak_minute, observed.peak_minute);
        let best_tpm_u64 = if records.best_tpm.is_finite() && records.best_tpm > 0.0 {
            records.best_tpm.round() as u64
        } else {
            0
        };
        if best_tpm_u64 > peak_min.tokens {
            peak_min.tokens = best_tpm_u64;
        }
        let peak_hour = merged_peak(&records.peak_hour, observed.peak_hour);
        let peak_day = merged_peak(&records.peak_day, observed.peak_day);
        let peak_week = merged_peak(&records.peak_week, observed.peak_week);
        let peak_month = merged_peak(&records.peak_month, observed.peak_month);

        let (est_api_usd, cache_saved_usd, total_turns, total_sessions, cache_hit_pct) =
            if self.args.demo {
                (14_820.0, 9_640.0, 28_410u64, 1_942u64, Some(68.0))
            } else if let Some(s) = usage {
                let w = &s.metrics.windows.y1;
                (
                    w.estimated_api_usd.max(s.metrics.estimated_api_7d),
                    w.cache_savings_usd.max(s.metrics.cache_savings_5h),
                    w.turns.max(s.metrics.turns_5h as u64),
                    (w.sessions as u64).max(s.metrics.sessions_5h as u64),
                    w.cache_hit().or_else(|| s.metrics.cache_hit()),
                )
            } else {
                (0.0, 0.0, 0u64, 0u64, None)
            };

        let kpi_chip = |label: &'static str, value: String, col: Color| {
            column![
                kicker(label, c),
                text(value).size(14).font(font_mono_bold()).color(col),
            ]
            .spacing(1)
        };

        let left_hero = column![
            row![
                kicker("All-time tokens burninated", c),
                Space::new().width(Fill),
                status_pill(
                    format!("Streak: {current_streak}d (Best {best_streak}d)"),
                    if current_streak >= 7 {
                        c.positive
                    } else {
                        c.accent
                    },
                    c,
                ),
            ]
            .align_y(Alignment::Center),
            row![
                text(format_tokens_compact(cumulative_tokens))
                    .size(30)
                    .font(font_mono_bold())
                    .color(c.ink),
                text("tokens observed across local history")
                    .size(12)
                    .color(c.muted),
            ]
            .spacing(10)
            .align_y(Alignment::End),
            row![
                kpi_chip("Est. API value", format_usd(est_api_usd), c.ink),
                kpi_chip("Cache saved", format_usd(cache_saved_usd), c.positive),
                kpi_chip("Turns", format_tokens_compact(total_turns), c.ink),
                kpi_chip("Active days", format!("{active_days}d"), c.accent),
            ]
            .spacing(22)
            .align_y(Alignment::Center),
        ]
        .spacing(6)
        .width(Fill);

        let hearth_bg = if self.theme == DesktopTheme::Paper {
            c.raised
        } else {
            c.well
        };
        let hearth_intensity = if unlocked_count >= 6 {
            0.68
        } else if unlocked_count > 0 {
            0.46
        } else {
            0.26
        };
        let trophy_panel = container(
            stack![
                shader(
                    flame::Flame::hearth(2.4, hearth_intensity, self.theme, true)
                        .with_streak_tier(self.active_streak_tier()),
                )
                .width(Fill)
                .height(92),
                container(
                    column![
                        kicker("Celebration Hall of Fame", c),
                        row![
                            text(format!("{unlocked_count} / {total_celebrations_catalog}"))
                                .size(20)
                                .font(font_mono_bold())
                                .color(c.ink),
                            text("unlocked").size(11).color(c.muted),
                        ]
                        .spacing(6)
                        .align_y(Alignment::End),
                        text(format!(
                            "{} lifetime celebration {}",
                            records.total_celebrations_triggered,
                            if records.total_celebrations_triggered == 1 {
                                "hit"
                            } else {
                                "hits"
                            }
                        ))
                        .size(10)
                        .color(c.muted),
                        Space::new().height(Fill),
                        button(text("Open trophies →").size(11).font(font_semibold()))
                            .padding([3, 10])
                            .style(secondary)
                            .on_press(Message::StatsTab(StatsTab::Celebrations)),
                    ]
                    .spacing(2),
                )
                .padding([8, 12])
                .width(Fill)
                .height(92),
            ]
            .width(Fill)
            .height(92),
        )
        .width(244)
        .height(92)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(hearth_bg.into()),
            border: Border {
                radius: 11.into(),
                width: 1.0,
                color: appearance::mix(c.border_subtle, c.accent, 0.42),
            },
            ..Default::default()
        });

        let hero = container(
            row![left_hero, trophy_panel]
                .spacing(14)
                .align_y(Alignment::Center),
        )
        .padding([12, 16])
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(appearance::mix(c.raised, c.accent, 0.08).into()),
            text_color: Some(c.ink),
            border: Border {
                radius: 13.into(),
                width: 1.0,
                color: appearance::mix(c.border_subtle, c.accent, 0.34),
            },
            ..Default::default()
        });

        // 5-horizon Peak Burn Cards
        let peak_card = |label: &'static str,
                         unit: &'static str,
                         rec: &PeakRecord,
                         accent_col: Color|
         -> Element<'a, Message> {
            let val_txt = if rec.tokens > 0 {
                format_tokens_compact(rec.tokens)
            } else {
                "—".into()
            };
            let date_txt = if rec.recorded_at_ms > 0 {
                format_timestamp_short(rec.recorded_at_ms)
            } else if rec.tokens > 0 {
                "Observed".into()
            } else {
                "Awaiting data".into()
            };
            let fleet_txt = if rec.maestro_agents_running > 0 {
                format!(
                    "{} accts · {} agents",
                    rec.active_accounts, rec.maestro_agents_running
                )
            } else if rec.active_accounts > 0 {
                format!("{} accounts", rec.active_accounts)
            } else if rec.tokens > 0 {
                "From local logs".into()
            } else {
                "No record yet".into()
            };
            let tip_txt = if rec.tokens > 0 {
                format!(
                    "{label}: {} tokens ({unit})\nRecorded: {}\nFleet at peak: {} accounts · {} providers · {}/{} Maestro agents running",
                    rec.tokens,
                    format_timestamp_full(rec.recorded_at_ms),
                    rec.active_accounts,
                    rec.active_providers,
                    rec.maestro_agents_running,
                    rec.maestro_agents_total
                )
            } else {
                format!("No {label} record observed yet.")
            };
            let top_bar =
                container(Space::new().width(Fill).height(3)).style(move |_| container::Style {
                    background: Some(accent_col.into()),
                    border: Border {
                        radius: 2.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                });
            let card = container(
                column![
                    top_bar,
                    kicker(label, c),
                    row![
                        text(val_txt).size(19).font(font_mono_bold()).color(c.ink),
                        text(unit).size(10).color(c.muted),
                    ]
                    .spacing(4)
                    .align_y(Alignment::End),
                    text(compact(&date_txt, 20)).size(10).color(c.muted),
                    text(compact(&fleet_txt, 22))
                        .size(10)
                        .color(if rec.tokens > 0 { accent_col } else { c.muted }),
                ]
                .spacing(3),
            )
            .padding([8, 11])
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(c.raised.into()),
                text_color: Some(c.ink),
                border: Border {
                    radius: 11.into(),
                    width: 1.0,
                    color: appearance::mix(c.border_subtle, accent_col, 0.30),
                },
                ..Default::default()
            });
            container(appearance::tip(card, tip_txt, tooltip::Position::Top, c))
                .width(Length::FillPortion(1))
                .into()
        };

        let peaks_row = row![
            peak_card("Peak / Min", "tok/m", &peak_min, c.accent),
            peak_card("Peak / Hour", "tok/h", &peak_hour, c.warning),
            peak_card("Peak / Day", "tok/d", &peak_day, c.positive),
            peak_card(
                "Peak / Week",
                "tok/7d",
                &peak_week,
                provider_colors("antigravity", c).accent
            ),
            peak_card(
                "Peak / Month",
                "tok/30d",
                &peak_month,
                provider_colors("gemini", c).accent
            ),
        ]
        .spacing(10)
        .width(Fill);

        // 16-week (112-day) Burninator Thermal Heatmap
        let heatmap_days = 112usize;
        let tail_start = daily_365.len().saturating_sub(heatmap_days);
        let slice_112 = &daily_365[tail_start..];
        let mut padded_112 = vec![0u64; heatmap_days.saturating_sub(slice_112.len())];
        padded_112.extend_from_slice(slice_112);
        let max_heat_day = padded_112.iter().copied().max().unwrap_or(0);

        let mut week_cols = row![].spacing(4).width(Fill);
        for week in 0..16 {
            let mut day_col = column![].spacing(3).width(Length::FillPortion(1));
            for dow in 0..7 {
                let idx = week * 7 + dow;
                let tok = padded_112[idx];
                let days_ago = (heatmap_days - 1 - idx) as i64;
                let day_ts = now.saturating_sub(days_ago * 86_400_000);
                let cell_col = heatmap_cell_color(tok, max_heat_day, c);
                let cell = container(Space::new().width(Fill).height(9)).style(move |_| {
                    container::Style {
                        background: Some(cell_col.into()),
                        border: Border {
                            radius: 2.into(),
                            width: if tok > 0 { 0.0 } else { 1.0 },
                            color: c.border_subtle,
                        },
                        ..Default::default()
                    }
                });
                let tip_str = if tok > 0 {
                    format!(
                        "{} · {} tokens",
                        format_date_only(day_ts),
                        format_tokens_compact(tok)
                    )
                } else {
                    format!("{} · No recorded burn", format_date_only(day_ts))
                };
                day_col = day_col.push(appearance::tip(cell, tip_str, tooltip::Position::Top, c));
            }
            week_cols = week_cols.push(day_col);
        }

        let swatch_box = |col: Color| {
            container(Space::new().width(9).height(9)).style(move |_| container::Style {
                background: Some(col.into()),
                border: Border {
                    radius: 2.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let legend = row![
            text("Less").size(10).color(c.muted),
            swatch_box(c.well),
            swatch_box(appearance::mix(c.well, c.accent, 0.28)),
            swatch_box(appearance::mix(c.well, c.accent, 0.54)),
            swatch_box(appearance::mix(c.accent, c.warning, 0.42)),
            swatch_box(c.accent),
            text("More").size(10).color(c.muted),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let months = monthly_buckets_12(daily_365);
        let peak_month_bar = months.iter().copied().max().unwrap_or(0);
        let left_viz = sub_card(
            column![
                row![
                    kicker("16-week burn heatmap", c),
                    Space::new().width(Fill),
                    legend,
                ]
                .align_y(Alignment::Center),
                week_cols,
                appearance::divider(c),
                row![
                    kicker("12-month burn trajectory", c),
                    Space::new().width(Fill),
                    text(format!(
                        "Peak month {}",
                        format_tokens_compact(peak_month_bar)
                    ))
                    .size(10)
                    .font(Font::MONOSPACE)
                    .color(c.muted),
                ]
                .align_y(Alignment::Center),
                charts::daily_columns(&months, 44.0, c),
                row![
                    text("12 mo ago").size(10).color(c.muted),
                    Space::new().width(Fill),
                    text("6 mo ago").size(10).color(c.muted),
                    Space::new().width(Fill),
                    text("This month").size(10).color(c.muted),
                ],
            ]
            .spacing(6),
            c,
        )
        .width(Length::FillPortion(13));

        // Right visualization: Provider Share GPU Donut + Fleet Telemetry
        let provider_rows: Vec<(String, u64, Color)> = if self.args.demo {
            vec![
                (
                    "Claude".into(),
                    1_820_000_000,
                    provider_colors("claude", c).accent,
                ),
                (
                    "Codex".into(),
                    1_290_000_000,
                    provider_colors("codex", c).accent,
                ),
                (
                    "Antigravity".into(),
                    780_000_000,
                    provider_colors("antigravity", c).accent,
                ),
            ]
        } else if let Some(s) = usage {
            let mut rows: Vec<(String, u64, Color)> = s
                .providers
                .iter()
                .map(|p| {
                    let tok = p
                        .metrics
                        .windows
                        .y1
                        .tokens
                        .max(p.metrics.tokens_7d)
                        .max(p.metrics.tokens_24h);
                    (
                        provider_name(&p.harness).to_string(),
                        tok,
                        provider_colors(&p.harness, c).accent,
                    )
                })
                .filter(|(_, tok, _)| *tok > 0)
                .collect();
            rows.sort_by_key(|a| std::cmp::Reverse(a.1));
            rows
        } else {
            Vec::new()
        };

        let provider_total: u64 = provider_rows
            .iter()
            .map(|(_, tok, _)| *tok)
            .fold(0u64, u64::saturating_add);
        let provider_visual: Element<'a, Message> = if provider_total > 0 {
            let segs: Vec<(Color, f32)> = provider_rows
                .iter()
                .map(|(_, tok, col)| (*col, (*tok as f32 / provider_total as f32).max(0.01)))
                .collect();
            let donut = container(
                stack![
                    shader(charts::DonutChart {
                        segments: segs,
                        theme: self.theme,
                        colors: c,
                    })
                    .width(108)
                    .height(108),
                    container(
                        column![
                            text(format_tokens_compact(provider_total))
                                .size(14)
                                .font(font_mono_bold())
                                .color(c.ink),
                            text("all-time").size(10).color(c.muted),
                        ]
                        .align_x(Alignment::Center)
                        .spacing(1),
                    )
                    .width(108)
                    .height(108)
                    .center_x(108)
                    .center_y(108),
                ]
                .width(108)
                .height(108),
            );
            let mut legend_col = column![].spacing(5).width(Fill);
            for (name, tok, col) in provider_rows.iter().take(5) {
                let pct = (*tok as f64 / provider_total as f64) * 100.0;
                legend_col = legend_col.push(
                    row![
                        status_dot(*col, 7.0),
                        text(name.clone())
                            .size(12)
                            .font(font_semibold())
                            .width(Fill),
                        text(format!("{pct:.0}%"))
                            .size(11)
                            .font(font_mono_bold())
                            .color(*col),
                        text(format_tokens_compact(*tok))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            }
            row![donut, legend_col]
                .spacing(12)
                .align_y(Alignment::Center)
                .into()
        } else {
            well_box(
                text("Provider burn share appears as soon as local session logs are observed.")
                    .size(11)
                    .color(c.muted),
                c,
            )
            .into()
        };

        let cache_hit_str = cache_hit_pct
            .filter(|r| r.is_finite())
            .map_or("—".into(), |r| format!("{:.0}%", r.clamp(0.0, 100.0)));
        let fleet_well = well_box(
            column![
                row![
                    kicker("Fleet & efficiency", c),
                    Space::new().width(Fill),
                    text(format!("{accounts_ready}/{accounts_monitored} ready"))
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.positive),
                ],
                row![
                    kpi_chip("Providers", format!("{providers_active}"), c.ink),
                    kpi_chip(
                        "Maestro",
                        format!("{maestro_running}/{maestro_total}"),
                        c.accent
                    ),
                    kpi_chip("Cache hit", cache_hit_str, c.positive),
                    kpi_chip("Sessions", format_tokens_compact(total_sessions), c.ink),
                ]
                .spacing(14),
            ]
            .spacing(5),
            c,
        );

        let right_viz = sub_card(
            column![
                kicker("Provider burn share", c),
                provider_visual,
                appearance::divider(c),
                fleet_well,
            ]
            .spacing(10),
            c,
        )
        .width(Length::FillPortion(9));

        let viz_row = row![left_viz, right_viz].spacing(10).width(Fill);

        scrollable(
            container(column![hero, peaks_row, viz_row].spacing(9))
                .padding(iced::padding::right(6))
                .width(Fill),
        )
        .height(Fill)
        .into()
    }

    fn stats_celebrations_body<'a>(
        &'a self,
        records: &MilestoneRecords,
        catalog: &[CelebrationCatalogEntry],
        c: Colors,
    ) -> Element<'a, Message> {
        let unlocked_count = catalog
            .iter()
            .filter(|e| {
                records
                    .celebration_stats
                    .get(e.slug)
                    .is_some_and(|s| s.count > 0)
            })
            .count();
        let pct = if catalog.is_empty() {
            0.0
        } else {
            unlocked_count as f32 / catalog.len() as f32
        };

        let progress_banner = hero_card(
            column![
                row![
                    column![
                        kicker("Milestone progression", c),
                        text(format!(
                            "{unlocked_count} of {} Celebrations Unlocked · {} Total Hits",
                            catalog.len(),
                            records.total_celebrations_triggered
                        ))
                        .size(16)
                        .font(font_semibold()),
                    ]
                    .spacing(2)
                    .width(Fill),
                    button(text("View Event Log →").size(12).font(font_semibold()))
                        .padding([6, 12])
                        .style(secondary)
                        .on_press(Message::StatsTab(StatsTab::History)),
                ]
                .align_y(Alignment::Center),
                appearance::quota_gauge(
                    "Completion",
                    format!("{:.0}%", pct * 100.0),
                    Some(pct),
                    c.positive,
                    c.accent,
                    c,
                ),
            ]
            .spacing(8),
            c.accent,
            c,
        );

        let card_for = |entry: &CelebrationCatalogEntry| -> Element<'a, Message> {
            let stat: Option<&CelebrationStat> = records
                .celebration_stats
                .get(entry.slug)
                .filter(|s| s.count > 0);
            let unlocked = stat.is_some();
            let rail_col = if unlocked {
                if entry.kind.is_none() || entry.kind.is_some_and(|k| k.is_spectacle()) {
                    c.accent
                } else {
                    c.positive
                }
            } else {
                c.border_subtle
            };
            let preview_msg = match entry.kind {
                Some(kind) => Message::PreviewCelebration(kind),
                None => Message::PreviewBurnination,
            };

            let status_badge = if let Some(s) = stat {
                status_pill(format!("Unlocked · ×{}", s.count), c.positive, c)
            } else {
                status_pill("Locked", c.muted, c)
            };

            let detail_block: Element<'a, Message> = if let Some(s) = stat {
                well_box(
                    column![
                        row![
                            text(format!("First: {}", format_timestamp_short(s.first_hit_ms)))
                                .size(10)
                                .color(c.muted)
                                .width(Fill),
                            text(format!("Last: {}", format_timestamp_short(s.last_hit_ms)))
                                .size(10)
                                .color(c.ink),
                        ]
                        .spacing(8),
                        row![
                            pill(
                                format!("Peak {} tok/m", format_rate_compact(s.peak_burn_tpm)),
                                c.accent,
                                appearance::mix(c.surface, c.accent, 0.14),
                                appearance::mix(c.border_subtle, c.accent, 0.42),
                            ),
                            pill(
                                format!("{} accts", s.max_accounts),
                                c.ink,
                                c.surface,
                                c.border_subtle,
                            ),
                            pill(
                                format!("{} Maestro live", s.max_maestro_running),
                                c.positive,
                                appearance::mix(c.surface, c.positive, 0.12),
                                appearance::mix(c.border_subtle, c.positive, 0.40),
                            ),
                        ]
                        .spacing(6),
                    ]
                    .spacing(6),
                    c,
                )
                .into()
            } else {
                well_box(
                    text("Not hit yet — trigger this milestone during live monitoring or preview it now.")
                        .size(11)
                        .color(c.muted),
                    c,
                )
                .into()
            };

            let content = column![
                row![
                    column![
                        row![
                            text(entry.title).size(13).font(font_semibold()),
                            pill(entry.tier_label, c.muted, c.well, c.border_subtle),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                        text(entry.trigger_hint).size(11).color(c.muted),
                    ]
                    .spacing(2)
                    .width(Fill),
                    status_badge,
                    button(
                        text(if unlocked { "Replay" } else { "Preview" })
                            .size(11)
                            .font(font_semibold()),
                    )
                    .padding([5, 10])
                    .style(if unlocked { primary } else { secondary })
                    .on_press(preview_msg),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                detail_block,
            ]
            .spacing(8);

            container(rail_row(content, rail_col, 72.0, c))
                .width(Length::FillPortion(1))
                .into()
        };

        let mut grid = column![progress_banner].spacing(10).width(Fill);
        for pair in catalog.chunks(2) {
            let mut r = row![].spacing(10).width(Fill);
            for entry in pair {
                r = r.push(card_for(entry));
            }
            if pair.len() == 1 {
                r = r.push(Space::new().width(Length::FillPortion(1)));
            }
            grid = grid.push(r);
        }

        scrollable(container(grid).padding(iced::padding::right(6)).width(Fill))
            .height(Fill)
            .into()
    }

    fn stats_history_body<'a>(
        &'a self,
        records: &MilestoneRecords,
        c: Colors,
    ) -> Element<'a, Message> {
        if records.celebration_history.is_empty() {
            return container(appearance::empty_state_card(
                "No celebrations logged yet",
                "Your milestone timeline starts here",
                "Every time Trogdor fires a live celebration — Personal Best, 1M+ Burnination, 100M/1B Cottages, Dragon Reborn, or Torch Relay — the exact timestamp, burn pace, and active account/Maestro agent counts are logged here.",
                c,
            ))
            .width(Fill)
            .height(Fill)
            .center_x(Fill)
            .center_y(Fill)
            .into();
        }

        let mut list = column![].spacing(8).width(Fill);
        for ev in &records.celebration_history {
            let (kind_title, accent_col) = if ev.slug == BURNINATION_SLUG {
                ("1M+ Burnination Splash", c.accent)
            } else if let Some(k) = celebrations::CelebrationKind::from_slug(&ev.slug) {
                (
                    k.title(),
                    if k.is_spectacle() {
                        c.accent
                    } else {
                        c.positive
                    },
                )
            } else {
                ("Milestone Celebration", c.accent)
            };

            let context_chips = row![
                pill(
                    format!("{} tok/min", format_rate_compact(ev.live_burn_tpm)),
                    c.accent,
                    appearance::mix(c.surface, c.accent, 0.14),
                    appearance::mix(c.border_subtle, c.accent, 0.42),
                ),
                pill(
                    format!("Total {}", format_tokens_compact(ev.cumulative_tokens)),
                    c.ink,
                    c.well,
                    c.border_subtle,
                ),
                pill(
                    format!(
                        "{}/{} accts ready · {} prov",
                        ev.accounts_ready, ev.accounts_monitored, ev.providers_active
                    ),
                    c.positive,
                    appearance::mix(c.surface, c.positive, 0.12),
                    appearance::mix(c.border_subtle, c.positive, 0.40),
                ),
                pill(
                    format!(
                        "Maestro {}/{} running",
                        ev.maestro_agents_running, ev.maestro_agents_total
                    ),
                    c.warning,
                    appearance::mix(c.surface, c.warning, 0.12),
                    appearance::mix(c.border_subtle, c.warning, 0.40),
                ),
                pill(
                    format!("{}d streak", ev.streak_days),
                    c.muted,
                    c.well,
                    c.border_subtle,
                ),
            ]
            .spacing(6)
            .align_y(Alignment::Center);

            let card_body = column![
                row![
                    text(kind_title).size(13).font(font_semibold()),
                    pill(
                        compact(&ev.badge, 24),
                        accent_col,
                        appearance::mix(c.surface, accent_col, 0.14),
                        appearance::mix(c.border_subtle, accent_col, 0.42),
                    ),
                    Space::new().width(Fill),
                    text(format_timestamp_full(ev.triggered_at_ms))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(c.muted),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text(format!(
                    "{} — {}",
                    compact(&ev.headline, 60),
                    compact(&ev.detail, 110)
                ))
                .size(12)
                .color(c.ink),
                context_chips,
            ]
            .spacing(6);

            list = list.push(rail_row(card_body, accent_col, 62.0, c));
        }

        scrollable(container(list).padding(iced::padding::right(6)).width(Fill))
            .height(Fill)
            .into()
    }
}
