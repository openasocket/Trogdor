use super::*;
use appearance::{Colors, compact, hint, page_range, panel, secondary};
use iced::{
    Alignment, Border, Color, Element, Fill, Font, Length,
    widget::{
        Space, button, column, container, image, pick_list, row, shader, stack, text, tooltip,
    },
};
use trogdor::{
    analytics::{Metrics, finite_non_neg},
    crew,
    valuation::ModelPricing,
};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Detail {
    #[default]
    Usage,
    Routing,
}
pub(super) fn amount(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}m", n as f64 / 1_000_000.)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.)
    } else {
        n.to_string()
    }
}
pub(super) fn rate(n: f64) -> String {
    amount(finite_non_neg(n).min(u64::MAX as f64).round() as u64)
}
pub(super) fn age(at: i64, now: i64) -> String {
    if at <= 0 {
        "Not observed".into()
    } else {
        let secs = now.saturating_sub(at).max(0) / 1000;
        if secs < 60 {
            format!("{secs}s ago")
        } else if secs < 3600 {
            format!("{}m ago", secs / 60)
        } else {
            format!("{}h ago", secs / 3600)
        }
    }
}
pub(super) fn compact_duration(delta_ms: i64) -> String {
    let mins = delta_ms.max(0) / 60_000;
    if mins >= 24 * 60 {
        let days = mins / (24 * 60);
        let hours = (mins % (24 * 60)) / 60;
        if hours > 0 {
            format!("{days}d {hours}h")
        } else {
            format!("{days}d")
        }
    } else if mins >= 60 {
        let hours = mins / 60;
        let rem = mins % 60;
        if rem > 0 {
            format!("{hours}h {rem}m")
        } else {
            format!("{hours}h")
        }
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        "<1m".into()
    }
}
pub(super) fn reset(at: Option<i64>, now: i64) -> String {
    match at.filter(|&t| t > 0) {
        None => "Reset not reported".into(),
        Some(t) if t <= now => "Reset due · awaiting refresh".into(),
        Some(t) => {
            let mins = t.saturating_sub(now) / 60_000;
            if mins >= 24 * 60 {
                let days = mins / (24 * 60);
                let hours = (mins % (24 * 60)) / 60;
                if hours > 0 {
                    format!("Resets in {days}d {hours}h")
                } else {
                    format!("Resets in {days}d")
                }
            } else if mins >= 60 {
                format!("Resets in {}h {}m", mins / 60, mins % 60)
            } else if mins > 0 {
                format!("Resets in {mins}m")
            } else {
                "Resets in <1m".into()
            }
        }
    }
}
pub(super) fn next_check(checked_at: i64, interval_secs: u64, now: i64) -> Option<String> {
    if checked_at <= 0 {
        return None;
    }
    let interval_ms = i64::try_from(interval_secs)
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000);
    let due_at = checked_at.saturating_add(interval_ms);
    if due_at <= now {
        return Some("Next check due".into());
    }
    let mins = due_at.saturating_sub(now) / 60_000;
    if mins >= 60 {
        Some(format!("Next check in {}h {}m", mins / 60, mins % 60))
    } else if mins > 0 {
        Some(format!("Next check in {mins}m"))
    } else {
        Some("Next check in <1m".into())
    }
}
pub(super) fn standby_cadence_label(secs: u64) -> String {
    if secs.is_multiple_of(3_600) {
        format!("{}h", secs / 3_600)
    } else {
        format!("{}m", (secs / 60).max(1))
    }
}
fn change_styled(current: u64, prior: u64, c: Colors) -> (String, Color) {
    if prior == 0 {
        if current == 0 {
            ("No change".into(), c.muted)
        } else {
            ("New activity".into(), c.positive)
        }
    } else {
        let pct = (current as f64 / prior as f64 - 1.) * 100.;
        let tone = if pct > 5. {
            c.accent
        } else if pct < -5. {
            c.positive
        } else {
            c.muted
        };
        (format!("{pct:+.0}% vs prior"), tone)
    }
}
fn sub_card<'a>(
    content: impl Into<Element<'a, Message>>,
    c: Colors,
) -> container::Container<'a, Message> {
    appearance::sub_card(content, c)
}
fn swatch<'a>(color: Color, size: f32) -> Element<'a, Message> {
    container(Space::new().width(size).height(size))
        .width(size)
        .height(size)
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: (size * 0.35).into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}
fn fire_stage_name(intensity: f32, fresh: bool) -> &'static str {
    if !fresh {
        "Stale"
    } else if intensity <= 0.01 {
        "Idle"
    } else if intensity < 0.38 {
        "Embers"
    } else if intensity < 0.63 {
        "Flames"
    } else if intensity < 0.88 {
        "Blaze"
    } else {
        "Full fire"
    }
}
fn metric<'a>(
    label: &str,
    value: String,
    caption: String,
    caption_color: Color,
    c: Colors,
) -> Element<'a, Message> {
    sub_card(
        column![
            appearance::kicker(label, c),
            text(value).size(23).font(appearance::font_mono_bold()),
            text(caption)
                .size(11)
                .font(appearance::font_semibold())
                .color(caption_color)
        ]
        .spacing(3)
        .width(Fill),
        c,
    )
    .width(Length::FillPortion(1))
    .into()
}
pub(super) fn bars<'a>(values: &[u64], height: f32, c: Colors, unit: &str) -> Element<'a, Message> {
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    let mut chart = row![]
        .spacing(if values.len() > 10 { 2 } else { 8 })
        .height(height);
    for (i, v) in values.iter().copied().enumerate() {
        let h = if v == 0 {
            1.
        } else {
            (height * (v as f32 / max as f32)).max(2.)
        };
        let bar = container(Space::new().height(h))
            .width(Fill)
            .height(h)
            .style(move |_| container::Style {
                background: Some(if v == 0 { c.line } else { c.accent }.into()),
                ..Default::default()
            });
        let col = column![Space::new().height(Fill), bar]
            .width(Length::FillPortion(1))
            .height(height);
        chart = chart.push(appearance::tip(
            col,
            format!("{} {unit} ago · {} tokens", values.len() - 1 - i, v),
            tooltip::Position::Top,
            c,
        ));
    }
    chart.into()
}
pub(super) fn timeframe_selector<'a>(
    active: trogdor::analytics::Timeframe,
    c: Colors,
) -> Element<'a, Message> {
    timeframe_selector_with(active, Message::UsageTimeframe, c)
}

pub(super) fn timeframe_selector_with<'a>(
    active: trogdor::analytics::Timeframe,
    on_select: impl Fn(trogdor::analytics::Timeframe) -> Message + 'a,
    c: Colors,
) -> Element<'a, Message> {
    let mut tabs = row![].spacing(2);
    for tf in trogdor::analytics::Timeframe::ALL {
        let is_active = tf == active;
        tabs = tabs.push(
            button(text(tf.short_label()).size(11).font(if is_active {
                appearance::font_semibold()
            } else {
                Font::DEFAULT
            }))
            .padding([4, 9])
            .style(appearance::segment_button(is_active))
            .on_press(on_select(tf)),
        );
    }
    appearance::segmented_track(tabs, c).into()
}

pub(super) fn coverage_badge<'a>(
    tf: trogdor::analytics::Timeframe,
    m: &Metrics,
    now: i64,
    c: Colors,
) -> Option<Element<'a, Message>> {
    let span = tf.span_days();
    if span <= 1 {
        return None;
    }
    let horizon = m.effective_horizon_days();
    if m.from_crew && span > horizon {
        let pill = appearance::pill(
            format!("Crew feed · {horizon}d max"),
            c.warning,
            appearance::mix(c.surface, c.warning, 0.14),
            appearance::mix(c.border_subtle, c.warning, 0.45),
        );
        return Some(appearance::tip(
            pill,
            format!(
                "Crew telemetry covers up to {horizon} days; switch to local logs for longer history."
            ),
            tooltip::Position::Top,
            c,
        ));
    }
    let observed = m.observed_days(now)?;
    if observed < span {
        let pill = appearance::pill(
            format!("{observed}d observed"),
            c.warning,
            appearance::mix(c.surface, c.warning, 0.14),
            appearance::mix(c.border_subtle, c.warning, 0.45),
        );
        return Some(appearance::tip(
            pill,
            format!(
                "Local transcripts cover {observed} of {span} days; earlier buckets are unobserved."
            ),
            tooltip::Position::Top,
            c,
        ));
    }
    None
}

fn fmt_local_hms(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(|| "—".into(), |dt| dt.format("%H:%M:%S").to_string())
}

fn fmt_local_hm(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(|| "—".into(), |dt| dt.format("%H:%M").to_string())
}

fn fmt_local_md(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(|| "—".into(), |dt| dt.format("%b %-d").to_string())
}

fn fmt_local_md_hm(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(|| "—".into(), |dt| dt.format("%b %-d %H:%M").to_string())
}

