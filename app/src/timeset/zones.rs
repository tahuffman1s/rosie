//! The zone picker's data: display names, countries, common zones and the search.
//!
//! Zones come from `rosie_platform::tz` (canonical IANA names and POSIX rules); the country of
//! each zone from the generated `zone_names.rs` (`tools/gen-tz-table.py --countries`). Nothing
//! reads the host's zoneinfo at run time.
use super::zone_names::COUNTRIES;
use rosie_platform::tz;
use std::sync::OnceLock;

/// A zone people look for by a everyday name; `words` are extra names and abbreviations.
pub struct Common {
    pub name: &'static str,
    pub zone: &'static str,
    pub words: &'static str,
}

const fn c(name: &'static str, zone: &'static str, words: &'static str) -> Common {
    Common { name, zone, words }
}

/// The "Common" section, in this order (it also breaks ties in search results).
pub static COMMON: &[Common] = &[
    c("US Eastern", "America/New_York", "eastern est edt et new york"),
    c("US Central", "America/Chicago", "central cst cdt ct"),
    c("US Mountain", "America/Denver", "mountain mst mdt mt"),
    c("Arizona", "America/Phoenix", "mountain mst"),
    c("US Pacific", "America/Los_Angeles", "pacific pst pdt pt"),
    c("Alaska", "America/Anchorage", "akst akdt"),
    c("Hawaii", "Pacific/Honolulu", "hst"),
    c("UTC", "UTC", "zulu universal coordinated"),
    c("London", "Europe/London", "gmt bst uk britain england"),
    c("Paris", "Europe/Paris", "france"),
    c("Berlin", "Europe/Berlin", "cet cest germany deutschland"),
    c("Moscow", "Europe/Moscow", "msk russia"),
    c("India", "Asia/Kolkata", "ist calcutta"),
    c("China", "Asia/Shanghai", "beijing"),
    c("Tokyo", "Asia/Tokyo", "jst japan"),
    c("Sydney", "Australia/Sydney", "aest aedt"),
];

pub fn common_of(zone: &str) -> Option<&'static Common> {
    COMMON.iter().find(|c| c.zone == zone)
}

pub fn country_of(zone: &str) -> Option<&'static str> {
    COUNTRIES.binary_search_by(|(n, _)| (*n).cmp(zone)).ok().map(|i| COUNTRIES[i].1)
}

