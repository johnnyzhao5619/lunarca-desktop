//! 本地日程的重复规则与展开（PRD-24-004/018，TDD-20 §2.1）。纯计算，不碰 I/O；
//! 日期一律是日程时区里的本地日期，墙钟换算 UTC 由调用方按发生日期再做。
use chrono::{Datelike, Days, Months, NaiveDate, Weekday};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::parse_date;

const MAX_INTERVAL: u16 = 99;
const MAX_COUNT: u16 = 999;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Frequency {
    Daily,
    Weekly,
    Monthly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MonthlyBy {
    /// 与首次同一日；当月没有这一天就跳过该月（RFC 5545）。
    Day,
    /// 与首次同为当月第 n 个该星期几，n 取 1–4。
    Weekday,
    /// 当月最后一个与首次相同的星期几。
    LastWeekday,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub(crate) struct Recurrence {
    pub(super) frequency: Frequency,
    pub(super) interval: u16,
    /// 每周重复的星期，0 = 周一，严格升序；空 = 首次所在的星期（RFC 5545）。仅每周可非空。
    pub(super) weekdays: Vec<u8>,
    /// 仅每月必填。
    pub(super) monthly: Option<MonthlyBy>,
    /// 最后一天（含）。与 `count` 至多其一。
    pub(super) until: Option<String>,
    pub(super) count: Option<u16>,
}

#[derive(Serialize, Type)]
pub(crate) struct RepeatPreview {
    /// 首次的星期，0 = 周一。
    weekday: u8,
    /// 首次是当月第几个该星期几；第 5 个时为空，只能选「最后一个」。
    nth: Option<u8>,
    /// 首次是否为当月最后一个该星期几。
    last: bool,
    /// 自 `from` 起接下来的几次；规则无效或已结束时为空。
    dates: Vec<String>,
}

impl Recurrence {
    pub(super) fn every(frequency: Frequency, weekdays: Vec<u8>) -> Self {
        Self {
            frequency,
            interval: 1,
            weekdays,
            monthly: (frequency == Frequency::Monthly).then_some(MonthlyBy::Day),
            until: None,
            count: None,
        }
    }

    pub(super) fn valid(&self, start: NaiveDate) -> bool {
        let weekdays = match self.frequency {
            Frequency::Weekly => {
                self.weekdays.iter().all(|d| *d < 7)
                    && self.weekdays.windows(2).all(|w| w[0] < w[1])
            }
            _ => self.weekdays.is_empty(),
        };
        let monthly = match (self.frequency, self.monthly) {
            (Frequency::Monthly, Some(MonthlyBy::Day)) => true,
            (Frequency::Monthly, Some(MonthlyBy::Weekday)) => nth(start).is_some(),
            (Frequency::Monthly, Some(MonthlyBy::LastWeekday)) => is_last(start),
            (Frequency::Monthly, None) => false,
            (_, by) => by.is_none(),
        };
        let end = match (&self.until, self.count) {
            (Some(_), Some(_)) => false,
            (Some(until), None) => parse_date(until).is_ok_and(|until| until >= start),
            (None, Some(count)) => (1..=MAX_COUNT).contains(&count),
            (None, None) => true,
        };
        // 形状合法之后才枚举；至少要发生一次，否则存下的是一条看不见的日程。
        (1..=MAX_INTERVAL).contains(&self.interval)
            && weekdays
            && monthly
            && end
            && self.dates(start).next().is_some()
    }

    /// 整个系列（首次为 `start`）平移 `days` 天后的规则：显式星期跟着轮转，结束日同移。
    /// 隔周以上且有星期跨过周一时，平移后的周期对不上原来的那些天，返回空。
    pub(super) fn shifted(&self, start: NaiveDate, days: i64) -> Option<Self> {
        let week = |day: u8| (i64::from(day) + days).div_euclid(7);
        let first = start.weekday().num_days_from_monday() as u8;
        if self.interval > 1 && self.weekdays.iter().any(|d| week(*d) != week(first)) {
            return None;
        }
        let mut weekdays: Vec<u8> = self
            .weekdays
            .iter()
            .map(|d| (i64::from(*d) + days).rem_euclid(7) as u8)
            .collect();
        weekdays.sort_unstable();
        let until = match self.until() {
            Some(until) => Some(super::date_key(
                until.checked_add_signed(chrono::Duration::days(days))?,
            )),
            None => None,
        };
        Some(Self {
            weekdays,
            until,
            ..self.clone()
        })
    }

    /// 平移后（本规则，首次为 `start`）原来 `key` 那一次落在哪天；`from` 是平移前的首次。
    /// 每月的规则各月平移的天数不同，按月对；新规则里没有那一次时，周、日的由调用方按规则丢弃。
    pub(super) fn follow(
        &self,
        from: NaiveDate,
        start: NaiveDate,
        key: NaiveDate,
    ) -> Option<NaiveDate> {
        if self.frequency != Frequency::Monthly {
            return key.checked_add_signed(start - from);
        }
        let months = |d: NaiveDate| d.year() * 12 + d.month0() as i32;
        let month = months(key) + months(start) - months(from);
        self.in_month(start, month.div_euclid(12), month.rem_euclid(12) as u32 + 1)
    }

    /// 自 `from` 起剩下的部分：新的首次，与扣掉之前次数的规则。一次都不剩为空。
    pub(super) fn rest(&self, start: NaiveDate, from: NaiveDate) -> Option<(NaiveDate, Self)> {
        let (before, first) = self.dates(start).enumerate().find(|(_, d)| *d >= from)?;
        Some((
            first,
            Self {
                count: self.count.map(|n| n - before as u16),
                ..self.clone()
            },
        ))
    }

    /// 该日是否为一次发生（不看单次例外）。
    pub(super) fn occurs(&self, start: NaiveDate, date: NaiveDate) -> bool {
        if !self.matches(start, date) {
            return false;
        }
        // 次数只数真实发生的那几次，跳过的月份不占名额。
        self.count.is_none()
            || self
                .dates(start)
                .take_while(|d| *d <= date)
                .any(|d| d == date)
    }

    /// 自首次起按时间顺序的全部发生日期，已按 `count` 截断。
    pub(super) fn dates(&self, start: NaiveDate) -> impl Iterator<Item = NaiveDate> + '_ {
        let until = self.until().unwrap_or(NaiveDate::MAX);
        let step = u32::from(self.interval);
        let anchor = match self.frequency {
            Frequency::Daily => start,
            Frequency::Weekly => monday(start),
            Frequency::Monthly => start.with_day(1).unwrap_or(start),
        };
        // 按周期向后走：每期最多 7 个候选，周期起点越过结束日或日期上限即停。
        (0..)
            .map_while(move |k: u32| {
                let n = k.checked_mul(step)?;
                match self.frequency {
                    Frequency::Daily => anchor.checked_add_days(Days::new(n.into())),
                    Frequency::Weekly => anchor.checked_add_days(Days::new(u64::from(n) * 7)),
                    Frequency::Monthly => anchor.checked_add_months(Months::new(n)),
                }
                .filter(|period| *period <= until)
            })
            .flat_map(move |period| (0..7).filter_map(move |i| self.candidate(start, period, i)))
            .filter(move |d| *d >= start)
            .take_while(move |d| *d <= until)
            .take(self.count.map_or(usize::MAX, usize::from))
    }

    fn matches(&self, start: NaiveDate, date: NaiveDate) -> bool {
        if date < start || self.until().is_some_and(|until| date > until) {
            return false;
        }
        let every = i64::from(self.interval);
        match self.frequency {
            Frequency::Daily => (date - start).num_days() % every == 0,
            Frequency::Weekly => {
                (monday(date) - monday(start)).num_days() / 7 % every == 0
                    && self.on_weekday(start, date.weekday())
            }
            Frequency::Monthly => {
                let months = |d: NaiveDate| i64::from(d.year()) * 12 + i64::from(d.month0());
                (months(date) - months(start)) % every == 0
                    && self.in_month(start, date.year(), date.month()) == Some(date)
            }
        }
    }

    fn until(&self) -> Option<NaiveDate> {
        self.until
            .as_deref()
            .and_then(|until| parse_date(until).ok())
    }

    fn on_weekday(&self, start: NaiveDate, day: Weekday) -> bool {
        if self.weekdays.is_empty() {
            day == start.weekday()
        } else {
            self.weekdays.contains(&(day.num_days_from_monday() as u8))
        }
    }

    /// 某月里的那一次；该月没有（如 31 日）时为空。
    fn in_month(&self, start: NaiveDate, year: i32, month: u32) -> Option<NaiveDate> {
        let weekday = start.weekday();
        match self.monthly? {
            MonthlyBy::Day => NaiveDate::from_ymd_opt(year, month, start.day()),
            MonthlyBy::Weekday => {
                NaiveDate::from_weekday_of_month_opt(year, month, weekday, nth(start)?)
            }
            MonthlyBy::LastWeekday => {
                let last = NaiveDate::from_ymd_opt(year, month, 1)?
                    .checked_add_months(Months::new(1))?
                    .pred_opt()?;
                let back = (7 + last.weekday().num_days_from_monday()
                    - weekday.num_days_from_monday())
                    % 7;
                last.checked_sub_days(Days::new(back.into()))
            }
        }
    }

    /// 周期起点 `period` 内的第 `i` 个候选。
    fn candidate(&self, start: NaiveDate, period: NaiveDate, i: u64) -> Option<NaiveDate> {
        match self.frequency {
            Frequency::Daily => (i == 0).then_some(period),
            Frequency::Weekly => period
                .checked_add_days(Days::new(i))
                .filter(|d| self.on_weekday(start, d.weekday())),
            Frequency::Monthly if i == 0 => self.in_month(start, period.year(), period.month()),
            Frequency::Monthly => None,
        }
    }
}

fn monday(date: NaiveDate) -> NaiveDate {
    date - Days::new(date.weekday().num_days_from_monday().into())
}

fn nth(date: NaiveDate) -> Option<u8> {
    let n = date.day0() / 7 + 1;
    (n <= 4).then_some(n as u8)
}

fn is_last(date: NaiveDate) -> bool {
    date.checked_add_days(Days::new(7))
        .is_none_or(|later| later.month() != date.month())
}

const PREVIEW: usize = 5;

pub(super) fn preview(rule: &Recurrence, start: NaiveDate, from: NaiveDate) -> RepeatPreview {
    let dates = if rule.valid(start) {
        rule.dates(start)
            .filter(|d| *d >= from)
            .take(PREVIEW)
            .map(super::date_key)
            .collect()
    } else {
        Vec::new()
    };
    RepeatPreview {
        weekday: start.weekday().num_days_from_monday() as u8,
        nth: nth(start),
        last: is_last(start),
        dates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(value: &str) -> NaiveDate {
        parse_date(value).unwrap()
    }

    fn rule(frequency: Frequency, interval: u16) -> Recurrence {
        Recurrence {
            interval,
            ..Recurrence::every(frequency, Vec::new())
        }
    }

    fn first(rule: &Recurrence, start: &str, n: usize) -> Vec<String> {
        rule.dates(day(start))
            .take(n)
            .map(|d| d.format("%Y-%m-%d").to_string())
            .collect()
    }

    #[test]
    fn every_n_days_counts_from_the_first_day() {
        let r = rule(Frequency::Daily, 3);
        assert_eq!(
            first(&r, "2026-01-30", 3),
            ["2026-01-30", "2026-02-02", "2026-02-05"]
        );
        assert!(r.occurs(day("2026-01-30"), day("2026-02-02")));
        assert!(!r.occurs(day("2026-01-30"), day("2026-02-01")));
        assert!(!r.occurs(day("2026-01-30"), day("2026-01-27")));
    }

    #[test]
    fn every_n_weeks_on_chosen_weekdays_skips_the_off_weeks() {
        // 2026-03-02 是周一，不在所选的周二、周四里，因而不算一次。
        let r = Recurrence {
            weekdays: vec![1, 3],
            ..rule(Frequency::Weekly, 2)
        };
        let start = "2026-03-02";
        assert_eq!(
            first(&r, start, 4),
            ["2026-03-03", "2026-03-05", "2026-03-17", "2026-03-19"]
        );
        assert!(!r.occurs(day(start), day(start)));
        assert!(!r.occurs(day(start), day("2026-03-10")));
        // 不选星期 = 首次所在的星期。
        let same = rule(Frequency::Weekly, 1);
        assert_eq!(first(&same, "2026-03-04", 2), ["2026-03-04", "2026-03-11"]);
    }

    #[test]
    fn monthly_on_a_missing_day_skips_that_month() {
        let r = rule(Frequency::Monthly, 1);
        assert_eq!(
            first(&r, "2026-01-31", 4),
            ["2026-01-31", "2026-03-31", "2026-05-31", "2026-07-31"]
        );
        assert!(!r.occurs(day("2026-01-31"), day("2026-02-28")));
        assert!(!r.occurs(day("2026-01-31"), day("2026-04-30")));
        // 闰日只落在闰年。
        let leap = rule(Frequency::Monthly, 12);
        assert_eq!(first(&leap, "2028-02-29", 2), ["2028-02-29", "2032-02-29"]);
    }

    #[test]
    fn monthly_on_the_nth_or_last_weekday() {
        // 2026-01-13 是一月第二个周二。
        let nth = Recurrence {
            monthly: Some(MonthlyBy::Weekday),
            ..rule(Frequency::Monthly, 1)
        };
        assert_eq!(
            first(&nth, "2026-01-13", 3),
            ["2026-01-13", "2026-02-10", "2026-03-10"]
        );
        assert!(!nth.occurs(day("2026-01-13"), day("2026-02-13")));
        // 2026-01-30 是一月最后一个周五（31 日是周六）。
        let last = Recurrence {
            monthly: Some(MonthlyBy::LastWeekday),
            ..rule(Frequency::Monthly, 1)
        };
        assert_eq!(
            first(&last, "2026-01-30", 4),
            ["2026-01-30", "2026-02-27", "2026-03-27", "2026-04-24"]
        );
        assert!(last.occurs(day("2026-01-30"), day("2026-05-29")));
        assert!(!last.occurs(day("2026-01-30"), day("2026-05-22")));
    }

    #[test]
    fn interval_and_end_after_count_only_count_real_occurrences() {
        // 每两个月的 31 日，共 3 次：跳过的月份不占次数。
        let r = Recurrence {
            count: Some(3),
            ..rule(Frequency::Monthly, 2)
        };
        assert_eq!(
            first(&r, "2026-01-31", 9),
            ["2026-01-31", "2026-03-31", "2026-05-31"]
        );
        assert!(r.occurs(day("2026-01-31"), day("2026-05-31")));
        assert!(!r.occurs(day("2026-01-31"), day("2026-07-31")));
        let skip = Recurrence {
            count: Some(3),
            ..rule(Frequency::Monthly, 1)
        };
        assert_eq!(
            first(&skip, "2026-08-31", 9),
            ["2026-08-31", "2026-10-31", "2026-12-31"]
        );
    }

    #[test]
    fn end_on_a_date_includes_that_day() {
        let r = Recurrence {
            until: Some("2026-03-17".into()),
            ..rule(Frequency::Weekly, 1)
        };
        assert_eq!(
            first(&r, "2026-03-03", 9),
            ["2026-03-03", "2026-03-10", "2026-03-17"]
        );
        assert!(r.occurs(day("2026-03-03"), day("2026-03-17")));
        assert!(!r.occurs(day("2026-03-03"), day("2026-03-24")));
    }

    #[test]
    fn validity_rejects_shapes_the_form_cannot_express() {
        let start = day("2026-01-29"); // 第 5 个周四，也是最后一个
        let ok = |r: Recurrence| r.valid(start);
        assert!(ok(rule(Frequency::Daily, 1)));
        assert!(ok(rule(Frequency::Daily, 99)));
        assert!(!ok(rule(Frequency::Daily, 0)));
        assert!(!ok(rule(Frequency::Daily, 100)));
        let weekly = |weekdays| Recurrence {
            weekdays,
            ..rule(Frequency::Weekly, 1)
        };
        assert!(ok(weekly(vec![0, 4, 6])));
        assert!(!ok(weekly(vec![4, 0])));
        assert!(!ok(weekly(vec![1, 1])));
        assert!(!ok(weekly(vec![7])));
        assert!(!ok(Recurrence {
            weekdays: vec![0],
            ..rule(Frequency::Daily, 1)
        }));
        let monthly = |monthly| Recurrence {
            monthly,
            ..rule(Frequency::Monthly, 1)
        };
        assert!(!ok(monthly(None)));
        assert!(!ok(monthly(Some(MonthlyBy::Weekday))));
        assert!(ok(monthly(Some(MonthlyBy::LastWeekday))));
        assert!(!monthly(Some(MonthlyBy::LastWeekday)).valid(day("2026-01-22")));
        assert!(monthly(Some(MonthlyBy::Weekday)).valid(day("2026-01-28")));
        assert!(!ok(Recurrence {
            monthly: Some(MonthlyBy::Day),
            ..rule(Frequency::Weekly, 1)
        }));
        let end = |until: Option<&str>, count| Recurrence {
            until: until.map(Into::into),
            count,
            ..rule(Frequency::Daily, 1)
        };
        assert!(ok(end(Some("2026-01-29"), None)));
        assert!(!ok(end(Some("2026-01-28"), None)));
        assert!(!ok(end(Some("2026-13-01"), None)));
        assert!(ok(end(None, Some(1))));
        assert!(ok(end(None, Some(999))));
        assert!(!ok(end(None, Some(0))));
        assert!(!ok(end(None, Some(1000))));
        assert!(!ok(end(Some("2026-02-01"), Some(3))));
        // 一次都不会发生的规则不能存：首次所在的周四没选，结束日又早于所选的下周一。
        let never = |until: &str| Recurrence {
            weekdays: vec![0],
            until: Some(until.into()),
            ..rule(Frequency::Weekly, 1)
        };
        assert!(!ok(never("2026-02-01")));
        assert!(ok(never("2026-02-02")));
    }

    // occurs 是逐日的快速判定，dates 是按周期的枚举：两者必须给出同一组日期。
    #[test]
    fn day_check_agrees_with_enumeration() {
        let mut rules = Vec::new();
        for interval in [1, 2, 3, 5] {
            rules.push(rule(Frequency::Daily, interval));
            for weekdays in [vec![], vec![0, 2, 4], vec![5, 6]] {
                rules.push(Recurrence {
                    weekdays,
                    ..rule(Frequency::Weekly, interval)
                });
            }
            for by in [MonthlyBy::Day, MonthlyBy::Weekday, MonthlyBy::LastWeekday] {
                rules.push(Recurrence {
                    monthly: Some(by),
                    ..rule(Frequency::Monthly, interval)
                });
            }
        }
        let ends: [(Option<&str>, Option<u16>); 3] =
            [(None, None), (None, Some(7)), (Some("2027-02-14"), None)];
        let mut checked = 0;
        for start in ["2026-01-31", "2026-02-24", "2026-05-12", "2026-12-29"] {
            let start = day(start);
            for base in &rules {
                for (until, count) in ends {
                    let r = Recurrence {
                        until: until.map(Into::into),
                        count,
                        ..base.clone()
                    };
                    if !r.valid(start) {
                        continue;
                    }
                    checked += 1;
                    let listed: Vec<_> = r
                        .dates(start)
                        .take_while(|d| *d < day("2028-01-01"))
                        .collect();
                    let scanned: Vec<_> = start
                        .iter_days()
                        .take_while(|d| *d < day("2028-01-01"))
                        .filter(|d| r.occurs(start, *d))
                        .collect();
                    assert_eq!(listed, scanned, "{r:?} from {start}");
                    assert!(!listed.is_empty());
                }
            }
        }
        assert!(checked > 150, "{checked}");
    }

    #[test]
    fn preview_names_the_monthly_choices_and_lists_the_next_dates() {
        let r = Recurrence {
            monthly: Some(MonthlyBy::LastWeekday),
            ..rule(Frequency::Monthly, 1)
        };
        let p = preview(&r, day("2026-01-30"), day("2026-03-01"));
        assert_eq!((p.weekday, p.nth, p.last), (4, None, true));
        assert_eq!(
            p.dates,
            [
                "2026-03-27",
                "2026-04-24",
                "2026-05-29",
                "2026-06-26",
                "2026-07-31"
            ]
        );
        let p = preview(
            &rule(Frequency::Monthly, 1),
            day("2026-01-13"),
            day("2026-01-01"),
        );
        assert_eq!((p.weekday, p.nth, p.last), (1, Some(2), false));
        assert_eq!(p.dates[..2], ["2026-01-13", "2026-02-13"]);
        let ended = Recurrence {
            count: Some(2),
            ..rule(Frequency::Daily, 1)
        };
        assert!(preview(&ended, day("2026-01-13"), day("2026-01-15"))
            .dates
            .is_empty());
        let invalid = rule(Frequency::Daily, 0);
        assert!(preview(&invalid, day("2026-01-13"), day("2026-01-01"))
            .dates
            .is_empty());
    }
}
