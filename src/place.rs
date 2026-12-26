//! Where a system is: its state, as the dataset names it.

/// Each state's (and territory's) letters, and its number.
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

/// A system's state, as its two capital letters, or what's wrong with what was typed.
pub fn place(state: &str) -> Result<String, String> {
    let state = state.trim().to_ascii_uppercase();
    if state.is_empty() {
        return Err("set its State".into());
    }
    match STATES.iter().any(|s| s.0 == state) {
        true => Ok(state),
        false => Err(format!("\"{state}\" isn't a state's two letters, like VA")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        assert_eq!((place(" va "), place("DC")), (Ok("VA".into()), Ok("DC".into())));
        assert!(place("").unwrap_err().contains("set its State"));
        assert!(place("ZZ").unwrap_err().contains("isn't a state's"));
        assert!(place("Virginia").unwrap_err().contains("isn't a state's"));
    }
}
