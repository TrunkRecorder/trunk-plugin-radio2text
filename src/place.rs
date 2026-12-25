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

/// A system's state and county (empty: a trunked system of no one county), or what's wrong with
/// what was typed. A county's code says its state, so the state can be left out with one. A
/// conventional system has to name its county: nothing else says where its channels are.
pub fn place(state: &str, county: &str, conventional: bool) -> Result<(String, String), String> {
    let (state, county) = (state.trim().to_ascii_uppercase(), county.trim());
    if state.is_empty() && county.is_empty() {
        return Err("set its state and county".into());
    }
    let named = STATES.iter().find(|s| s.0 == state);
    if !state.is_empty() && named.is_none() {
        return Err(format!("\"{state}\" isn't a state's two letters"));
    }
    if county.is_empty() {
        return if conventional { Err("set its county".into()) } else { Ok((state, String::new())) };
    }
    let of = STATES.iter().find(|s| county.len() == 5 && county.bytes().all(|b| b.is_ascii_digit()) && county.starts_with(s.1));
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
        for (s, c, conventional, why) in [
            ("", "", false, "set its state and county"),
            ("VA", "", true, "set its county"),
            ("ZZ", "", false, "isn't a state's"),
            ("MD", "51059", false, "is in VA, not MD"),
            ("VA", "059", false, "five-digit"),
            ("", "99001", false, "five-digit"),
        ] {
            assert!(place(s, c, conventional).unwrap_err().contains(why), "{s} {c}");
        }
    }
}