#[derive(Clone, Debug)]
pub(super) struct TimeframeChartMeta {
    pub labels: Vec<String>,
    pub unobs_prefix: usize,
    pub x_left: String,
    pub x_mid: String,
    pub x_right: String,
    pub unit_short: &'static str,
    pub actual_tag: &'static str,
    pub rolling_tag: &'static str,
    pub avg_label: &'static str,
    pub peak_label: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ChartMetaCacheKey {
    pub timeframe: trogdor::analytics::Timeframe,
    pub series_len: usize,
    pub anchor_bucket_ms: i64,
    pub earliest_activity: Option<i64>,
    pub observed_days: usize,
    pub series_mode: trogdor::model::UsageSeriesMode,
    pub local_utc_offset_secs: i32,
    pub usage_snapshot_gen: u64,
}

#[derive(Default)]
pub(super) struct UsageMemoState {
    pub snapshot_fingerprint: u64,
    pub snapshot_gen: u64,
    pub snapshot_initialized: bool,
    pub snapshot: Option<std::sync::Arc<crew::Snapshot>>,
    pub chart_meta: Vec<(ChartMetaCacheKey, std::sync::Arc<TimeframeChartMeta>)>,
    pub chart_meta_builds: u64,
    pub snapshot_builds: u64,
}

fn chart_anchor_bucket_ms(
    tf: trogdor::analytics::Timeframe,
    series_len: usize,
    anchor: i64,
) -> i64 {
    use trogdor::analytics::{
        BUCKETS_1H, BUCKETS_7D, BUCKETS_30D, BUCKETS_90D, DAY, HOUR, HOUR6, MIN15, MINUTE, SEC15,
    };
    let step = match tf {
        trogdor::analytics::Timeframe::Hour1 if series_len == BUCKETS_1H => SEC15,
        trogdor::analytics::Timeframe::Hour1 | trogdor::analytics::Timeframe::Hours24 => MINUTE,
        trogdor::analytics::Timeframe::Days7 if series_len == BUCKETS_7D => MIN15,
        trogdor::analytics::Timeframe::Days30 if series_len == BUCKETS_30D => HOUR,
        trogdor::analytics::Timeframe::Days90 if series_len == BUCKETS_90D => HOUR6,
        trogdor::analytics::Timeframe::Days7
        | trogdor::analytics::Timeframe::Days30
        | trogdor::analytics::Timeframe::Days90
        | trogdor::analytics::Timeframe::Year1 => DAY,
    };
    anchor.div_euclid(step) * step
}

fn unobs_for_step(
    earliest: Option<i64>,
    first_bucket_ms: i64,
    step_ms: i64,
    count: usize,
) -> usize {
    let Some(e) = earliest else {
        return count;
    };
    if e <= first_bucket_ms {
        0
    } else {
        let delta = e.saturating_sub(first_bucket_ms);
        (delta / step_ms).clamp(0, count as i64) as usize
    }
}

pub(super) fn timeframe_chart_meta(
    tf: trogdor::analytics::Timeframe,
    m: &Metrics,
    series_len: usize,
    now: i64,
    mode: trogdor::model::UsageSeriesMode,
) -> TimeframeChartMeta {
    use trogdor::analytics::{
        BUCKETS_1H, BUCKETS_1Y, BUCKETS_7D, BUCKETS_30D, BUCKETS_90D, DAY, HOUR, HOUR6, MIN15,
        MINUTE, SEC15,
    };
    let observed_days = m.observed_days(now).unwrap_or(0) as usize;
    let anchor = if m.observed_at > 0 {
        m.observed_at
    } else {
        now
    };
    let rolling = mode == trogdor::model::UsageSeriesMode::RollingAvg;
    match tf {
        trogdor::analytics::Timeframe::Hour1 if series_len == BUCKETS_1H => {
            let cur_ms = anchor.div_euclid(SEC15) * SEC15;
            let labels = (0..BUCKETS_1H)
                .map(|i| {
                    let start = cur_ms - ((BUCKETS_1H - 1 - i) as i64) * SEC15;
                    let end = start + SEC15;
                    if rolling {
                        format!("{} (5m avg)", fmt_local_hms(start))
                    } else if i + 1 == BUCKETS_1H {
                        format!("{}–{} (live)", fmt_local_hms(start), fmt_local_hms(end))
                    } else {
                        format!("{}–{}", fmt_local_hms(start), fmt_local_hms(end))
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: 0,
                x_left: fmt_local_hm(cur_ms - ((BUCKETS_1H - 1) as i64) * SEC15),
                x_mid: fmt_local_hm(cur_ms - (BUCKETS_1H as i64 / 2) * SEC15),
                x_right: fmt_local_hm(cur_ms),
                unit_short: "15s",
                actual_tag: "15S ACTUAL",
                rolling_tag: "5M ROLLING AVG",
                avg_label: "15s avg",
                peak_label: "Peak 15s",
            }
        }
        trogdor::analytics::Timeframe::Hour1 => {
            let cur_min_ms = anchor.div_euclid(MINUTE) * MINUTE;
            let labels = (0..60)
                .map(|i| {
                    let start = cur_min_ms - (59 - i as i64) * MINUTE;
                    let end = start + MINUTE;
                    if rolling {
                        format!("{} (5m avg)", fmt_local_hm(start))
                    } else if i == 59 {
                        format!("{}–{} (live)", fmt_local_hm(start), fmt_local_hm(end))
                    } else {
                        format!("{}–{}", fmt_local_hm(start), fmt_local_hm(end))
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: 0,
                x_left: fmt_local_hm(cur_min_ms - 59 * MINUTE),
                x_mid: fmt_local_hm(cur_min_ms - 30 * MINUTE),
                x_right: fmt_local_hm(cur_min_ms),
                unit_short: "m",
                actual_tag: "1M ACTUAL",
                rolling_tag: "5M ROLLING AVG",
                avg_label: "Min avg",
                peak_label: "Peak minute",
            }
        }
        trogdor::analytics::Timeframe::Hours24 => {
            let cur_min_ms = anchor.div_euclid(MINUTE) * MINUTE;
            let labels = (0..1440)
                .map(|i| {
                    let start = cur_min_ms - (1439 - i as i64) * MINUTE;
                    let end = start + MINUTE;
                    if rolling {
                        format!("{} (15m avg)", fmt_local_hm(start))
                    } else if i == 1439 {
                        format!("{}–{} (live)", fmt_local_hm(start), fmt_local_hm(end))
                    } else {
                        format!("{}–{}", fmt_local_hm(start), fmt_local_hm(end))
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: 0,
                x_left: fmt_local_hm(cur_min_ms - 1439 * MINUTE),
                x_mid: fmt_local_hm(cur_min_ms - 720 * MINUTE),
                x_right: fmt_local_hm(cur_min_ms),
                unit_short: "m",
                actual_tag: "1M ACTUAL",
                rolling_tag: "15M ROLLING AVG",
                avg_label: "Min avg",
                peak_label: "Peak minute",
            }
        }
        trogdor::analytics::Timeframe::Days7 if series_len == BUCKETS_7D => {
            let cur_ms = anchor.div_euclid(MIN15) * MIN15;
            let first_ms = cur_ms - ((BUCKETS_7D - 1) as i64) * MIN15;
            let labels = (0..BUCKETS_7D)
                .map(|i| {
                    let start = first_ms + (i as i64) * MIN15;
                    let end = start + MIN15;
                    if rolling {
                        format!("{} (3h avg)", fmt_local_md_hm(start))
                    } else if i + 1 == BUCKETS_7D {
                        format!("{}–{} (live)", fmt_local_md_hm(start), fmt_local_hm(end))
                    } else {
                        format!("{}–{}", fmt_local_md_hm(start), fmt_local_hm(end))
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: unobs_for_step(m.earliest_activity, first_ms, MIN15, BUCKETS_7D),
                x_left: fmt_local_md(first_ms),
                x_mid: fmt_local_md(first_ms + (BUCKETS_7D as i64 / 2) * MIN15),
                x_right: fmt_local_md(cur_ms),
                unit_short: "15m",
                actual_tag: "15M ACTUAL",
                rolling_tag: "3H ROLLING AVG",
                avg_label: "15m avg",
                peak_label: "Peak 15m",
            }
        }
        trogdor::analytics::Timeframe::Days7 => {
            let unobs = 7usize.saturating_sub(observed_days.max(1));
            let labels = (0..7)
                .map(|i| {
                    let day_ms = anchor - (6 - i as i64) * DAY;
                    let md = fmt_local_md(day_ms);
                    if rolling {
                        format!("{md} (3d avg)")
                    } else if i == 6 {
                        format!("{md} (Today)")
                    } else {
                        md
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: if observed_days == 0 { 7 } else { unobs },
                x_left: fmt_local_md(anchor - 6 * DAY),
                x_mid: fmt_local_md(anchor - 3 * DAY),
                x_right: fmt_local_md(anchor),
                unit_short: "d",
                actual_tag: "1D ACTUAL",
                rolling_tag: "3D ROLLING AVG",
                avg_label: "Daily avg",
                peak_label: "Peak day",
            }
        }
        trogdor::analytics::Timeframe::Days30 if series_len == BUCKETS_30D => {
            let cur_ms = anchor.div_euclid(HOUR) * HOUR;
            let first_ms = cur_ms - ((BUCKETS_30D - 1) as i64) * HOUR;
            let labels = (0..BUCKETS_30D)
                .map(|i| {
                    let start = first_ms + (i as i64) * HOUR;
                    let end = start + HOUR;
                    if rolling {
                        format!("{} (24h avg)", fmt_local_md_hm(start))
                    } else if i + 1 == BUCKETS_30D {
                        format!("{}–{} (live)", fmt_local_md_hm(start), fmt_local_hm(end))
                    } else {
                        format!("{}–{}", fmt_local_md_hm(start), fmt_local_hm(end))
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: unobs_for_step(m.earliest_activity, first_ms, HOUR, BUCKETS_30D),
                x_left: fmt_local_md(first_ms),
                x_mid: fmt_local_md(first_ms + (BUCKETS_30D as i64 / 2) * HOUR),
                x_right: fmt_local_md(cur_ms),
                unit_short: "h",
                actual_tag: "1H ACTUAL",
                rolling_tag: "24H ROLLING AVG",
                avg_label: "Hourly avg",
                peak_label: "Peak hour",
            }
        }
        trogdor::analytics::Timeframe::Days30 => {
            let unobs = 30usize.saturating_sub(observed_days.max(1));
            let labels = (0..30)
                .map(|i| {
                    let day_ms = anchor - (29 - i as i64) * DAY;
                    let md = fmt_local_md(day_ms);
                    if rolling {
                        format!("{md} (7d avg)")
                    } else if i == 29 {
                        format!("{md} (Today)")
                    } else {
                        md
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: if observed_days == 0 { 30 } else { unobs },
                x_left: fmt_local_md(anchor - 29 * DAY),
                x_mid: fmt_local_md(anchor - 15 * DAY),
                x_right: fmt_local_md(anchor),
                unit_short: "d",
                actual_tag: "1D ACTUAL",
                rolling_tag: "7D ROLLING AVG",
                avg_label: "Daily avg",
                peak_label: "Peak day",
            }
        }
        trogdor::analytics::Timeframe::Days90 if series_len == BUCKETS_90D => {
            let cur_ms = anchor.div_euclid(HOUR6) * HOUR6;
            let first_ms = cur_ms - ((BUCKETS_90D - 1) as i64) * HOUR6;
            let labels = (0..BUCKETS_90D)
                .map(|i| {
                    let start = first_ms + (i as i64) * HOUR6;
                    let end = start + HOUR6;
                    if rolling {
                        format!("{} (3d avg)", fmt_local_md_hm(start))
                    } else if i + 1 == BUCKETS_90D {
                        format!("{}–{} (live)", fmt_local_md_hm(start), fmt_local_hm(end))
                    } else {
                        format!("{}–{}", fmt_local_md_hm(start), fmt_local_hm(end))
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: unobs_for_step(m.earliest_activity, first_ms, HOUR6, BUCKETS_90D),
                x_left: fmt_local_md(first_ms),
                x_mid: fmt_local_md(first_ms + (BUCKETS_90D as i64 / 2) * HOUR6),
                x_right: fmt_local_md(cur_ms),
                unit_short: "6h",
                actual_tag: "6H ACTUAL",
                rolling_tag: "3D ROLLING AVG",
                avg_label: "6h avg",
                peak_label: "Peak 6h",
            }
        }
        trogdor::analytics::Timeframe::Days90 => {
            let unobs = 90usize.saturating_sub(observed_days.max(1));
            let labels = (0..90)
                .map(|i| {
                    let day_ms = anchor - (89 - i as i64) * DAY;
                    let md = fmt_local_md(day_ms);
                    if rolling {
                        format!("{md} (7d avg)")
                    } else if i == 89 {
                        format!("{md} (Today)")
                    } else {
                        md
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: if observed_days == 0 { 90 } else { unobs },
                x_left: fmt_local_md(anchor - 89 * DAY),
                x_mid: fmt_local_md(anchor - 45 * DAY),
                x_right: fmt_local_md(anchor),
                unit_short: "d",
                actual_tag: "1D ACTUAL",
                rolling_tag: "7D ROLLING AVG",
                avg_label: "Daily avg",
                peak_label: "Peak day",
            }
        }
        trogdor::analytics::Timeframe::Year1 => {
            let unobs = BUCKETS_1Y.saturating_sub(observed_days.max(1));
            let labels = (0..BUCKETS_1Y)
                .map(|i| {
                    let day_ms = anchor - ((BUCKETS_1Y - 1 - i) as i64) * DAY;
                    let md = fmt_local_md(day_ms);
                    if rolling {
                        format!("{md} (7d avg)")
                    } else if i + 1 == BUCKETS_1Y {
                        format!("{md} (Today)")
                    } else {
                        md
                    }
                })
                .collect();
            TimeframeChartMeta {
                labels,
                unobs_prefix: if observed_days == 0 {
                    BUCKETS_1Y
                } else {
                    unobs
                },
                x_left: fmt_local_md(anchor - ((BUCKETS_1Y - 1) as i64) * DAY),
                x_mid: fmt_local_md(anchor - (BUCKETS_1Y as i64 / 2) * DAY),
                x_right: fmt_local_md(anchor),
                unit_short: "d",
                actual_tag: "1D ACTUAL",
                rolling_tag: "7D ROLLING AVG",
                avg_label: "Daily avg",
                peak_label: "Peak day",
            }
        }
    }
}

fn change_opt(now: u64, prior: Option<u64>, c: Colors) -> (String, Color) {
    match prior {
        Some(prev) => change_styled(now, prev, c),
        None => ("No prior window".into(), c.muted),
    }
}

impl App {
    pub(super) fn fullscreen_flame_view(&self, c: Colors) -> Element<'_, Message> {
        let now = now_ms();
        let live_burn = self.cached_live_burn.filter(|&v| v > 0.0).or_else(|| {
            self.usage_snapshot_arc()
                .map(|s| s.burn(now))
                .filter(|&v| v.is_finite() && v > 0.0)
        });
        let pace_fresh = live_burn.is_some();
        let pace_velocity = live_burn.unwrap_or(0.0);
        let live_intensity = if pace_fresh {
            self.fire.intensity(pace_velocity)
        } else {
            0.0
        };
        // Keep fullscreen hearth alive with warm embers even during a quiet idle minute.
        let fs_intensity = if live_intensity > 0.01 {
            live_intensity
        } else {
            0.42
        };
        let fire_time = if self.motion { self.elapsed } else { 2.7 };
        let stage_label = if live_intensity > 0.01 {
            format!(
                "{} tok/m · {}",
                rate(pace_velocity),
                fire_stage_name(live_intensity, true)
            )
        } else {
            "Idle · Hearth embers".into()
        };

        let hearth_bg = if self.theme == DesktopTheme::Paper {
            c.raised
        } else {
            c.background
        };
        let hud_bg = Color { a: 0.88, ..c.well };
        let hud_border = Color {
            a: 0.72,
            ..c.border_subtle
        };

        let w = self.flame_wind.sanitized();
        let active_strength = if w.is_active() { w.strength } else { 0.45 };

        let preset_btn = |label: &'static str, active: bool, target: super::fluid::Wind3D| {
            button(text(label).size(11).font(if active {
                appearance::font_semibold()
            } else {
                Font::DEFAULT
            }))
            .padding([4, 9])
            .style(appearance::segment_button(active))
            .on_press(Message::FlameWind(target))
        };

        let dir_is = |az: f32| {
            w.is_active() && {
                let d = (w.azimuth_deg - az).rem_euclid(360.0);
                !(22.5..=337.5).contains(&d)
            }
        };

        let direction_row = appearance::segmented_track(
            row![
                preset_btn("Calm", !w.is_active(), super::fluid::Wind3D::CALM),
                preset_btn(
                    "Left →",
                    dir_is(270.0),
                    super::fluid::Wind3D::from_direction(270.0, w.elevation_deg, active_strength),
                ),
                preset_btn(
                    "Right ←",
                    dir_is(90.0),
                    super::fluid::Wind3D::from_direction(90.0, w.elevation_deg, active_strength),
                ),
                preset_btn(
                    "Toward",
                    dir_is(0.0),
                    super::fluid::Wind3D::from_direction(0.0, w.elevation_deg, active_strength),
                ),
                preset_btn(
                    "Away",
                    dir_is(180.0),
                    super::fluid::Wind3D::from_direction(180.0, w.elevation_deg, active_strength),
                ),
            ]
            .spacing(2),
            c,
        );

        let pitch_is = |target: f32| w.is_active() && (w.elevation_deg - target).abs() < 12.5;
        let pitch_row = appearance::segmented_track(
            row![
                preset_btn(
                    "Above ↓",
                    pitch_is(25.0),
                    super::fluid::Wind3D::from_direction(w.azimuth_deg, 25.0, active_strength),
                ),
                preset_btn(
                    "Level",
                    w.is_active() && w.elevation_deg.abs() < 12.5,
                    super::fluid::Wind3D::from_direction(w.azimuth_deg, 0.0, active_strength),
                ),
                preset_btn(
                    "Below ↑",
                    pitch_is(-25.0),
                    super::fluid::Wind3D::from_direction(w.azimuth_deg, -25.0, active_strength),
                ),
            ]
            .spacing(2),
            c,
        );

        let pace_row = appearance::segmented_track(
            row![
                preset_btn(
                    "Slow",
                    w.is_active() && w.strength < 0.40,
                    super::fluid::Wind3D::from_direction(w.azimuth_deg, w.elevation_deg, 0.28),
                ),
                preset_btn(
                    "Gentle",
                    w.is_active() && (0.40..0.68).contains(&w.strength),
                    super::fluid::Wind3D::from_direction(w.azimuth_deg, w.elevation_deg, 0.52),
                ),
                preset_btn(
                    "Steady",
                    w.is_active() && w.strength >= 0.68,
                    super::fluid::Wind3D::from_direction(w.azimuth_deg, w.elevation_deg, 0.80),
                ),
            ]
            .spacing(2),
            c,
        );

        let top_left = container(
            row![
                appearance::status_dot(c.accent, 7.0),
                text(stage_label)
                    .size(12)
                    .font(appearance::font_semibold())
                    .color(c.ink),
                text("· Click & drag flame to blow").size(11).color(c.muted),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([7, 12])
        .style(move |_| container::Style {
            background: Some(hud_bg.into()),
            border: Border {
                width: 1.0,
                color: hud_border,
                radius: 999.into(),
            },
            ..Default::default()
        });

        let exit_btn = button(
            text("Exit full screen (Esc)")
                .size(12)
                .font(appearance::font_semibold()),
        )
        .padding([7, 13])
        .style(secondary)
        .on_press(Message::FlameFullscreen(false));

        let top_bar = row![top_left, Space::new().width(Fill), exit_btn]
            .align_y(Alignment::Center)
            .width(Fill);

        let wind_dock = container(
            row![
                flame::wind_compass(
                    w,
                    c.accent,
                    c.muted,
                    c.border_subtle,
                    c.well,
                    78.0,
                    Message::FlameWind,
                ),
                column![
                    row![
                        appearance::kicker("3D wind", c),
                        text(w.short_summary())
                            .size(11)
                            .font(appearance::font_semibold())
                            .color(c.ink),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    direction_row,
                    row![pitch_row, pace_row]
                        .spacing(8)
                        .align_y(Alignment::Center),
                ]
                .spacing(6),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .style(move |_| container::Style {
            background: Some(hud_bg.into()),
            border: Border {
                width: 1.0,
                color: hud_border,
                radius: 14.into(),
            },
            ..Default::default()
        });

        // Float the 3D Wind Dock cleanly across the upper sky so 100% of the lower hearth
        // bed and soaring flame tongues remain unobstructed for interactive blowing!
        let hud = column![
            top_bar,
            container(wind_dock).width(Fill).center_x(Fill),
            Space::new().height(Fill),
        ]
        .spacing(10)
        .padding(16)
        .width(Fill)
        .height(Fill);

        let flame_layer = shader(
            flame::Flame::fullscreen_hearth(
                fire_time,
                fs_intensity,
                self.theme,
                !self.motion || self.args.capture.is_some(),
            )
            .with_wind(w)
            .with_capture_stick(self.args.capture_stick)
            .with_streak_tier(self.active_streak_tier()),
        )
        .width(Fill)
        .height(Fill);

        container(stack![flame_layer, hud].width(Fill).height(Fill))
            .id("viewport")
            .width(Fill)
            .height(Fill)
            .style(move |_| container::Style {
                background: Some(hearth_bg.into()),
                ..Default::default()
            })
            .into()
    }
    pub fn monitoring_view(&self) -> Element<'_, Message> {
        let c = appearance::colors(self.theme);
        let snap = self.crew_snapshot.as_ref();
        let crew_dot = if self.crew_availability.running == Some(true) {
            c.positive
        } else {
            c.muted
        };
        let header = row![
            image(self.wordmark.clone()).width(38).height(38),
            column![
                row![
                    text("TROGDOR")
                        .size(19)
                        .line_height(1.0)
                        .font(appearance::font_mono_bold()),
                    text(icon::TAGLINE)
                        .size(12)
                        .line_height(1.0)
                        .font(appearance::font_semibold())
                        .color(c.accent),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    appearance::status_dot(crew_dot, 6.0),
                    text(self.routing_header())
                        .size(11)
                        .line_height(1.0)
                        .color(c.muted),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(3),
            Space::new().width(Fill),
            self.crew_mode_toggle(),
            pick_list(DesktopTheme::ALL, Some(self.theme), Message::Appearance)
                .style(appearance::pick_list_style)
                .menu_style(appearance::pick_list_menu_style)
                .width(114)
                .padding([7, 10]),
            button(text("Refresh").size(13).font(appearance::font_semibold()))
                .padding([9, 14])
                .style(secondary)
                .on_press_maybe((!self.polling).then_some(Message::Refresh))
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .height(46);
        let mut nav_items = row![].spacing(3).align_y(Alignment::Center);
        for (page, label) in super::views::NAV_TABS {
            let active = self.page == page;
            let target = if page == Page::Conversation {
                Message::OpenChat
            } else {
                Message::Navigate(page)
            };
            nav_items = nav_items.push(
                button(self.nav_button_content(page, label, active))
                    .padding([7, 9])
                    .style(appearance::nav_button(active))
                    .on_press(target),
            );
        }
        let nav = row![appearance::segmented_track(nav_items, c)]
            .spacing(10)
            .align_y(Alignment::Center);
        let content = if self.page == Page::Settings {
            self.settings_view()
        } else if self.page == Page::Conversation {
            self.continue_view(c)
        } else if self.page == Page::Usage {
            self.usage_snapshot_arc().map_or_else(
                || {
                    panel(
                        column![
                            text(if self.error.is_some() {
                                "Usage data is unavailable"
                            } else {
                                "Reading local usage…"
                            })
                            .size(24),
                            text(
                                "Trogdor observes local provider logs without changing credentials."
                            )
                            .color(c.muted)
                        ]
                        .spacing(12),
                        c,
                    )
                    .height(Fill)
                    .into()
                },
                |usage| self.usage_view(&usage, c),
            )
        } else if self.page == Page::Stats {
            self.stats_view(c)
        } else if self.page == Page::Accounts {
            self.account_tiles(c)
        } else if self.page == Page::Providers {
            self.providers_view(c)
        } else if self.page == Page::Resets {
            self.resets_view(c)
        } else if self.page == Page::Maestro {
            self.maestro_view(c)
        } else if self.page == Page::Routing {
            self.crew_routing(snap, c)
        } else {
            match snap {
                Some(s) => match self.page {
                    Page::Settings => self.settings_view(),
                    Page::Usage => self.usage_view(s, c),
                    Page::Stats => self.stats_view(c),
                    Page::Accounts => self.account_tiles(c),
                    Page::Providers => self.providers_view(c),
                    Page::Resets => self.resets_view(c),
                    Page::Maestro => self.maestro_view(c),
                    Page::Routing | Page::Conversation => self.crew_routing(Some(s), c),
                },
                None => panel(
                    column![
                        text(if self.error.is_some() {
                            "Crew data is unavailable"
                        } else {
                            "Reading your existing setup…"
                        })
                        .size(24),
                        text("Crew mode is selected. Trogdor observes the existing setup.")
                            .color(c.muted),
                        text("Change the routing engine in Policies or Settings.").color(c.muted)
                    ]
                    .spacing(12),
                    c,
                )
                .height(Fill)
                .into(),
            }
        };
        let footer: Option<Element<'_, Message>> = if let Some(e) = &self.error {
            Some(
                row![
                    appearance::hint_colored(compact(e, 100), c.negative, e, c),
                    Space::new().width(Fill),
                    button("Copy")
                        .padding([3, 8])
                        .style(button::text)
                        .on_press(Message::CopyNotice),
                    button("Dismiss")
                        .padding([3, 10])
                        .style(secondary)
                        .on_press(Message::Dismiss),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            )
        } else {
            self.notice.as_ref().map(|note| {
                row![
                    appearance::hint_colored(compact(note, 100), c.accent, note, c),
                    Space::new().width(Fill),
                    button("Dismiss")
                        .padding([3, 10])
                        .style(secondary)
                        .on_press(Message::Dismiss),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into()
            })
        };
        let mut root_col = column![
            container(header).id("app-header"),
            container(nav).id("app-nav"),
        ]
        .spacing(10);
        if let Some(banner) = self.limit_banner(c).or_else(|| self.reauth_banner(c)) {
            root_col = root_col.push(banner);
        }
        root_col = root_col.push(container(content).id("workspace").height(Fill));
        if let Some(footer) = footer {
            root_col = root_col.push(container(footer).height(28).id("app-footer"));
        }
        let base = container(root_col).padding(16).width(Fill).height(Fill);
        container(self.with_burnination_overlay(self.with_celebration_overlay(base.into(), c), c))
            .width(Fill)
            .height(Fill)
            .id("viewport")
            .into()
    }
    fn resolve_usage_inventories(&self) -> (Option<&crew::Snapshot>, Option<&crew::Snapshot>) {
        let crew = self.crew_inventory.as_ref().or_else(|| {
            (self.routing_mode() == RoutingMode::Crew)
                .then_some(self.crew_snapshot.as_ref())
                .flatten()
        });
        let private = self.private_inventory.as_ref().or_else(|| {
            (self.routing_mode() == RoutingMode::Standalone)
                .then_some(self.crew_snapshot.as_ref())
                .flatten()
        });
        (crew, private)
    }

    fn usage_snapshot_fingerprint(
        &self,
        crew: Option<&crew::Snapshot>,
        private: Option<&crew::Snapshot>,
    ) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut h = DefaultHasher::new();
        (self.routing_mode() == RoutingMode::Crew).hash(&mut h);
        self.removed_accounts.len().hash(&mut h);
        for k in &self.removed_accounts {
            k.hash(&mut h);
        }
        for snap_opt in [crew, private] {
            match snap_opt {
                None => 0u8.hash(&mut h),
                Some(s) => {
                    1u8.hash(&mut h);
                    (std::ptr::from_ref(s) as usize).hash(&mut h);
                    s.observed_at.hash(&mut h);
                    s.source_files.hash(&mut h);
                    s.bytes_read.hash(&mut h);
                    s.scan_ms.hash(&mut h);
                    s.notices.len().hash(&mut h);
                    s.metrics.observed_at.hash(&mut h);
                    s.metrics.tokens_1m.hash(&mut h);
                    s.metrics.tokens_1h.hash(&mut h);
                    s.metrics.tokens_24h.hash(&mut h);
                    s.metrics.tokens_7d.hash(&mut h);
                    s.metrics.daily_burn.len().hash(&mut h);
                    s.metrics.daily_burn.last().hash(&mut h);
                    s.metrics.daily_burn_365d.len().hash(&mut h);
                    s.metrics.daily_burn_365d.last().hash(&mut h);
                    s.metrics.velocity.to_bits().hash(&mut h);
                    s.metrics.last_activity.hash(&mut h);
                    s.providers.len().hash(&mut h);
                    for p in &s.providers {
                        p.harness.hash(&mut h);
                        p.accounts.hash(&mut h);
                        p.unassigned_tokens_24h.hash(&mut h);
                        p.metrics.observed_at.hash(&mut h);
                        p.metrics.tokens_24h.hash(&mut h);
                        p.metrics.velocity.to_bits().hash(&mut h);
                    }
                    s.accounts.len().hash(&mut h);
                    for a in &s.accounts {
                        a.key.hash(&mut h);
                        a.harness.hash(&mut h);
                        a.root.hash(&mut h);
                        a.account_uuid.hash(&mut h);
                        a.quota_checked_at.hash(&mut h);
                        a.quota_status.hash(&mut h);
                        a.limits.len().hash(&mut h);
                        for l in &a.limits {
                            l.observed_at.hash(&mut h);
                            l.used_pct.to_bits().hash(&mut h);
                        }
                        a.metrics.observed_at.hash(&mut h);
                        a.metrics.tokens_1m.hash(&mut h);
                        a.metrics.tokens_1h.hash(&mut h);
                        a.metrics.tokens_24h.hash(&mut h);
                        a.metrics.tokens_7d.hash(&mut h);
                        a.metrics.velocity.to_bits().hash(&mut h);
                        a.metrics.last_activity.hash(&mut h);
                    }
                }
            }
        }
        h.finish()
    }

    pub(super) fn usage_snapshot_generation(&self) -> u64 {
        let _ = self.usage_snapshot_arc();
        self.usage_memo
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot_gen
    }

    pub(super) fn cached_timeframe_chart_meta(
        &self,
        tf: trogdor::analytics::Timeframe,
        m: &Metrics,
        series_len: usize,
        now: i64,
        mode: trogdor::model::UsageSeriesMode,
    ) -> std::sync::Arc<TimeframeChartMeta> {
        let anchor = if m.observed_at > 0 {
            m.observed_at
        } else {
            now
        };
        let key = ChartMetaCacheKey {
            timeframe: tf,
            series_len,
            anchor_bucket_ms: chart_anchor_bucket_ms(tf, series_len, anchor),
            earliest_activity: m.earliest_activity,
            observed_days: m.observed_days(now).unwrap_or(0) as usize,
            series_mode: mode,
            local_utc_offset_secs: chrono::Local::now().offset().local_minus_utc(),
            usage_snapshot_gen: self
                .usage_memo
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .snapshot_gen,
        };
        {
            let guard = self.usage_memo.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, cached)) = guard.chart_meta.iter().find(|(k, _)| *k == key) {
                return std::sync::Arc::clone(cached);
            }
        }
        let built = std::sync::Arc::new(timeframe_chart_meta(tf, m, series_len, now, mode));
        let mut guard = self.usage_memo.lock().unwrap_or_else(|e| e.into_inner());
        guard.chart_meta_builds = guard.chart_meta_builds.wrapping_add(1);
        if let Some(pos) = guard.chart_meta.iter().position(|(k, _)| *k == key) {
            guard.chart_meta[pos].1 = std::sync::Arc::clone(&built);
        } else {
            if guard.chart_meta.len() >= 8 {
                guard.chart_meta.remove(0);
            }
            guard.chart_meta.push((key, std::sync::Arc::clone(&built)));
        }
        built
    }

    /// Memoized `Arc<crew::Snapshot>` combining disjoint native/Crew and private Trogdor usage
    /// inventories without per-frame deep clones, removed-account leakage, or overlapping-history
    /// double-counting.
    pub(super) fn usage_snapshot_arc(&self) -> Option<std::sync::Arc<crew::Snapshot>> {
        let (crew, private) = self.resolve_usage_inventories();
        if crew.is_none() && private.is_none() {
            let mut guard = self.usage_memo.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.snapshot_initialized || guard.snapshot.is_some() {
                guard.snapshot_initialized = true;
                guard.snapshot_fingerprint = 0;
                guard.snapshot_gen = guard.snapshot_gen.wrapping_add(1);
                guard.snapshot = None;
            }
            return None;
        }
        let fp = self.usage_snapshot_fingerprint(crew, private);
        {
            let guard = self.usage_memo.lock().unwrap_or_else(|e| e.into_inner());
            if guard.snapshot_initialized && guard.snapshot_fingerprint == fp {
                return guard.snapshot.clone();
            }
        }
        let built = self
            .build_usage_snapshot(crew, private)
            .map(std::sync::Arc::new);
        let mut guard = self.usage_memo.lock().unwrap_or_else(|e| e.into_inner());
        guard.snapshot_initialized = true;
        guard.snapshot_fingerprint = fp;
        guard.snapshot_gen = guard.snapshot_gen.wrapping_add(1);
        guard.snapshot_builds = guard.snapshot_builds.wrapping_add(1);
        guard.snapshot = built.clone();
        built
    }

    /// Owned wrapper around `usage_snapshot_arc()` for tests and external callers.
    pub(super) fn usage_snapshot(&self) -> Option<crew::Snapshot> {
        self.usage_snapshot_arc().map(|s| (*s).clone())
    }

    fn build_usage_snapshot(
        &self,
        crew: Option<&crew::Snapshot>,
        private: Option<&crew::Snapshot>,
    ) -> Option<crew::Snapshot> {
        if crew.is_none() && private.is_none() {
            return None;
        }
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
        enum LogProvenance {
            ClaudeUuid(String),
            Root(String, PathBuf),
            SyntheticKey(String),
        }

        let provenance_for = |prefix: &str, a: &crew::Account| -> LogProvenance {
            if a.harness == "claude"
                && let Some(uuid) = a
                    .account_uuid
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
            {
                return LogProvenance::ClaudeUuid(uuid.to_string());
            }
            if !a.root.as_os_str().is_empty() {
                return LogProvenance::Root(
                    a.harness.clone(),
                    trogdor::handoff::normalize_path_in_memory(&a.root),
                );
            }
            LogProvenance::SyntheticKey(format!("{prefix}:{}", a.key))
        };

        // 1. Filter out removed accounts FIRST across both inventories.
        let mut kept_crew: Vec<&crew::Account> = Vec::new();
        let mut kept_private: Vec<&crew::Account> = Vec::new();
        let mut removed_by_source_harness: BTreeMap<(&str, String), usize> = BTreeMap::new();
        let mut had_any_raw_accounts = false;

        if let Some(snap) = crew {
            had_any_raw_accounts |= !snap.accounts.is_empty();
            for a in &snap.accounts {
                let full_key = format!("crew:{}", a.key);
                if self.removed_accounts.contains(&full_key) {
                    *removed_by_source_harness
                        .entry(("crew", a.harness.clone()))
                        .or_default() += 1;
                } else {
                    kept_crew.push(a);
                }
            }
        }
        if let Some(snap) = private {
            had_any_raw_accounts |= !snap.accounts.is_empty();
            for a in &snap.accounts {
                let full_key = format!("private:{}", a.key);
                if self.removed_accounts.contains(&full_key) {
                    *removed_by_source_harness
                        .entry(("private", a.harness.clone()))
                        .or_default() += 1;
                } else {
                    kept_private.push(a);
                }
            }
        }

        let crew_kept_keys: BTreeSet<&str> = kept_crew.iter().map(|a| a.key.as_str()).collect();
        let priv_kept_keys: BTreeSet<&str> = kept_private.iter().map(|a| a.key.as_str()).collect();
        let raw_providers_present = crew.is_some_and(|s| !s.providers.is_empty())
            || private.is_some_and(|s| !s.providers.is_empty());

        // 2. Keep all non-removed accounts visible for account selection, while deduplicating
        //    overlapping canonical roots / Claude UUID identities ACROSS Crew + private inventories
        //    so shared physical log histories are NEVER double-counted by `Metrics::combine`.
        let mut accounts: Vec<crew::Account> =
            Vec::with_capacity(kept_crew.len() + kept_private.len());
        for (prefix, list) in [("crew", &kept_crew), ("private", &kept_private)] {
            for &a in list {
                let mut account = a.clone();
                if crew_kept_keys.contains(a.key.as_str())
                    && priv_kept_keys.contains(a.key.as_str())
                {
                    account.key = format!("{prefix}:{}", a.key);
                }
                accounts.push(account);
            }
        }

        let mut crew_provenances: BTreeMap<LogProvenance, usize> = BTreeMap::new();
        let mut crew_nonempty_roots: BTreeMap<(String, PathBuf), usize> = BTreeMap::new();
        let mut overlapped_harnesses: BTreeSet<String> = BTreeSet::new();
        // Per-provider deduplicated account records: (harness, source_prefix, Metrics)
        let mut deduped_entries: Vec<(String, &'static str, Metrics)> = Vec::new();

        for &a in &kept_crew {
            let idx = deduped_entries.len();
            let prov = provenance_for("crew", a);
            crew_provenances.entry(prov).or_insert(idx);
            if !a.root.as_os_str().is_empty() {
                crew_nonempty_roots
                    .entry((
                        a.harness.clone(),
                        trogdor::handoff::normalize_path_in_memory(&a.root),
                    ))
                    .or_insert(idx);
            }
            deduped_entries.push((a.harness.clone(), "crew", a.metrics.clone()));
        }

        for &a in &kept_private {
            let prov = provenance_for("private", a);
            let norm_root = (!a.root.as_os_str().is_empty()).then(|| {
                (
                    a.harness.clone(),
                    trogdor::handoff::normalize_path_in_memory(&a.root),
                )
            });
            let crew_match_idx = crew_provenances.get(&prov).copied().or_else(|| {
                norm_root
                    .as_ref()
                    .and_then(|rk| crew_nonempty_roots.get(rk).copied())
            });
            if let Some(idx) = crew_match_idx {
                overlapped_harnesses.insert(a.harness.clone());
                let cur_empty = deduped_entries[idx].2.observed_at == 0
                    && deduped_entries[idx].2.last_activity.is_none();
                let inc_empty = a.metrics.observed_at == 0 && a.metrics.last_activity.is_none();
                if (cur_empty && !inc_empty)
                    || a.metrics.observed_at > deduped_entries[idx].2.observed_at
                {
                    deduped_entries[idx].2 = a.metrics.clone();
                }
                continue;
            }
            deduped_entries.push((a.harness.clone(), "private", a.metrics.clone()));
        }

        // 3. Recompute per-provider `ProviderUsage` and fleet `Metrics` strictly from filtered,
        //    deduplicated non-removed accounts (preserving unattributed shared-log totals ONLY
        //    from an uncontaminated inventory with zero removed and zero overlapping accounts).
        let mut providers_map: BTreeMap<String, crew::ProviderUsage> = BTreeMap::new();
        if had_any_raw_accounts {
            let mut harnesses: BTreeSet<String> = BTreeSet::new();
            for (h, _, _) in &deduped_entries {
                harnesses.insert(h.clone());
            }
            for harness in harnesses {
                let acct_count = deduped_entries
                    .iter()
                    .filter(|(h, _, _)| h == &harness)
                    .count();
                if acct_count == 0 {
                    continue;
                }
                let crew_removed = removed_by_source_harness
                    .get(&("crew", harness.clone()))
                    .copied()
                    .unwrap_or(0);
                let priv_removed = removed_by_source_harness
                    .get(&("private", harness.clone()))
                    .copied()
                    .unwrap_or(0);
                let overlapped = overlapped_harnesses.contains(&harness);

                let crew_raw_prov =
                    crew.and_then(|s| s.providers.iter().find(|p| p.harness == harness));
                let priv_raw_prov =
                    private.and_then(|s| s.providers.iter().find(|p| p.harness == harness));

                // Determine disjoint metrics slices to combine for this provider:
                // - If a source inventory had ZERO removed accounts for this harness AND ZERO
                //   cross-inventory overlap for this harness, its `ProviderUsage` is uncontaminated
                //   (preserving any shared-log `unassigned_tokens_24h` inside that single inventory).
                // - Otherwise, combine strictly the deduplicated surviving account `Metrics` from that side.
                let mut parts: Vec<Metrics> = Vec::new();
                let mut unassigned_tokens_24h = 0u64;
                let mut saw_crew = false;
                let mut saw_priv = false;

                if !overlapped && crew_removed == 0 {
                    if let Some(cp) = crew_raw_prov {
                        let cp_has_kept = deduped_entries
                            .iter()
                            .any(|(h, src, _)| h == &harness && *src == "crew");
                        if cp_has_kept {
                            saw_crew = true;
                            unassigned_tokens_24h =
                                unassigned_tokens_24h.saturating_add(cp.unassigned_tokens_24h);
                            if cp.metrics.observed_at > 0 || cp.metrics.last_activity.is_some() {
                                parts.push(cp.metrics.clone());
                            }
                        }
                    }
                } else {
                    for (_, src, m) in deduped_entries
                        .iter()
                        .filter(|(h, src, _)| h == &harness && *src == "crew")
                    {
                        saw_crew = true;
                        let _ = src;
                        if m.observed_at > 0 || m.last_activity.is_some() {
                            parts.push(m.clone());
                        }
                    }
                }

                if !overlapped && priv_removed == 0 {
                    if let Some(pp) = priv_raw_prov {
                        let pp_has_kept = deduped_entries
                            .iter()
                            .any(|(h, src, _)| h == &harness && *src == "private");
                        if pp_has_kept {
                            saw_priv = true;
                            unassigned_tokens_24h =
                                unassigned_tokens_24h.saturating_add(pp.unassigned_tokens_24h);
                            if pp.metrics.observed_at > 0 || pp.metrics.last_activity.is_some() {
                                parts.push(pp.metrics.clone());
                            }
                        }
                    }
                } else {
                    for (_, src, m) in deduped_entries
                        .iter()
                        .filter(|(h, src, _)| h == &harness && *src == "private")
                    {
                        saw_priv = true;
                        let _ = src;
                        if m.observed_at > 0 || m.last_activity.is_some() {
                            parts.push(m.clone());
                        }
                    }
                }

                let mut combined = if parts.is_empty() {
                    let max_obs = deduped_entries
                        .iter()
                        .filter(|(h, _, _)| h == &harness)
                        .map(|(_, _, m)| m.observed_at)
                        .max()
                        .unwrap_or(0);
                    Metrics {
                        observed_at: max_obs,
                        ..Default::default()
                    }
                } else if parts.len() == 1 {
                    parts.pop().unwrap_or_default()
                } else {
                    Metrics::combine(parts.iter())
                };
                if combined.observed_at == 0 {
                    combined.observed_at = deduped_entries
                        .iter()
                        .filter(|(h, _, _)| h == &harness)
                        .map(|(_, _, m)| m.observed_at)
                        .max()
                        .unwrap_or(0);
                }

                let coverage = match (saw_crew, saw_priv) {
                    (true, true) => {
                        let cc = crew_raw_prov.map_or("", |p| p.coverage.as_str());
                        let pc = priv_raw_prov.map_or("", |p| p.coverage.as_str());
                        if !cc.is_empty()
                            && (pc.is_empty() || pc == "No local activity observed" || cc == pc)
                        {
                            cc.to_string()
                        } else if !pc.is_empty() && cc == "No local activity observed" {
                            pc.to_string()
                        } else {
                            "Local & private profile logs".into()
                        }
                    }
                    (true, false) => crew_raw_prov
                        .map(|p| p.coverage.clone())
                        .unwrap_or_else(|| "Local session logs".into()),
                    (false, true) => priv_raw_prov
                        .map(|p| p.coverage.clone())
                        .unwrap_or_else(|| "Private profile logs".into()),
                    (false, false) => "No local activity observed".into(),
                };

                providers_map.insert(
                    harness.clone(),
                    crew::ProviderUsage {
                        harness,
                        accounts: acct_count,
                        metrics: combined,
                        unassigned_tokens_24h,
                        coverage,
                    },
                );
            }
        } else {
            // Account-less aggregate fixture fallback (when both snapshots carry 0 raw accounts).
            for snap in [crew, private].into_iter().flatten() {
                for p in &snap.providers {
                    providers_map
                        .entry(p.harness.clone())
                        .and_modify(|existing| {
                            existing.accounts = existing.accounts.saturating_add(p.accounts);
                            let existing_empty = existing.metrics.observed_at == 0
                                && existing.metrics.last_activity.is_none();
                            let incoming_empty =
                                p.metrics.observed_at == 0 && p.metrics.last_activity.is_none();
                            if existing_empty && !incoming_empty {
                                existing.metrics = p.metrics.clone();
                                existing.unassigned_tokens_24h = p.unassigned_tokens_24h;
                                existing.coverage = p.coverage.clone();
                            } else if !incoming_empty {
                                existing.metrics =
                                    Metrics::combine([&existing.metrics, &p.metrics].into_iter());
                                existing.unassigned_tokens_24h = existing
                                    .unassigned_tokens_24h
                                    .saturating_add(p.unassigned_tokens_24h);
                                if existing.coverage != p.coverage {
                                    existing.coverage = "Local & private profile logs".into();
                                }
                            }
                        })
                        .or_insert_with(|| p.clone());
                }
            }
        }

        let providers: Vec<_> = providers_map.into_values().collect();
        let observed_at = crew
            .map_or(0, |s| s.observed_at)
            .max(private.map_or(0, |s| s.observed_at));
        let mut metrics = if !providers.is_empty() {
            let active_provs: Vec<&Metrics> = providers
                .iter()
                .map(|p| &p.metrics)
                .filter(|m| m.observed_at > 0 || m.last_activity.is_some())
                .collect();
            if !active_provs.is_empty() {
                Metrics::combine(active_provs.into_iter())
            } else if !raw_providers_present
                && removed_by_source_harness.is_empty()
                && overlapped_harnesses.is_empty()
            {
                Metrics::combine([crew, private].into_iter().flatten().map(|s| &s.metrics))
            } else {
                Metrics {
                    observed_at,
                    ..Default::default()
                }
            }
        } else if had_any_raw_accounts {
            // Every account in the inventory was removed: never leak removed-account totals!
            Metrics {
                observed_at,
                ..Default::default()
            }
        } else {
            Metrics::combine([crew, private].into_iter().flatten().map(|s| &s.metrics))
        };
        if metrics.minute_burn.len() < 60 {
            metrics.minute_burn.resize(60, 0);
        }
        if metrics.daily_burn.len() < 7 {
            metrics.daily_burn.resize(7, 0);
        }
        let mut notices = Vec::new();
        let mut seen_notices = BTreeSet::new();
        for snap in [crew, private].into_iter().flatten() {
            for n in &snap.notices {
                if seen_notices.insert(n.as_str()) {
                    notices.push(n.clone());
                }
            }
        }
        Some(crew::Snapshot {
            observed_at,
            accounts,
            providers,
            metrics,
            handoffs: vec![],
            notices,
            source_files: crew
                .map_or(0, |s| s.source_files)
                .saturating_add(private.map_or(0, |s| s.source_files)),
            bytes_read: crew
                .map_or(0, |s| s.bytes_read)
                .saturating_add(private.map_or(0, |s| s.bytes_read)),
            scan_ms: crew
                .map_or(0, |s| s.scan_ms)
                .saturating_add(private.map_or(0, |s| s.scan_ms)),
        })
    }
    fn selected_metrics<'a>(
        s: &'a crew::Snapshot,
        selected_provider: &str,
        selected_account: &str,
    ) -> &'a Metrics {
        if let Some(a) = s.accounts.iter().find(|a| a.key == selected_account) {
            return &a.metrics;
        }
        s.providers
            .iter()
            .find(|p| p.harness == selected_provider)
            .map_or(&s.metrics, |p| &p.metrics)
    }
    pub(super) fn usage_view(&self, s: &crew::Snapshot, c: Colors) -> Element<'_, Message> {
        let now = now_ms();
        let mut providers = vec!["All providers".to_string()];
        providers.extend(s.providers.iter().map(|p| p.harness.clone()));
        let selected_provider = if providers.iter().any(|p| p == &self.usage_provider) {
            self.usage_provider.as_str()
        } else {
            "All providers"
        };
        let mut accounts = vec!["All accounts".to_string()];
        accounts.extend(
            s.accounts
                .iter()
                .filter(|a| selected_provider == "All providers" || a.harness == selected_provider)
                .map(|a| a.key.clone()),
        );
        let selected_account = if accounts.iter().any(|a| a == &self.usage_account) {
            self.usage_account.as_str()
        } else {
            "All accounts"
        };
        let provider = s
            .accounts
            .iter()
            .find(|a| a.key == selected_account)
            .map(|a| a.harness.as_str())
            .unwrap_or(selected_provider);
        let c = if provider == "All providers" {
            c
        } else {
            appearance::provider_colors(provider, c)
        };
        let m = Self::selected_metrics(s, selected_provider, selected_account);
        let all_selected =
            selected_provider == "All providers" && selected_account == "All accounts";
        let title = if selected_account != "All accounts" {
            selected_account.to_string()
        } else if selected_provider != "All providers" {
            format!("{} usage", appearance::provider_name(selected_provider))
        } else {
            "Across your providers".into()
        };
        let (pace_fresh, pace_velocity, pace_tps, observed_line) = if all_selected {
            let newest = s
                .providers
                .iter()
                .map(|p| p.metrics.observed_at)
                .max()
                .unwrap_or(m.observed_at);
            let any_fresh =
                s.fresh(now) && (s.providers.iter().any(|p| p.metrics.fresh(now)) || m.fresh(now));
            let some_stale = s
                .providers
                .iter()
                .any(|p| p.metrics.observed_at > 0 && !p.metrics.fresh(now));
            let fresh_tps: f64 = if s.fresh(now) && !s.providers.is_empty() {
                s.providers
                    .iter()
                    .filter(|p| p.metrics.fresh(now))
                    .map(|p| finite_non_neg(p.metrics.tokens_per_second))
                    .fold(0.0_f64, |acc, v| {
                        let next = acc + v;
                        if next.is_finite() { next } else { f64::MAX }
                    })
            } else if any_fresh {
                finite_non_neg(m.tokens_per_second)
            } else {
                0.0
            };
            let line = if newest <= 0 {
                "Awaiting first local session".to_string()
            } else {
                format!(
                    "Updated {}{}",
                    age(newest, now),
                    if !any_fresh {
                        " · stale"
                    } else if some_stale {
                        " · mixed cadence"
                    } else {
                        ""
                    }
                )
            };
            (any_fresh, s.burn(now), fresh_tps, line)
        } else {
            let fresh = s.fresh(now) && m.fresh(now);
            let line = if m.observed_at <= 0 {
                "Awaiting first local session".to_string()
            } else {
                format!(
                    "Updated {}{}",
                    age(m.observed_at, now),
                    if fresh { "" } else { " · stale" }
                )
            };
            (
                fresh,
                finite_non_neg(m.velocity),
                if fresh {
                    finite_non_neg(m.tokens_per_second)
                } else {
                    0.0
                },
                line,
            )
        };
        let tf = self.usage_timeframe;
        let models_proj = (self.usage_detail == Detail::Routing)
            .then(|| projections::models_value_for_timeframe(m, tf));
        let (coverage_short, coverage_line) = if m.last_activity.is_none() {
            (
                "No activity yet".to_string(),
                "No usage observed for this selection yet. Start any AI CLI session to see live token burn.".to_string(),
            )
        } else {
            let full = s
                .accounts
                .iter()
                .find(|a| a.key == selected_account)
                .map(|a| a.coverage.clone())
                .or_else(|| {
                    s.providers
                        .iter()
                        .find(|p| p.harness == selected_provider)
                        .map(|p| p.coverage.clone())
                })
                .unwrap_or_else(|| {
                    "Local session usage · account ownership verified where available".into()
                });
            (compact(&full, 40), full)
        };
        let header_bar = row![
            column![
                text(compact(&title, 24))
                    .size(20)
                    .font(appearance::font_semibold()),
                text(observed_line).size(11).color(c.muted)
            ]
            .spacing(2),
            Space::new().width(Fill),
            pick_list(
                providers,
                Some(selected_provider.to_string()),
                Message::UsageProvider
            )
            .style(appearance::pick_list_style)
            .menu_style(appearance::pick_list_menu_style)
            .width(134)
            .padding([7, 10]),
            pick_list(
                accounts,
                Some(selected_account.to_string()),
                Message::UsageAccount
            )
            .style(appearance::pick_list_style)
            .menu_style(appearance::pick_list_menu_style)
            .width(176)
            .padding([7, 10])
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let series_mode = self.charts.usage_series_mode;
        let mode_switcher = appearance::chart_switcher(
            &[
                (trogdor::model::UsageSeriesMode::Actual, "Actual"),
                (trogdor::model::UsageSeriesMode::RollingAvg, "Rolling avg"),
            ],
            series_mode,
            Message::UsageSeriesMode,
            c,
        );
        let mut tf_row = row![timeframe_selector(tf, c), mode_switcher]
            .spacing(8)
            .align_y(Alignment::Center);
        if let Some(badge) = coverage_badge(tf, m, now, c) {
            tf_row = tf_row.push(badge);
        }
        tf_row = tf_row
            .push(Space::new().width(Fill))
            .push(appearance::hint_colored(
                coverage_short,
                c.muted,
                coverage_line.clone(),
                c,
            ));

        let win = m.window(tf);
        let raw_series = m.series(tf);
        let meta = self.cached_timeframe_chart_meta(tf, m, raw_series.len(), now, series_mode);
        let bucket_labels = &meta.labels;
        let raw_unobs_prefix = meta.unobs_prefix;
        let x_left = meta.x_left.clone();
        let x_mid = meta.x_mid.clone();
        let x_right = meta.x_right.clone();
        let unit_short = meta.unit_short;
        // Never mark buckets with real data as unobserved, and keep observed denominator truthful
        // so avg can never exceed Peak.
        let first_data = raw_series
            .iter()
            .position(|&v| v > 0)
            .unwrap_or(raw_series.len());
        let unobs_prefix = raw_unobs_prefix.min(first_data);
        let avg_win = trogdor::analytics::rolling_avg_window_for_len(tf, raw_series.len());
        let series = match series_mode {
            trogdor::model::UsageSeriesMode::Actual => raw_series.clone(),
            trogdor::model::UsageSeriesMode::RollingAvg => {
                trogdor::analytics::rolling_average_series(&raw_series, unobs_prefix, avg_win)
            }
        };
        let total_raw_series = raw_series.iter().copied().fold(0u64, u64::saturating_add);
        let peak_series = series.iter().copied().max().unwrap_or(0);
        let avg_series = if raw_series.is_empty() {
            0
        } else {
            let observed_buckets = raw_series.len().saturating_sub(unobs_prefix).max(1) as u64;
            total_raw_series / observed_buckets
        };

        let main = if self.usage_detail != Detail::Routing {
            let totals = match tf {
                trogdor::analytics::Timeframe::Hour1 => {
                    let (d1m, c1m) = change_styled(m.tokens_1m, m.previous_1m, c);
                    let (d1h, c1h) = change_styled(m.tokens_1h, m.previous_1h, c);
                    let (d24h, c24h) = change_styled(m.tokens_24h, m.previous_24h, c);
                    row![
                        metric("Last minute", amount(m.tokens_1m), d1m, c1m, c),
                        metric("Last hour", amount(m.tokens_1h), d1h, c1h, c),
                        metric("Last 24 hours", amount(m.tokens_24h), d24h, c24h, c)
                    ]
                    .spacing(10)
                }
                trogdor::analytics::Timeframe::Hours24 => {
                    let (d1h, c1h) = change_styled(m.tokens_1h, m.previous_1h, c);
                    let (d24h, c24h) = change_styled(m.tokens_24h, m.previous_24h, c);
                    row![
                        metric("Last hour", amount(m.tokens_1h), d1h, c1h, c),
                        metric("Last 24 hours", amount(m.tokens_24h), d24h, c24h, c),
                        metric(
                            "Peak minute",
                            format!("{}/m", amount(peak_series)),
                            format!("Avg {}/m", amount(avg_series)),
                            c.muted,
                            c
                        )
                    ]
                    .spacing(10)
                }
                _ => {
                    let (dt, ct) = change_opt(win.tokens, win.previous_tokens, c);
                    row![
                        metric(tf.title(), amount(win.tokens), dt, ct, c),
                        metric(
                            meta.avg_label,
                            format!("{}/{unit_short}", amount(avg_series)),
                            format!("{} turns", win.turns),
                            c.muted,
                            c
                        ),
                        metric(
                            meta.peak_label,
                            format!("{}/{unit_short}", amount(peak_series)),
                            format!("Est. ${:.2} API", finite_non_neg(win.estimated_api_usd)),
                            c.muted,
                            c
                        )
                    ]
                    .spacing(10)
                }
            };

            let chart_content: Element<'_, Message> = if total_raw_series == 0
                && m.last_activity.is_none()
            {
                container(
                        column![
                            appearance::status_pill("Ready to burn", c.accent, c),
                            text("No token activity in this window yet")
                                .size(14)
                                .font(appearance::font_semibold())
                                .color(c.ink),
                            text("Start any Claude, Codex, Antigravity, Gemini, or Grok session to watch live burn here.")
                                .size(11)
                                .color(c.muted),
                        ]
                        .align_x(Alignment::Center)
                        .spacing(6),
                    )
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill)
                    .into()
            } else if tf == trogdor::analytics::Timeframe::Hours24
                && series.iter().all(|&v| v == 0)
                && m.tokens_24h > 0
            {
                container(
                    column![
                        text(
                            "24h per-minute series is not included in this Crew telemetry snapshot."
                        )
                        .size(12)
                        .color(c.muted),
                        text("Use 1h for minute-by-minute pace or 7d for daily totals.")
                            .size(11)
                            .color(c.muted),
                    ]
                    .align_x(Alignment::Center)
                    .spacing(4),
                )
                .width(Fill)
                .height(Fill)
                .center_x(Fill)
                .center_y(Fill)
                .into()
            } else {
                let convection_enabled =
                    self.motion && self.celebration_level != trogdor::model::CelebrationLevel::Off;
                let convection = if self.args.capture.is_some()
                    && self
                        .celebrations
                        .active()
                        .is_some_and(|a| a.kind == celebrations::CelebrationKind::ThermalConvection)
                {
                    0.85
                } else {
                    charts::convection_for_burn_rate(self.live_burn(), convection_enabled)
                };
                let convection_time = if self.args.capture.is_some() {
                    self.celebrations.elapsed_secs(Instant::now()).max(0.95)
                } else if convection_enabled {
                    self.elapsed
                } else {
                    0.0
                };
                charts::time_series_chart_with_convection(
                    self.charts.usage_burn,
                    &series,
                    bucket_labels,
                    unobs_prefix,
                    unit_short,
                    Fill,
                    self.theme,
                    c,
                    convection,
                    convection_time,
                )
            };
            let area_well = container(chart_content)
                .padding([8, 10])
                .height(Fill)
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(c.background.into()),
                    border: Border {
                        width: 1.,
                        color: c.line,
                        radius: 8.into(),
                    },
                    ..Default::default()
                });
            let (y_top, y_mid) = if peak_series >= 2 {
                (amount(peak_series), amount(peak_series / 2))
            } else if peak_series == 1 {
                (amount(1), String::new())
            } else {
                ("—".into(), String::new())
            };
            let y_axis = container(
                column![
                    Space::new().height(Length::FillPortion(8)),
                    text(y_top)
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted)
                        .width(Fill)
                        .align_x(Alignment::End),
                    Space::new().height(Length::FillPortion(42)),
                    text(y_mid)
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted)
                        .width(Fill)
                        .align_x(Alignment::End),
                    Space::new().height(Length::FillPortion(42)),
                    text("0")
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted)
                        .width(Fill)
                        .align_x(Alignment::End),
                    Space::new().height(Length::FillPortion(8)),
                ]
                .height(Fill),
            )
            .padding([6, 0])
            .width(44)
            .height(Fill);
            let burn_plot = row![y_axis, area_well]
                .spacing(6)
                .height(Length::FillPortion(2))
                .width(Fill);

            let mode_tag = match series_mode {
                trogdor::model::UsageSeriesMode::Actual => meta.actual_tag,
                trogdor::model::UsageSeriesMode::RollingAvg => meta.rolling_tag,
            };
            let chart_heading = format!(
                "TOKEN BURN · {} · {mode_tag}{}",
                tf.title().to_uppercase(),
                if s.notices.is_empty() {
                    ""
                } else {
                    " · PARTIAL"
                }
            );
            let series_summary = match series_mode {
                trogdor::model::UsageSeriesMode::Actual => format!(
                    "Peak {}/{unit_short} · Total {}",
                    amount(peak_series),
                    amount(total_raw_series)
                ),
                trogdor::model::UsageSeriesMode::RollingAvg => format!(
                    "Peak {}/{unit_short} · Avg {}/{unit_short}",
                    amount(peak_series),
                    amount(avg_series)
                ),
            };

            let bottom_strip: Element<'_, Message> = if tf.is_realtime() {
                column![
                    row![
                        text("DAILY USAGE · 7 DAYS").size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(format!("{} tokens", amount(m.tokens_7d)))
                            .size(11)
                            .font(Font::MONOSPACE)
                    ],
                    charts::daily_columns(&m.daily_burn, 42., c),
                    row![
                        text("6d").size(10).color(c.muted),
                        Space::new().width(Fill),
                        text("3d").size(10).color(c.muted),
                        Space::new().width(Fill),
                        text("Last 24h").size(10).color(c.muted)
                    ]
                ]
                .spacing(5)
                .into()
            } else {
                let comp = &win.composition;
                let out_col = charts::model_slot_color(2, c);
                column![
                    row![
                        text(format!(
                            "TOKEN COMPOSITION · {}",
                            tf.short_label().to_uppercase()
                        ))
                        .size(10)
                        .color(c.muted),
                        Space::new().width(Fill),
                        text(format!(
                            "Cache {} · In {} · Out {}",
                            amount(comp.cache_read),
                            amount(comp.input),
                            amount(comp.output)
                        ))
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted),
                    ],
                    charts::stacked_bar(
                        &[
                            (c.positive, comp.cache_read as f32),
                            (c.accent, comp.input as f32),
                            (out_col, comp.output as f32),
                            (c.muted, comp.cache_write as f32),
                        ],
                        10.,
                        c,
                    ),
                    row![
                        swatch(c.positive, 7.),
                        text("Cache read").size(10).color(c.muted),
                        swatch(c.accent, 7.),
                        text("Input").size(10).color(c.muted),
                        swatch(out_col, 7.),
                        text("Output").size(10).color(c.muted),
                        swatch(c.muted, 7.),
                        text("Cache write").size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(format!(
                            "Est. ${:.2} API · ${:.2} saved",
                            finite_non_neg(win.estimated_api_usd),
                            finite_non_neg(win.cache_savings_usd)
                        ))
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.positive),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                ]
                .spacing(6)
                .into()
            };

            let burn_viz_switcher = appearance::chart_switcher(
                &[
                    (trogdor::model::TimeSeriesViz::Bars, "Bars"),
                    (trogdor::model::TimeSeriesViz::Area, "Area"),
                    (trogdor::model::TimeSeriesViz::Lollipop, "Lollipop"),
                ],
                self.charts.usage_burn,
                Message::UsageBurnViz,
                c,
            );

            panel(
                column![
                    header_bar,
                    tf_row,
                    totals,
                    row![
                        text(chart_heading).size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(series_summary)
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                        burn_viz_switcher,
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                    burn_plot,
                    row![
                        Space::new().width(50),
                        text(x_left).size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(x_mid).size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(x_right).size(10).color(c.muted)
                    ],
                    bottom_strip,
                ]
                .spacing(7),
                c,
            )
            .height(Fill)
        } else {
            let mv = models_proj
                .as_ref()
                .expect("models_value computed for Routing tab");
            let tf_upper = tf.short_label().to_uppercase();
            let models_viz_switcher = appearance::chart_switcher(
                &[
                    (trogdor::model::ModelMixViz::Bars, "Bars"),
                    (trogdor::model::ModelMixViz::Donut, "Donut"),
                    (trogdor::model::ModelMixViz::Share, "Share"),
                ],
                self.charts.usage_models,
                Message::UsageModelsViz,
                c,
            );

            let models_header = row![
                text(format!("TOP MODELS · {}", tf.title().to_uppercase()))
                    .size(10)
                    .color(c.muted),
                text(format!("· {} active", mv.active_model_count))
                    .size(10)
                    .font(Font::MONOSPACE)
                    .color(c.muted),
                Space::new().width(Fill),
                models_viz_switcher,
            ]
            .spacing(6)
            .align_y(Alignment::Center);

            let models_visual: Element<'_, Message> = if mv.models.is_empty() {
                let mut empty_col = column![
                    text(format!(
                        "No model usage reported in {}.",
                        tf.title().to_lowercase()
                    ))
                    .size(13)
                    .font(appearance::font_semibold()),
                ]
                .spacing(6)
                .align_x(Alignment::Center);
                if let Some((next_tf, count, tok)) = m.nearest_nonempty_models_window(tf) {
                    empty_col = empty_col
                        .push(
                            text(format!(
                                "{count} {} ({} tokens) recorded in {}",
                                if count == 1 { "model" } else { "models" },
                                amount(tok),
                                next_tf.title().to_lowercase()
                            ))
                            .size(11)
                            .color(c.muted),
                        )
                        .push(
                            button(
                                text(format!("Switch to {}", next_tf.short_label()))
                                    .size(11)
                                    .font(appearance::font_semibold()),
                            )
                            .padding([6, 12])
                            .style(secondary)
                            .on_press(Message::UsageTimeframe(next_tf)),
                        );
                }
                container(sub_card(empty_col, c))
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill)
                    .into()
            } else {
                match self.charts.usage_models {
                    trogdor::model::ModelMixViz::Donut => {
                        let donut_segments: Vec<(Color, f32)> = mv
                            .models
                            .iter()
                            .map(|row| (charts::model_slot_color(row.slot, c), row.share as f32))
                            .collect();
                        let donut = container(
                            stack![
                                shader(charts::DonutChart {
                                    segments: donut_segments,
                                    theme: self.theme,
                                    colors: c,
                                })
                                .width(146)
                                .height(146),
                                container(
                                    column![
                                        text(amount(mv.total_5h_tokens))
                                            .size(18)
                                            .font(Font::MONOSPACE),
                                        text(format!("{} tokens", tf.short_label()))
                                            .size(10)
                                            .color(c.muted),
                                    ]
                                    .align_x(Alignment::Center)
                                    .spacing(1),
                                )
                                .width(146)
                                .height(146)
                                .center_x(146)
                                .center_y(146),
                            ]
                            .width(146)
                            .height(146),
                        )
                        .width(156)
                        .center_x(156);

                        let mut model_rows = column![].spacing(6).width(Fill);
                        for row_data in &mv.models {
                            let slot_col = charts::model_slot_color(row_data.slot, c);
                            let (pricing_tag, tag_col) = match row_data.pricing {
                                ModelPricing::Priced => ("Priced", c.muted),
                                ModelPricing::LocalFree => ("Local $0", c.positive),
                                ModelPricing::Unpriced => ("Unpriced", c.accent),
                            };
                            let pct_str = format!("{:.0}%", row_data.share * 100.0);
                            model_rows = model_rows.push(
                                column![
                                    row![
                                        swatch(slot_col, 8.),
                                        hint(compact(&row_data.name, 34), row_data.name.clone(), c),
                                        Space::new().width(Fill),
                                        text(pricing_tag).size(10).color(tag_col),
                                        text(format!("{} · {pct_str}", amount(row_data.tokens)))
                                            .size(11)
                                            .font(Font::MONOSPACE),
                                    ]
                                    .spacing(6)
                                    .align_y(Alignment::Center),
                                    row![
                                        charts::rank_bar(
                                            row_data.bar_ratio as f32,
                                            slot_col,
                                            true,
                                            5.,
                                            c,
                                        ),
                                        text(format!(
                                            "{} {}",
                                            row_data.turns,
                                            if row_data.turns == 1 { "turn" } else { "turns" }
                                        ))
                                        .size(10)
                                        .font(Font::MONOSPACE)
                                        .color(c.muted)
                                        .width(56)
                                        .align_x(Alignment::End),
                                    ]
                                    .spacing(8)
                                    .align_y(Alignment::Center),
                                ]
                                .spacing(3),
                            );
                        }
                        row![donut, model_rows]
                            .spacing(14)
                            .align_y(Alignment::Center)
                            .height(Fill)
                            .into()
                    }
                    trogdor::model::ModelMixViz::Bars => {
                        let mut bars_col = column![].spacing(8).width(Fill);
                        for row_data in &mv.models {
                            let slot_col = charts::model_slot_color(row_data.slot, c);
                            let (pricing_tag, tag_col) = match row_data.pricing {
                                ModelPricing::Priced => ("Priced", c.muted),
                                ModelPricing::LocalFree => ("Local $0", c.positive),
                                ModelPricing::Unpriced => ("Unpriced", c.accent),
                            };
                            let avg_turn = row_data.tokens / row_data.turns.max(1);
                            bars_col = bars_col.push(
                                column![
                                    row![
                                        swatch(slot_col, 8.),
                                        hint(compact(&row_data.name, 44), row_data.name.clone(), c),
                                        Space::new().width(Fill),
                                        text(pricing_tag).size(10).color(tag_col),
                                        text(format!(
                                            "{} · {:.0}% · {}t ({}/t)",
                                            amount(row_data.tokens),
                                            row_data.share * 100.0,
                                            row_data.turns,
                                            amount(avg_turn)
                                        ))
                                        .size(11)
                                        .font(Font::MONOSPACE),
                                    ]
                                    .spacing(6)
                                    .align_y(Alignment::Center),
                                    charts::rank_bar(
                                        row_data.bar_ratio as f32,
                                        slot_col,
                                        true,
                                        8.,
                                        c,
                                    ),
                                ]
                                .spacing(4),
                            );
                        }
                        container(bars_col)
                            .width(Fill)
                            .height(Fill)
                            .center_y(Fill)
                            .into()
                    }
                    trogdor::model::ModelMixViz::Share => {
                        let segs: Vec<(Color, f32, String)> = mv
                            .models
                            .iter()
                            .map(|row_data| {
                                (
                                    charts::model_slot_color(row_data.slot, c),
                                    row_data.share as f32,
                                    format!(
                                        "{} · {} ({:.0}%) · {} {}",
                                        compact(&row_data.name, 48),
                                        amount(row_data.tokens),
                                        row_data.share * 100.0,
                                        row_data.turns,
                                        if row_data.turns == 1 { "turn" } else { "turns" }
                                    ),
                                )
                            })
                            .collect();
                        let mut grid = column![charts::stacked_bar_titled(&segs, 22., c)]
                            .spacing(10)
                            .width(Fill);
                        for pair in mv.models.chunks(2) {
                            let mut line = row![].spacing(8).width(Fill);
                            for row_data in pair {
                                let slot_col = charts::model_slot_color(row_data.slot, c);
                                let avg_turn = row_data.tokens / row_data.turns.max(1);
                                let chip = appearance::well_box(
                                    column![
                                        row![
                                            swatch(slot_col, 8.),
                                            hint(
                                                compact(&row_data.name, 26),
                                                row_data.name.clone(),
                                                c,
                                            ),
                                            Space::new().width(Fill),
                                            text(format!("{:.0}%", row_data.share * 100.0))
                                                .size(12)
                                                .font(appearance::font_mono_bold()),
                                        ]
                                        .spacing(6)
                                        .align_y(Alignment::Center),
                                        text(format!(
                                            "{} · {} {} · {}/t",
                                            amount(row_data.tokens),
                                            row_data.turns,
                                            if row_data.turns == 1 { "turn" } else { "turns" },
                                            amount(avg_turn)
                                        ))
                                        .size(10)
                                        .font(Font::MONOSPACE)
                                        .color(c.muted),
                                    ]
                                    .spacing(3),
                                    c,
                                )
                                .width(Length::FillPortion(1));
                                line = line.push(chip);
                            }
                            if pair.len() == 1 {
                                line = line.push(Space::new().width(Length::FillPortion(1)));
                            }
                            grid = grid.push(line);
                        }
                        container(grid)
                            .width(Fill)
                            .height(Fill)
                            .center_y(Fill)
                            .into()
                    }
                }
            };

            let mut value_card_col = column![
                row![
                    text(format!(
                        "{tf_upper} COMPARATIVE VALUE · NET API VS CACHE SAVED"
                    ))
                    .size(10)
                    .color(c.muted),
                    Space::new().width(Fill),
                    text(format!("Gross ${:.2}", mv.gross_uncached_5h))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(c.ink),
                ],
                charts::stacked_bar(
                    &[
                        (c.accent, mv.net_share as f32),
                        (c.positive, mv.savings_share as f32),
                    ],
                    10.,
                    c,
                ),
                row![
                    swatch(c.accent, 8.),
                    text(format!(
                        "API equiv ${:.2} ({:.0}%)",
                        mv.estimated_api_5h,
                        mv.net_share * 100.0
                    ))
                    .size(11)
                    .font(Font::MONOSPACE),
                    Space::new().width(Fill),
                    swatch(c.positive, 8.),
                    text(format!(
                        "Cache saved ${:.2} ({:.0}%)",
                        mv.cache_savings_5h,
                        mv.savings_share * 100.0
                    ))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(c.positive),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(6);
            if let Some(cov) = mv.pricing_coverage {
                value_card_col = value_card_col.push(
                    column![
                        row![
                            text(format!("{tf_upper} PRICING COVERAGE"))
                                .size(10)
                                .color(c.muted),
                            Space::new().width(Fill),
                            text(format!(
                                "{:.0}% · {} of {} tokens",
                                cov * 100.0,
                                amount(mv.priced_tokens_7d),
                                amount(mv.tokens_7d)
                            ))
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                        ],
                        charts::rank_bar(cov as f32, c.accent, true, 5., c),
                    ]
                    .spacing(3),
                );
            }
            let value_card = sub_card(value_card_col, c).width(Fill);

            panel(
                column![header_bar, tf_row, models_header, models_visual, value_card,].spacing(8),
                c,
            )
            .height(Fill)
        };

        let tokens_active = self.usage_detail != Detail::Routing;
        let toggle = appearance::segmented_track(
            row![
                button(
                    text("Tokens")
                        .size(13)
                        .font(if tokens_active {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        })
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([7, 10])
                .width(Length::FillPortion(1))
                .style(appearance::segment_button(tokens_active))
                .on_press(Message::UsageDetail(Detail::Usage)),
                button(
                    text("Models & value")
                        .size(13)
                        .font(if !tokens_active {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        })
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([7, 10])
                .width(Length::FillPortion(1))
                .style(appearance::segment_button(!tokens_active))
                .on_press(Message::UsageDetail(Detail::Routing))
            ]
            .spacing(3),
            c,
        )
        .width(Fill);

        let mut detail = column![toggle].spacing(10);
        if self.usage_detail != Detail::Routing {
            let fire_intensity = if pace_fresh {
                self.fire.intensity(pace_velocity)
            } else {
                0.
            };
            let fire_time = if self.motion { self.elapsed } else { 2.7 };
            let stage = fire_stage_name(fire_intensity, pace_fresh);
            let stage_color = if pace_fresh && fire_intensity > 0.01 {
                c.accent
            } else {
                c.muted
            };
            let stage_pill = appearance::pill(
                stage,
                stage_color,
                appearance::mix(c.surface, stage_color, 0.14),
                appearance::mix(c.border_subtle, stage_color, 0.45),
            );
            let pace_overlay = container(
                column![
                    row![
                        appearance::kicker("15-min pace", c),
                        Space::new().width(Fill),
                        stage_pill,
                        button(
                            text("Full screen")
                                .size(10)
                                .font(appearance::font_semibold())
                        )
                        .padding([3, 8])
                        .style(secondary)
                        .on_press(Message::FlameFullscreen(true)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    row![
                        text(if pace_fresh {
                            rate(pace_velocity)
                        } else {
                            "—".into()
                        })
                        .size(30)
                        .font(appearance::font_mono_bold()),
                        text("tok/m").size(11).color(c.muted)
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                    Space::new().height(Fill),
                    text(if pace_fresh {
                        format!("{pace_tps:.1} tok/s · 5m avg")
                    } else {
                        "Stale · refresh needed".into()
                    })
                    .size(11)
                    .color(c.muted),
                    text(if self.flame_wind.is_active() {
                        format!("Wind · {}", self.flame_wind.short_summary())
                    } else {
                        format!(
                            "Active {} · 5h {}",
                            m.last_activity.map_or("None".into(), |t| age(t, now)),
                            amount(m.tokens_5h)
                        )
                    })
                    .size(10)
                    .color(c.muted),
                ]
                .spacing(4),
            )
            .padding(11)
            .width(Fill)
            .height(122);
            let hearth_bg = if self.theme == DesktopTheme::Paper {
                c.raised
            } else {
                c.well
            };
            // Render a calm static warm ember glow at idle (frozen = true, 0 extra idle CPU ticks)
            // so the Burninator hearth feels alive even before the first token burns.
            let display_intensity = if fire_intensity > 0.01 {
                fire_intensity
            } else {
                0.24
            };
            let display_frozen =
                fire_intensity <= 0.01 || !self.motion || self.args.capture.is_some();
            let pace_card = container(
                stack![
                    shader(
                        flame::Flame::hearth(
                            fire_time,
                            display_intensity,
                            self.theme,
                            display_frozen,
                        )
                        .with_wind(self.flame_wind)
                        .with_capture_stick(self.args.capture_stick)
                        .with_streak_tier(self.active_streak_tier()),
                    )
                    .width(Fill)
                    .height(122),
                    pace_overlay,
                ]
                .width(Fill)
                .height(122),
            )
            .clip(true)
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(hearth_bg.into()),
                border: Border {
                    width: 1.,
                    color: c.border_subtle,
                    radius: 10.into(),
                },
                ..Default::default()
            });

            let (delta_label, delta_color) = change_opt(win.tokens, win.previous_tokens, c);
            let tf_upper = tf.short_label().to_uppercase();
            let activity_strip = sub_card(
                column![
                    appearance::kicker(format!("{} session activity", tf.short_label()), c),
                    row![
                        column![
                            text(win.turns.to_string())
                                .size(16)
                                .font(appearance::font_mono_bold()),
                            text(if win.turns == 1 { "event" } else { "events" })
                                .size(10)
                                .color(c.muted),
                        ]
                        .width(Length::FillPortion(1)),
                        column![
                            text(win.sessions.to_string())
                                .size(16)
                                .font(appearance::font_mono_bold()),
                            text(if win.sessions == 1 {
                                "session"
                            } else {
                                "sessions"
                            })
                            .size(10)
                            .color(c.muted),
                        ]
                        .width(Length::FillPortion(1)),
                        column![
                            text(delta_label.replace(" vs prior", ""))
                                .size(13)
                                .font(appearance::font_mono_bold())
                                .color(delta_color),
                            text(format!("vs prior {}", tf.short_label()))
                                .size(10)
                                .color(c.muted),
                        ]
                        .align_x(Alignment::End)
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(6),
                c,
            );

            detail = detail
                .push(pace_card)
                .push(self.composition_window(&win.composition, &tf_upper, c))
                .push(activity_strip);
        } else {
            let mv = models_proj
                .as_ref()
                .expect("models_value computed for Routing tab");
            let tf_short = tf.short_label();
            let value_pair = row![
                sub_card(
                    column![
                        appearance::kicker(format!("API equiv · {tf_short}"), c),
                        text(format!("${:.2}", mv.estimated_api_5h))
                            .size(21)
                            .font(appearance::font_mono_bold()),
                    ]
                    .spacing(3),
                    c,
                )
                .width(Length::FillPortion(1)),
                sub_card(
                    column![
                        appearance::kicker(format!("Cache saved · {tf_short}"), c),
                        text(format!("${:.2}", mv.cache_savings_5h))
                            .size(21)
                            .font(appearance::font_mono_bold())
                            .color(c.positive),
                    ]
                    .spacing(3),
                    c,
                )
                .width(Length::FillPortion(1)),
            ]
            .spacing(8);

            let week_card = sub_card(
                row![
                    column![
                        appearance::kicker("API equiv · 7 days", c),
                        text(format!("${:.2}", mv.estimated_api_7d))
                            .size(22)
                            .font(appearance::font_mono_bold()),
                    ]
                    .spacing(3)
                    .width(Fill),
                    column![
                        appearance::kicker("Cache hit", c),
                        text(mv.cache_hit_pct.map_or("—".into(), |v| format!("{v:.0}%")))
                            .size(19)
                            .font(appearance::font_mono_bold())
                            .color(c.positive),
                    ]
                    .align_x(Alignment::End)
                    .spacing(3),
                ]
                .align_y(Alignment::Center),
                c,
            )
            .width(Fill);

            let t = &win.composition;
            let mix_card = sub_card(
                column![
                    row![
                        appearance::kicker(format!("Token mix · {tf_short}"), c),
                        Space::new().width(Fill),
                        text(amount(t.total()))
                            .size(11)
                            .font(appearance::font_mono_bold()),
                    ],
                    charts::stacked_bar(
                        &[
                            (c.positive, t.cache_read as f32),
                            (c.accent, t.input as f32),
                            (charts::model_slot_color(2, c), t.output as f32),
                            (c.muted, t.cache_write as f32),
                        ],
                        8.,
                        c,
                    ),
                    row![
                        text(format!("Cache rd {}", amount(t.cache_read)))
                            .size(10)
                            .font(appearance::font_semibold())
                            .color(c.positive),
                        Space::new().width(Fill),
                        text(format!("In {} · Out {}", amount(t.input), amount(t.output)))
                            .size(10)
                            .color(c.muted),
                    ],
                ]
                .spacing(6),
                c,
            )
            .width(Fill);

            let multiplier = if mv.estimated_api_5h > 0.01 && mv.gross_uncached_5h.is_finite() {
                let ratio = mv.gross_uncached_5h / mv.estimated_api_5h;
                if !ratio.is_finite() || ratio < 0.0 {
                    "—".into()
                } else if ratio > 999.0 {
                    ">999×".into()
                } else {
                    format!("{ratio:.1}×")
                }
            } else {
                "—".into()
            };
            let efficiency_card = sub_card(
                column![
                    row![
                        appearance::kicker(format!("Cache leverage · {tf_short}"), c),
                        Space::new().width(Fill),
                        text(format!("{} active", mv.models.len()))
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                    ],
                    row![
                        column![
                            text(multiplier)
                                .size(22)
                                .font(appearance::font_mono_bold())
                                .color(c.positive),
                            text("effective value").size(10).color(c.muted),
                        ]
                        .width(Length::FillPortion(1)),
                        column![
                            text(format!("${:.2}", mv.gross_uncached_5h))
                                .size(16)
                                .font(appearance::font_mono_bold()),
                            text(format!("{:.0}% saved via cache", mv.savings_share * 100.0))
                                .size(10)
                                .color(c.muted),
                        ]
                        .align_x(Alignment::End)
                        .width(Length::FillPortion(1)),
                    ]
                    .align_y(Alignment::Center),
                ]
                .spacing(6),
                c,
            )
            .width(Fill);

            detail = detail
                .push(value_pair)
                .push(week_card)
                .push(mix_card)
                .push(efficiency_card);
            if mv
                .models
                .iter()
                .any(|row| matches!(row.pricing, ModelPricing::Unpriced))
            {
                detail = detail.push(
                    text("Unpriced models are excluded from USD estimates.")
                        .size(10)
                        .color(c.muted),
                );
            }
        }
        let unassigned: u64 = s
            .providers
            .iter()
            .filter(|p| selected_provider == "All providers" || p.harness == selected_provider)
            .map(|p| p.unassigned_tokens_24h)
            .fold(0u64, u64::saturating_add);
        if unassigned > 0 {
            detail = detail.push(Space::new().height(Fill)).push(
                text(format!(
                    "{} tokens / 24h have no confirmed account owner; counted once in provider totals.",
                    amount(unassigned)
                ))
                .size(10)
                .color(c.muted),
            );
        }
        row![main, panel(detail, c).width(308).height(Fill)]
            .spacing(14)
            .height(Fill)
            .into()
    }
    fn composition_window<'a>(
        &self,
        t: &trogdor::analytics::Tokens,
        window_tag: &str,
        c: Colors,
    ) -> Element<'a, Message> {
        let total = t.total();
        let out_color = charts::model_slot_color(2, c);
        let items = [
            ("Cache read", t.cache_read, c.positive),
            ("Input", t.input, c.accent),
            ("Output", t.output, out_color),
            ("Cache write", t.cache_write, c.muted),
        ];
        let mut col = column![
            row![
                text(format!("TOKEN MIX · {window_tag}"))
                    .size(10)
                    .color(c.muted),
                Space::new().width(Fill),
                text(format!("{} tokens", amount(total)))
                    .size(10)
                    .font(Font::MONOSPACE)
                    .color(c.muted),
            ],
            charts::stacked_bar(
                &[
                    (c.positive, t.cache_read as f32),
                    (c.accent, t.input as f32),
                    (out_color, t.output as f32),
                    (c.muted, t.cache_write as f32),
                ],
                9.,
                c,
            ),
        ]
        .spacing(5);
        for (label, n, tone) in items {
            let pct = if total > 0 {
                format!("{:.0}%", n as f64 / total as f64 * 100.0)
            } else {
                "—".into()
            };
            col = col.push(
                row![
                    swatch(tone, 8.),
                    text(label).size(11).width(Fill),
                    text(pct)
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted)
                        .width(34),
                    text(amount(n)).size(11).font(Font::MONOSPACE).width(48)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        col.push(
            row![
                sub_card(
                    text(format!(
                        "Cache hit {}",
                        t.cache_hit().map_or("—".into(), |v| format!("{v:.0}%"))
                    ))
                    .size(11)
                    .font(appearance::font_mono_bold())
                    .color(c.positive),
                    c,
                )
                .width(Length::Shrink)
                .padding([4, 9]),
                Space::new().width(Fill),
                appearance::tip(
                    sub_card(
                        text(format!("Reasoning {}", amount(t.reasoning)))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                        c,
                    )
                    .width(Length::Shrink)
                    .padding([4, 9]),
                    "Reasoning tokens are included inside Output tokens.",
                    tooltip::Position::Top,
                    c,
                ),
            ]
            .align_y(Alignment::Center),
        )
        .into()
    }
    fn crew_routing<'a>(
        &'a self,
        _s: Option<&'a crew::Snapshot>,
        c: Colors,
    ) -> Element<'a, Message> {
        self.unified_routing_view(c)
    }
    #[allow(dead_code)]
    fn legacy_crew_routing<'a>(
        &'a self,
        s: Option<&'a crew::Snapshot>,
        c: Colors,
    ) -> Element<'a, Message> {
        let mut left = column![
            row![
                column![
                    text("Crew compatibility mode")
                        .size(21)
                        .font(appearance::font_semibold()),
                    text("Trogdor monitors this setup read-only — Crew owns selection, failover, credentials, and shared context.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(3)
                .width(Fill),
                appearance::status_pill(
                    if self.crew_availability.running == Some(true) {
                        "Crew active"
                    } else {
                        "Crew standby"
                    },
                    if self.crew_availability.running == Some(true) {
                        c.positive
                    } else {
                        c.warning
                    },
                    c,
                ),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            appearance::kicker("Provider routing strategies", c),
        ]
        .spacing(12);

        let filtered: Vec<_> = s
            .into_iter()
            .flat_map(|snapshot| &snapshot.providers)
            .filter(|p| self.usage_provider == "All providers" || p.harness == self.usage_provider)
            .take(8)
            .collect();

        if filtered.is_empty() {
            left = left.push(appearance::sub_card(
                column![
                    text("No Crew providers reported yet")
                        .size(15)
                        .font(appearance::font_semibold()),
                    text("Refresh once Crew writes its local inventory, or switch Crew mode OFF to manage private Trogdor accounts.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(4),
                c,
            ));
        } else {
            for pair in filtered.chunks(2) {
                let mut r = row![].spacing(10);
                for p in pair {
                    let pc = appearance::provider_colors(&p.harness, c);
                    let strategies: BTreeSet<_> = s
                        .into_iter()
                        .flat_map(|snapshot| &snapshot.accounts)
                        .filter(|a| a.harness == p.harness)
                        .map(|a| a.strategy.replace('_', " "))
                        .collect();
                    let strat_label = if strategies.is_empty() {
                        "Crew default".into()
                    } else {
                        strategies.into_iter().collect::<Vec<_>>().join(" / ")
                    };
                    let accts = s
                        .into_iter()
                        .flat_map(|snapshot| &snapshot.accounts)
                        .filter(|a| a.harness == p.harness)
                        .count();
                    let card = appearance::rail_card(
                        column![
                            row![
                                text(compact(appearance::provider_name(&p.harness), 22))
                                    .size(14)
                                    .font(appearance::font_semibold())
                                    .color(pc.accent)
                                    .width(Fill),
                                text(format!(
                                    "{accts} {}",
                                    if accts == 1 { "acct" } else { "accts" }
                                ))
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(c.muted),
                            ]
                            .align_y(Alignment::Center),
                            text(compact(&strat_label, 34)).size(12).color(c.ink),
                        ]
                        .spacing(5),
                        pc.accent,
                        pc,
                    )
                    .height(64)
                    .width(Length::FillPortion(1));
                    r = r.push(card);
                }
                if pair.len() == 1 {
                    r = r.push(Space::new().width(Length::FillPortion(1)));
                }
                left = left.push(r);
            }
        }
        let crew_criteria = trogdor::routing::active_criteria(&self.effective_policy(), true);
        left = left
            .push(Space::new().height(Fill))
            .push(super::views::routing_signals_well(&crew_criteria, c));

        let mode_ref = appearance::sub_card(
            column![
                appearance::kicker("Mode reference", c),
                column![
                    text("Crew mode (ON)")
                        .size(12)
                        .font(appearance::font_semibold())
                        .color(c.accent),
                    text("Read-only dashboard & telemetry. Crew manages credentials and switching.")
                        .size(11)
                        .color(c.muted),
                ]
                .spacing(2),
                appearance::divider(c),
                column![
                    text("Trogdor mode (OFF)")
                        .size(12)
                        .font(appearance::font_semibold())
                        .color(c.ink),
                    text("Private isolated profiles, custom thresholds, and managed context handoffs.")
                        .size(11)
                        .color(c.muted),
                ]
                .spacing(2),
            ]
            .spacing(8),
            c,
        );

        let right = column![
            self.routing_controls(false),
            Space::new().height(Fill),
            mode_ref,
        ]
        .spacing(12);
        row![
            panel(left, c).height(Fill),
            panel(right, c).width(316).height(Fill)
        ]
        .spacing(14)
        .height(Fill)
        .into()
    }
    pub(super) fn crew_history_body<'a>(
        &'a self,
        s: &'a crew::Snapshot,
        c: Colors,
    ) -> Element<'a, Message> {
        let range = page_range(self.event_page, s.handoffs.len(), 3);
        let page = range.start / 3;
        let mut list = column![
            row![
                super::views::handoff_safeguard_strip(None, c),
                Space::new().width(Fill),
                appearance::pill(
                    format!("{} recorded", s.handoffs.len()),
                    c.muted,
                    c.raised,
                    c.border_subtle,
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(8);
        for h in s.handoffs.iter().skip(range.start).take(range.len()) {
            let status_col = if h.status.to_lowercase().contains("fail")
                || h.status.to_lowercase().contains("error")
            {
                c.negative
            } else {
                c.positive
            };
            let from_label = if h.from.is_empty() {
                "Unassigned".into()
            } else {
                compact(&h.from, 28)
            };
            let to_label = if h.to.is_empty() {
                "Unassigned".into()
            } else {
                compact(&h.to, 28)
            };
            list = list.push(
                appearance::rail_card(
                    column![
                        row![
                            text(format!("{from_label} → {to_label}"))
                                .size(14)
                                .font(appearance::font_semibold()),
                            Space::new().width(Fill),
                            appearance::status_pill(compact(&h.status, 24), status_col, c),
                            text(age(h.at, now_ms()))
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(c.muted)
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        hint(compact(&h.reason, 96), &h.reason, c),
                        text(format!("Resume: {}", compact(&h.resume_mode, 32)))
                            .size(11)
                            .color(c.muted)
                    ]
                    .spacing(4),
                    status_col,
                    c,
                )
                .height(70),
            );
        }
        if s.handoffs.is_empty() {
            let step_chip = |num: &'static str, label: &'static str| {
                appearance::well_box(
                    row![
                        text(num)
                            .size(11)
                            .font(appearance::font_mono_bold())
                            .color(c.accent),
                        text(label).size(11).color(c.ink),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                    c,
                )
                .padding([5, 9])
                .width(Length::Shrink)
            };
            let empty_card = appearance::sub_card(
                column![
                    text("No Crew handoffs recorded yet")
                        .size(17)
                        .font(appearance::font_semibold()),
                    text("When Crew rotates an active session to another account, the transition and resume summary appear here.")
                        .size(12)
                        .color(c.muted),
                    row![
                        step_chip("1", "Hit limit"),
                        text("→").size(12).color(c.muted),
                        step_chip("2", "Save context"),
                        text("→").size(12).color(c.muted),
                        step_chip("3", "Continue seamlessly"),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    button(
                        text("Open Continue")
                            .size(12)
                            .font(appearance::font_semibold())
                    )
                    .padding([8, 14])
                    .style(appearance::primary)
                    .on_press(Message::OpenChat),
                ]
                .spacing(12),
                c,
            )
            .padding(20)
            .max_width(540);
            list = list.push(
                container(empty_card)
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill),
            );
        } else {
            list = list.push(Space::new().height(Fill));
        }
        if s.handoffs.len() > 3 {
            list = list.push(super::views::pager_for_monitor(
                page,
                s.handoffs.len(),
                3,
                Message::EventsPage,
                c,
            ));
        }
        list.height(Fill).into()
    }
}
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests {
    use super::*;
    fn metrics(now: i64, tokens_24h: u64, velocity: f64) -> Metrics {
        Metrics {
            observed_at: now,
            tokens_24h,
            tokens_7d: tokens_24h,
            velocity,
            minute_burn: vec![10; 60],
            daily_burn: vec![tokens_24h / 7; 7],
            last_activity: (tokens_24h > 0).then_some(now - 1000),
            ..Default::default()
        }
    }
    #[test]
    fn standalone_usage_plumbs_crew_inventory_and_disambiguates_owners_without_zeroing_freshness() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("proof.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;
        let now = now_ms();
        let crew_snap = crew::Snapshot {
            observed_at: now,
            accounts: vec![
                crew::Account {
                    key: "codex:work".into(),
                    id: "work".into(),
                    harness: "codex".into(),
                    metrics: metrics(now, 500, 120.),
                    coverage: "Local logs".into(),
                    ..Default::default()
                },
                crew::Account {
                    key: "antigravity:antigravity-local".into(),
                    id: "antigravity-local".into(),
                    harness: "antigravity".into(),
                    metrics: metrics(now, 800, 200.),
                    coverage: "Local logs".into(),
                    ..Default::default()
                },
            ],
            providers: vec![
                crew::ProviderUsage {
                    harness: "codex".into(),
                    accounts: 1,
                    metrics: metrics(now, 500, 120.),
                    coverage: "Local session logs".into(),
                    ..Default::default()
                },
                crew::ProviderUsage {
                    harness: "antigravity".into(),
                    accounts: 1,
                    metrics: metrics(now, 800, 200.),
                    coverage: "Local session logs".into(),
                    ..Default::default()
                },
            ],
            metrics: metrics(now, 1300, 320.),
            source_files: 12,
            ..Default::default()
        };
        // Standalone private inventory has an imported account with no local logs yet (observed_at == 0).
        let empty_private = crew::Snapshot {
            observed_at: now,
            accounts: vec![crew::Account {
                key: "codex:work".into(),
                id: "work".into(),
                harness: "codex".into(),
                metrics: Metrics::default(),
                coverage: "Private profile logs".into(),
                ..Default::default()
            }],
            providers: vec![crew::ProviderUsage {
                harness: "codex".into(),
                accounts: 1,
                metrics: Metrics::default(),
                coverage: "No local activity observed".into(),
                ..Default::default()
            }],
            metrics: Metrics::default(),
            ..Default::default()
        };
        let _ = app.update(Message::InventoryLoaded(true, Ok(crew_snap), None));
        let _ = app.update(Message::StandaloneUsage(app.mode_epoch, Ok(empty_private)));
        let usage = app.usage_snapshot().expect("unified usage snapshot");
        assert_eq!(usage.metrics.tokens_24h, 1300);
        assert_eq!(usage.metrics.observed_at, now);
        assert!(usage.metrics.fresh(now));
        assert_eq!(usage.providers.len(), 2);
        assert!((app.live_burn() - 320.).abs() < 1e-6);
        let keys: Vec<_> = usage.accounts.iter().map(|a| a.key.as_str()).collect();
        assert!(keys.contains(&"crew:codex:work"));
        assert!(keys.contains(&"private:codex:work"));
        assert!(keys.contains(&"antigravity:antigravity-local"));
        // Removed accounts are excluded from Usage account selection.
        app.removed_accounts.insert("private:codex:work".into());
        let filtered = app.usage_snapshot().unwrap();
        assert!(
            !filtered
                .accounts
                .iter()
                .any(|a| a.key == "private:codex:work")
        );
    }
    #[test]
    fn demo_mode_live_burn_uses_demo_snapshot_without_local_logs() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("demo")).unwrap();
        service::seed_demo(&store).unwrap();
        let mut args = Args::try_parse_from([
            "trogdor-desktop",
            "--data-dir",
            dir.path().join("demo").to_str().unwrap(),
            "--demo",
        ])
        .unwrap();
        args.capture = Some(dir.path().join("demo.png"));
        let mut app = App::new(store.clone(), args).0;
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());
        app.private_inventory = Some(crew::Snapshot::default());
        assert!(app.live_burn() > 0.);
    }
}
