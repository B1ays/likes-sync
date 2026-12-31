//! Numbers, sizes and times as the current language writes them.

use chrono::{DateTime, Datelike, Local, Utc};
use likes_core::t;

pub use likes_core::i18n::num;

const NBSP: char = '\u{00A0}';

pub fn files(n: u64) -> String {
    t!(format.files, n = n)
}

pub fn bytes(b: u64) -> String {
    let units: Vec<&str> = t!(format.units).split(' ').collect();
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < units.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    let s = if u == 0 || v >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") };
    format!("{}{NBSP}{}", s.replace('.', t!(format.decimal)), units[u])
}

pub fn short_date(t: DateTime<Local>) -> String {
    let month = t!(format.months).split(' ').nth(t.month0() as usize).unwrap_or_default();
    t!(format.short_date, day = t.day(), month = month)
}

/// "15 января"
pub fn day(t: DateTime<Utc>) -> String {
    let t = t.with_timezone(&Local);
    let month = t!(format.full_months).split(' ').nth(t.month0() as usize).unwrap_or_default();
    t!(format.short_date, day = t.day(), month = month)
}

/// "Сегодня, 13:29" / "Вчера, 09:10" / "16 дек, 21:04"
pub fn when(t: DateTime<Utc>) -> String {
    day_and_time(t, t!(format.today), t!(format.yesterday))
}

/// The same inside a sentence: "сегодня, 13:29"
pub fn when_inside(t: DateTime<Utc>) -> String {
    day_and_time(t, t!(format.today_inside), t!(format.yesterday_inside))
}

fn day_and_time(t: DateTime<Utc>, today: &str, yesterday: &str) -> String {
    let t = t.with_timezone(&Local);
    let now = Local::now().date_naive();
    let day = if t.date_naive() == now {
        today.to_string()
    } else if Some(t.date_naive()) == now.pred_opt() {
        yesterday.to_string()
    } else {
        short_date(t)
    };
    format!("{day}, {}", t.format("%H:%M"))
}

pub fn clock(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%H:%M").to_string()
}

/// "только что" / "5 мин назад" / "2 ч назад" / date
pub fn ago(t: DateTime<Utc>) -> String {
    let mins = (Utc::now() - t).num_minutes();
    if mins < 1 {
        t!(format.just_now).into()
    } else if mins < 60 {
        t!(format.minutes_ago, mins = mins)
    } else if mins < 24 * 60 {
        t!(format.hours_ago, hours = mins / 60)
    } else {
        when(t)
    }
}

/// "меньше минуты" / "около 4 мин" / "около 1 ч 20 мин"
pub fn left(d: std::time::Duration) -> String {
    let mins = (d.as_secs() + 30) / 60;
    if d.as_secs() < 60 {
        t!(format.left_under_minute).into()
    } else if mins < 60 {
        t!(format.left_minutes, mins = mins)
    } else if mins.is_multiple_of(60) {
        t!(format.left_hours, hours = mins / 60)
    } else {
        t!(format.left_hours_minutes, hours = mins / 60, mins = mins % 60)
    }
}

pub fn interval(mins: u32) -> String {
    match mins {
        0 => t!(format.by_hand).into(),
        60 => t!(format.every_hour).into(),
        m if m % 60 == 0 => t!(format.every_hours, hours = m / 60),
        m => t!(format.every_minutes, mins = m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(num(2481), "2\u{00A0}481");
        assert_eq!(num(12), "12");
        assert_eq!(files(1), "1 файл");
        assert_eq!(files(3), "3 файла");
        assert_eq!(files(11), "11 файлов");
        assert_eq!(files(1200), "1\u{00A0}200 файлов");
        assert_eq!(bytes(1_932_735_283), "1,8\u{00A0}ГБ");
        assert_eq!(bytes(500), "500\u{00A0}Б");
        assert_eq!(interval(60), "Каждый час");
        assert_eq!(interval(360), "Каждые 6 ч");
        let secs = std::time::Duration::from_secs;
        assert_eq!(left(secs(40)), "Осталось меньше минуты");
        assert_eq!(left(secs(250)), "Осталось около 4 мин");
        assert_eq!(left(secs(4800)), "Осталось около 1 ч 20 мин");
        assert_eq!(left(secs(7200)), "Осталось около 2 ч");
    }
}
