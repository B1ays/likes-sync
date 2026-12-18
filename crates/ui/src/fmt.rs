//! Russian number/size/time formatting.

use chrono::{DateTime, Datelike, Local, Utc};

const NBSP: char = '\u{00A0}';

/// 2481 -> "2 481"
pub fn num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(NBSP);
        }
        out.push(ch);
    }
    out
}

/// Russian plural: plural(5, ["файл", "файла", "файлов"]).
pub fn plural(n: u64, forms: [&str; 3]) -> &str {
    let (m10, m100) = (n % 10, n % 100);
    if m10 == 1 && m100 != 11 {
        forms[0]
    } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
        forms[1]
    } else {
        forms[2]
    }
}

pub fn files(n: u64) -> String {
    format!("{} {}", num(n), plural(n, ["файл", "файла", "файлов"]))
}

pub fn bytes(b: u64) -> String {
    const UNITS: [&str; 5] = ["Б", "КБ", "МБ", "ГБ", "ТБ"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    let s = if u == 0 || v >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") };
    format!("{}{NBSP}{}", s.replace('.', ","), UNITS[u])
}

const MONTHS: [&str; 12] = ["янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"];

pub fn short_date(t: DateTime<Local>) -> String {
    format!("{} {}", t.day(), MONTHS[t.month0() as usize])
}

/// "Сегодня, 13:29" / "Вчера, 09:10" / "16 дек, 21:04"
pub fn when(t: DateTime<Utc>) -> String {
    let t = t.with_timezone(&Local);
    let today = Local::now().date_naive();
    let day = if t.date_naive() == today {
        "Сегодня".to_string()
    } else if Some(t.date_naive()) == today.pred_opt() {
        "Вчера".to_string()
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
        "только что".into()
    } else if mins < 60 {
        format!("{mins} мин назад")
    } else if mins < 24 * 60 {
        format!("{} ч назад", mins / 60)
    } else {
        when(t)
    }
}

pub fn interval(mins: u32) -> String {
    match mins {
        0 => "Вручную".into(),
        60 => "Каждый час".into(),
        m if m % 60 == 0 => format!("Каждые {} ч", m / 60),
        m => format!("Каждые {m} мин"),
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
    }
}
