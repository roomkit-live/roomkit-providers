//! The check against what `RoomKit`'s Python decides of a table of base
//! URLs: `tests/fixtures/python_api_base_urls.json`, written by
//! `scripts/generate_python_api_base_urls.py` (`make python-api-base-urls`).
//!
//! Each case holds a URL and what Python's `validate_api_base_url`
//! answered: the URL taken, without its trailing slashes, or the words of
//! its `ValueError`.

use serde::Deserialize;

use super::validate_api_base_url;

const FIXTURE: &str = include_str!("../../tests/fixtures/python_api_base_urls.json");

#[derive(Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}

#[derive(Debug, Deserialize)]
struct Case {
    url: String,
    taken: Option<String>,
    refused: Option<String>,
}

#[test]
fn a_base_url_is_decided_as_python_decides_it() {
    let fixture: Fixture = serde_json::from_str(FIXTURE).unwrap();
    assert!(fixture.cases.len() > 80, "the table is read whole");
    let differ: Vec<String> = fixture
        .cases
        .iter()
        .filter_map(|case| {
            let decided = validate_api_base_url(&case.url).map(str::to_owned);
            let expected = match (&case.taken, &case.refused) {
                (Some(taken), None) => Ok(taken.clone()),
                (None, Some(refused)) => Err(refused.clone()),
                _ => panic!("{case:?} is taken or refused"),
            };
            (decided != expected).then(|| format!("{:?}: {decided:?}", case.url))
        })
        .collect();
    assert!(
        differ.is_empty(),
        "decided otherwise than Python: {differ:#?}"
    );
}