/// Lower case, no accents, "_ / - , . '" as spaces, single spaces.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(char::to_lowercase) {
        match ch {
            '\u{e0}'..='\u{e5}' => out.push('a'),
            '\u{e7}' => out.push('c'),
            '\u{e8}'..='\u{eb}' => out.push('e'),
            '\u{ec}'..='\u{ef}' => out.push('i'),
            '\u{f1}' => out.push('n'),
            '\u{f2}'..='\u{f6}' | '\u{f8}' => out.push('o'),
            '\u{f9}'..='\u{fc}' => out.push('u'),
            '\u{fd}' | '\u{ff}' => out.push('y'),
            '\u{df}' => out.push_str("ss"),
            '_' | '/' | '-' | ',' | '.' | '\'' | '\u{2019}' => out.push(' '),
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "America/Argentina/Buenos_Aires" -> "Buenos Aires"; "America/Indiana/Knox" -> "Knox, Indiana".
/// (A middle part that is only the country, as "Argentina", is left out.)
pub fn city_title(zone: &str) -> String {
    let parts: Vec<&str> = zone.split('/').collect();
    let name = |s: &str| s.replace('_', " ");
    let city = name(parts[parts.len() - 1]);
    if parts.len() >= 3 {
        let mid = name(parts[1]);
        if country_of(zone).map(fold) != Some(fold(&mid)) {
            return format!("{city}, {mid}");
        }
    }
    city
}

/// "United States \u{b7} America" (country where known, then the region).
pub fn place(zone: &str) -> String {
    let region = tz::region_of(zone);
    match (country_of(zone), region) {
        (Some(c), r) => format!("{c} \u{b7} {r}"),
        (None, "Other") => "Coordinated Universal Time".into(),
        (None, r) => r.to_string(),
    }
}

/// "UTC\u{2212}06:00", "UTC+05:30", "UTC".
pub fn fmt_offset(off: i32) -> String {
    if off == 0 {
        return "UTC".into();
    }
    format!("UTC{}", hhmm(off))
}

/// "\u{2212}05:00".
fn hhmm(off: i32) -> String {
    let a = off.abs();
    format!("{}{:02}:{:02}", if off < 0 { '\u{2212}' } else { '+' }, a / 3600, a / 60 % 60)
}

/// For a zone with daylight saving: what the other half of the year looks like
/// ("CDT \u{2212}05:00 in summer" while on standard time, "CST \u{2212}06:00 in winter" on summer time).
/// `None` for zones without it. `current` is the offset in use now.
pub fn dst_note(zone: &str, current: i32) -> Option<String> {
    let rule = tz::Rule::parse(tz::rule_of(zone)?)?;
    let d = rule.dst.as_ref()?;
    let (name, off, season) = if current == d.off { (&rule.std_name, rule.std_off, "winter") } else { (&d.name, d.off, "summer") };
    let name = if name.len() >= 2 && name.chars().all(|c| c.is_ascii_alphabetic()) { format!("{name} ") } else { String::new() };
    Some(format!("{name}{} in {season}", hhmm(off)))
}

// ---------------------------------------------------------------- search

/// Scores of a field for (exact, word prefix, substring) matches.
type W = [i32; 3];
const ALIAS: W = [100, 70, 20];
const CITY: W = [95, 70, 20];
const ABBR: W = [90, 30, 0];
const COUNTRY: W = [80, 60, 15];
const PLACE: W = [50, 40, 10];
const REGION: W = [30, 25, 8];

struct Entry {
    zone: &'static str,
    common: usize,
    fields: Vec<(String, W)>,
}

fn index() -> &'static [Entry] {
    static IDX: OnceLock<Vec<Entry>> = OnceLock::new();
    IDX.get_or_init(|| {
        tz::zones()
            .iter()
            .map(|(zone, rule)| {
                let mut f: Vec<(String, W)> = vec![];
                let parts: Vec<&str> = zone.split('/').collect();
                f.push((fold(parts[parts.len() - 1]), CITY));
                if parts.len() >= 3 {
                    f.push((fold(parts[1]), PLACE));
                }
                if parts.len() >= 2 {
                    f.push((fold(parts[0]), REGION));
                }
                if let Some(cn) = country_of(zone) {
                    f.push((fold(cn), COUNTRY));
                }
                let common = COMMON.iter().position(|c| c.zone == *zone);
                if let Some(i) = common {
                    f.push((fold(COMMON[i].name), ALIAS));
                    f.extend(COMMON[i].words.split(' ').map(|w| (w.to_string(), ALIAS)));
                }
                if let Some(r) = tz::Rule::parse(rule) {
                    let names = std::iter::once(r.std_name.clone()).chain(r.dst.iter().map(|d| d.name.clone()));
                    for n in names.filter(|n| n.len() >= 2 && n.chars().all(|c| c.is_ascii_alphabetic())) {
                        f.push((n.to_lowercase(), ABBR));
                    }
                }
                Entry { zone, common: common.unwrap_or(usize::MAX), fields: f }
            })
            .collect()
    })
}

fn field_score(f: &str, q: &str, w: W) -> i32 {
    if f == q {
        w[0]
    } else if f.starts_with(q) || f.contains(&format!(" {q}")) {
        w[1]
    } else if f.contains(q) {
        w[2]
    } else {
        0
    }
}

fn score(e: &Entry, q: &str) -> i32 {
    let whole = e.fields.iter().map(|(f, w)| field_score(f, q, *w)).max().unwrap_or(0);
    if q.contains(' ') {
        // Every word has to match something; the weakest word sets the score.
        let words = q.split(' ').map(|word| e.fields.iter().map(|(f, w)| field_score(f, word, *w)).max().unwrap_or(0)).min().unwrap_or(0);
        return whole.max(words);
    }
    whole
}

/// The zones matching `query` (case and accents ignored; city, region, country, common names
/// and abbreviations: "central", "CST", "new york", "japan"), best first: an exact common name,
/// abbreviation or city, then names starting with it, then names containing it; common zones
/// before others on a tie.
pub fn search_zones(query: &str) -> Vec<&'static str> {
    let q = fold(query);
    if q.is_empty() {
        return vec![];
    }
    let mut hits: Vec<(i32, usize, &'static str)> =
        index().iter().filter_map(|e| Some((score(e, &q), e.common, e.zone)).filter(|h| h.0 > 0)).collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(b.2)));
    hits.into_iter().map(|h| h.2).collect()
}
