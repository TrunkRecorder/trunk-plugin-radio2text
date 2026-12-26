//! Where a system is: its state and county, as the dataset names them.

/// Each state's (and territory's) letters, and the two digits its counties' codes start with.
const STATES: [(&str, &str); 56] = [
    ("AL", "01"),
    ("AK", "02"),
    ("AZ", "04"),
    ("AR", "05"),
    ("CA", "06"),
    ("CO", "08"),
    ("CT", "09"),
    ("DE", "10"),
    ("DC", "11"),
    ("FL", "12"),
    ("GA", "13"),
    ("HI", "15"),
    ("ID", "16"),
    ("IL", "17"),
    ("IN", "18"),
    ("IA", "19"),
    ("KS", "20"),
    ("KY", "21"),
    ("LA", "22"),
    ("ME", "23"),
    ("MD", "24"),
    ("MA", "25"),
    ("MI", "26"),
    ("MN", "27"),
    ("MS", "28"),
    ("MO", "29"),
    ("MT", "30"),
    ("NE", "31"),
    ("NV", "32"),
    ("NH", "33"),
    ("NJ", "34"),
    ("NM", "35"),
    ("NY", "36"),
    ("NC", "37"),
    ("ND", "38"),
    ("OH", "39"),
    ("OK", "40"),
    ("OR", "41"),
    ("PA", "42"),
    ("RI", "44"),
    ("SC", "45"),
    ("SD", "46"),
    ("TN", "47"),
    ("TX", "48"),
    ("UT", "49"),
    ("VT", "50"),
    ("VA", "51"),
    ("WA", "53"),
    ("WV", "54"),
    ("WI", "55"),
    ("WY", "56"),
    ("AS", "60"),
    ("GU", "66"),
    ("MP", "69"),
    ("PR", "72"),
    ("VI", "78"),
];

/// Every county (and what stands for one: parish, borough, independent city), as the Census
/// Bureau lists them: its five-digit code, a bar, its name.
const COUNTIES: &str = include_str!("counties.txt");

/// What a county's name can end with, which needn't be typed.
const KINDS: [&str; 10] = ["county", "parish", "city", "borough", "census area", "municipality", "municipio", "city and borough", "island", "district"];

/// A name as it's compared: small letters without their accents, dots or apostrophes, single spaces.
fn fold(name: &str) -> String {
    let plain = name.chars().filter(|c| !matches!(c, '.' | '\'' | '’')).map(|c| match c {
        'á' | 'Á' => 'a',
        'é' | 'É' => 'e',
        'í' | 'Í' => 'i',
        'ó' | 'Ó' => 'o',
        'ú' | 'Ú' | 'ü' | 'Ü' => 'u',
        'ñ' | 'Ñ' => 'n',
        c => c.to_ascii_lowercase(),
    });
    plain.collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The code of the county of that name in a state (by its code's two digits), or what's wrong.
fn county_named(name: &str, state: (&str, &str)) -> Result<String, String> {
    let typed = fold(name);
    let there = || COUNTIES.lines().filter_map(|l| l.split_once('|')).filter(|c| c.0.starts_with(state.1));
    if let Some(c) = there().find(|c| fold(c.1) == typed) {
        return Ok(c.0.into());
    }
    let short: Vec<(&str, &str)> =
        there().filter(|c| fold(c.1).strip_prefix(&typed).and_then(|rest| rest.strip_prefix(' ')).is_some_and(|kind| KINDS.contains(&kind))).collect();
    match short[..] {
        [c] => Ok(c.0.into()),
        [] => Err(format!("{} has no county \"{name}\": type its name as on a map, or its five-digit FIPS code", state.0)),
        _ => Err(format!("{} has {}: type which", state.0, short.iter().map(|c| c.1).collect::<Vec<_>>().join(" and "))),
    }
}

/// A system's state and county's code (empty: a trunked system of no one county), or what's wrong
/// with what was typed. The county is its name ("Fairfax", "Fairfax County") or its five-digit
/// code. A code says its state, so the state can be left out with one. A conventional system has
/// to name its county: nothing else says where its channels are.
pub fn place(state: &str, county: &str, conventional: bool) -> Result<(String, String), String> {
    let (state, county) = (state.trim().to_ascii_uppercase(), county.trim());
    if state.is_empty() && county.is_empty() {
        return Err("set its State and County".into());
    }
    let named = STATES.iter().find(|s| s.0 == state);
    if !state.is_empty() && named.is_none() {
        return Err(format!("\"{state}\" isn't a state's two letters"));
    }
    // A state that is one county (DC, Guam): that one, whatever is typed of it.
    if let Some(named) = named {
        let mut there = COUNTIES.lines().filter(|l| l.starts_with(named.1));
        if let (Some(only), None) = (there.next(), there.next()) {
            return Ok((state, only[..5].into()));
        }
    }
    if county.is_empty() {
        return if conventional { Err("set its County".into()) } else { Ok((state, String::new())) };
    }
    if !county.bytes().all(|b| b.is_ascii_digit()) {
        return match named {
            Some(named) => Ok((state, county_named(county, *named)?)),
            None => Err("set its State, for a county typed by name".into()),
        };
    }
    let of = STATES.iter().find(|s| county.len() == 5 && county.starts_with(s.1));
    match (of, named) {
        (None, _) => Err(format!("\"{county}\" isn't a county's five-digit FIPS code")),
        (Some(of), Some(named)) if of != named => Err(format!("county {county} is in {}, not {state}", of.0)),
        (Some(of), _) => Ok((of.0.into(), county.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        let ok = |s: &str, c: &str| Ok((s.to_string(), c.to_string()));
        assert_eq!(place(" va ", "51059", true), ok("VA", "51059"));
        assert_eq!(place("", "11001", true), ok("DC", "11001"), "the county says the state");
        assert_eq!(place("VA", "", false), ok("VA", ""), "a statewide trunked system");
        // By name: as the Census has it, without what it ends with, in any case, without accents.
        assert_eq!(place("va", "Fairfax County", true), ok("VA", "51059"));
        assert_eq!(place("VA", "fairfax city", true), ok("VA", "51600"));
        assert_eq!(place("VA", "Arlington", true), ok("VA", "51013"));
        assert_eq!(place("DC", " district of  columbia ", true), ok("DC", "11001"));
        assert_eq!((place("DC", "", true), place("dc", "Washington", true)), (ok("DC", "11001"), ok("DC", "11001")), "a state of one county");
        assert_eq!(place("MD", "Prince George's", true), ok("MD", "24033"));
        assert_eq!(place("MD", "St. Mary’s", true), ok("MD", "24037"));
        assert_eq!(place("LA", "Orleans", true), ok("LA", "22071"));
        assert_eq!(place("NM", "Dona Ana", true), ok("NM", "35013"));
        assert_eq!(place("AK", "Anchorage", true), ok("AK", "02020"));
        for (s, c, conventional, why) in [
            ("", "", false, "set its State and County"),
            ("VA", "", true, "set its County"),
            ("VA", "Fairfax", true, "VA has Fairfax County and Fairfax city: type which"),
            ("MD", "Fairfax", true, "MD has no county \"Fairfax\""),
            ("", "Fairfax County", true, "set its State"),
            ("ZZ", "", false, "isn't a state's"),
            ("MD", "51059", false, "is in VA, not MD"),
            ("VA", "059", false, "five-digit"),
            ("", "99001", false, "five-digit"),
        ] {
            assert!(place(s, c, conventional).unwrap_err().contains(why), "{s} {c}");
        }
    }
}
