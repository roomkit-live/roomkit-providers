//! Which proxy an environment names for an endpoint: the table of what the
//! client of `RoomKit`'s Python providers decides
//! (`tests/fixtures/python_proxy_cases.json`), read here and held to the
//! same answers. No test sets a variable: each gives the variables an
//! environment would hold.

use serde::Deserialize;

use super::*;
use crate::testing::left;

/// What Python's client decided of a table of environments.
#[derive(Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    /// The proxy variables, in the order the environment holds them.
    environment: Vec<(String, String)>,
    /// The exception Python's client raises when it is built.
    refused: Option<String>,
    asked: Vec<Asked>,
}

/// An endpoint, and where Python's client sends a request for it.
#[derive(Deserialize)]
struct Asked {
    url: String,
    proxy: Option<Dialed>,
    /// What the header the proxy is sent decodes to: the user and the
    /// password, around a colon.
    credentials: Option<String>,
    /// The user the proxy is given.
    user: Option<String>,
    /// The password the proxy is given.
    password: Option<String>,
}

/// The proxy a request goes through.
#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Dialed {
    scheme: String,
    host: String,
    port: u32,
}

/// The cases Python's client reads and this one refuses when it is built,
/// each with the reason: a proxy Python's client could not reach, a port
/// its number parser alone reads, a name it holds to rules this one does
/// not hold in full.
const REFUSED_HERE_ALONE: [(&str, &str); 11] = [
    (
        "a_proxy_without_a_host",
        "Python's client takes it, and connects to no host",
    ),
    (
        "a_proxy_whose_name_holds_a_label_in_ascii_form_with_a_lone_hyphen",
        "Python's IDNA codec reads the hyphen its Punycode opens with as the one that parts it \
         (`xn---tda`, `\u{fc}`); the URL parser of the HTTP client reads it as a digit, as RFC \
         3492 does, and refuses the name",
    ),
    (
        "a_proxy_whose_host_holds_a_backslash",
        "Python's client asks the network for a name that holds the backslash; the HTTP client \
         here would end the host at it, and dial another",
    ),
    (
        "a_proxy_whose_host_holds_a_percent_sign",
        "Python's client asks the network for the name as written; the HTTP client here would \
         decode it, and dial another",
    ),
    (
        "a_proxy_whose_host_holds_a_quote",
        "Python's client asks the network for the name as written; the HTTP client here would \
         not read the proxy, and send around it",
    ),
    (
        "a_proxy_whose_ipv6_address_has_a_zone",
        "Python's client takes the zone of a link-local address, which this one does not read",
    ),
    (
        "a_proxy_whose_port_is_past_the_last",
        "Python's client takes it, and no connection opens on such a port",
    ),
    (
        "a_proxy_whose_port_has_a_sign",
        "Python reads a port with `int`, which takes a sign",
    ),
    (
        "a_port_with_a_sign",
        "Python reads a port with `int`, which takes a sign",
    ),
    (
        "a_port_in_digits_of_another_script",
        "Python reads a port with `int`, which takes the digits of every script",
    ),
    (
        "an_entry_written_as_a_url_past_ascii",
        "Python's client holds the name to IDNA 2008, whose every rule this client does not hold",
    ),
];

/// The endpoints this client reaches directly where Python's goes through
/// the proxy: an address or a range of `NO_PROXY` is compared with the
/// address the HTTP client dials, where Python compares it with the text of
/// the URL.
const EXEMPTED_HERE_ALONE: [(&str, &str); 4] = [
    (
        "an_ipv6_endpoint_is_the_text_it_is_written_in",
        "http://[0:0:0:0:0:0:0:1]/v1",
    ),
    (
        "an_ipv4_endpoint_is_the_text_it_is_written_in",
        "http://127.1/v1",
    ),
    (
        "an_address_written_short_exempts_the_endpoint_written_as_it_is",
        "http://127.0.0.1/v1",
    ),
    (
        "a_range_holds_an_endpoint_by_the_text_of_its_address",
        "http://127.1/v1",
    ),
];

fn fixture() -> Fixture {
    let fixture = include_str!("../../tests/fixtures/python_proxy_cases.json");
    serde_json::from_str(fixture).unwrap()
}

/// Where `proxy` is dialed, which is all its address holds: nothing of the
/// user information or of the path its variable wrote.
fn dialed(proxy: &Proxy) -> Dialed {
    let address = &proxy.address;
    let nothing_else = (address.username(), address.password(), address.path());
    assert_eq!(nothing_else, ("", None, "/"));
    assert_eq!((address.query(), address.fragment()), (None, None));
    let host = address.host_str().unwrap_or_default();
    Dialed {
        scheme: address.scheme().to_owned(),
        host: host.trim_matches(['[', ']']).to_owned(),
        port: address.port_or_known_default().map(u32::from).unwrap(),
    }
}

// Python: httpx2 `get_environment_proxies`, `URLPattern` and
// `_transport_for_url`, over urllib's `getproxies_environment`.
#[test]
fn an_environment_names_the_proxies_python_s_client_reads_of_it() {
    let (mut as_python, mut refused_here_alone, mut exempted_here_alone) = (0, 0, 0);
    for case in fixture().cases {
        let name = case.name.as_str();
        let named = REFUSED_HERE_ALONE.iter().any(|(named, _)| *named == name);
        let read = Proxies::read(case.environment.clone());
        let proxies = match (case.refused, read) {
            (Some(_), Err(_)) => {
                assert!(!named, "{name}: Python's client refuses it too");
                as_python += 1;
                continue;
            }
            (Some(raised), Ok(_)) => panic!("{name}: Python's client raises {raised}"),
            (None, Err(failure)) => {
                let said = left(&failure).message;
                assert!(named, "{name}: Python's client reads it, here: {said}");
                refused_here_alone += 1;
                continue;
            }
            (None, Ok(proxies)) => proxies,
        };
        assert!(!named, "{name}: it is read here");
        for asked in case.asked {
            let url = reqwest::Url::parse(&asked.url).unwrap();
            let taken = proxies.for_url(&url).map(|(_, proxy)| proxy);
            let proxy = taken.map(dialed);
            let about = format!("{name}: {}", asked.url);
            if EXEMPTED_HERE_ALONE.contains(&(name, asked.url.as_str())) {
                assert!(
                    asked.proxy.is_some(),
                    "{about}: Python's client goes direct too"
                );
                assert_eq!(proxy, None, "{about}");
                exempted_here_alone += 1;
                continue;
            }
            assert_eq!(proxy, asked.proxy, "{about}");
            // The user and the password, each as Python's client gives it,
            // and the two as the header carries them.
            let given = taken.and_then(|proxy| proxy.credentials.as_ref());
            let given = given.map(|given| (given.user.clone(), given.password.clone()));
            assert_eq!(given, asked.user.zip(asked.password), "{about}");
            let sent = given.map(|(user, password)| format!("{user}:{password}"));
            assert_eq!(sent, asked.credentials, "{about}");
        }
        as_python += 1;
    }
    assert_eq!(
        (as_python, refused_here_alone, exempted_here_alone),
        (148, 11, 4)
    );
}

// A proxy's name holds letters, digits, hyphens, dots and underscores. The
// HTTP client reads a proxy's address twice, with two readers that do not
// take every other sign alike: it ends a host at a backslash, decodes one
// after a percent sign, and sends around a proxy whose name holds a quote.
// Such a name is refused when the client is built, written in ASCII or in
// a character the HTTP client turns into one.
#[test]
fn a_proxy_whose_name_holds_another_sign_is_refused() {
    let read = |host: &str| {
        let named = format!("http://{host}:3128");
        Proxies::read([("HTTPS_PROXY".to_owned(), named)])
    };
    // The signs that end an authority, or part it, name another proxy.
    let parts_an_authority = |sign: &char| "/?#@:[]".contains(*sign);
    let of_a_name = |sign: &char| sign.is_ascii_alphanumeric() || "-._".contains(*sign);
    let others = (' '..='~').filter(|sign| !of_a_name(sign) && !parts_an_authority(sign));
    let mut refused = 0;
    for sign in others.chain(['\u{ff02}', '\u{ff5b}', '\u{2100}']) {
        let unread = read(&format!("pro{sign}xy.example")).map(|_| ());
        assert_eq!(
            left(&unread.unwrap_err()).message,
            "the provider cannot be built: a proxy the environment names does not read as a URL",
            "{sign}"
        );
        refused += 1;
    }
    assert_eq!(refused, 23 + 3);
    for name in [
        "pro-xy_1.example",
        "PROXY.Example.",
        "b\u{fc}cher.example",
        "10.0.0.7",
    ] {
        assert!(read(name).is_ok(), "{name}");
    }
}

/// What a provider says when it cannot be built in the environment
/// `variables` make.
fn unbuilt(variables: &[(&str, &str)]) -> String {
    let variables = variables.iter();
    let read =
        Proxies::read(variables.map(|(name, value)| ((*name).to_owned(), (*value).to_owned())));
    let failure = read.map(|_| ()).unwrap_err();
    let error = left(&failure);
    assert!(error.before_request && !error.retryable);
    error.message
}

// A provider that cannot be built says which kind of text does not read,
// and nothing of the text: a proxy's URL may carry credentials.
#[test]
fn an_environment_that_does_not_read_is_refused_in_words_that_repeat_nothing_of_it() {
    let secret = "placeholder-not-a-password";
    let socks = format!("socks5://user:{secret}@proxy.example:1080");
    assert_eq!(
        unbuilt(&[("ALL_PROXY", &socks)]),
        "the provider cannot be built: the environment names a SOCKS proxy, which is not \
         supported"
    );
    let other = format!("ftp://user:{secret}@proxy.example");
    assert_eq!(
        unbuilt(&[("HTTPS_PROXY", &other)]),
        "the provider cannot be built: a proxy the environment names is neither an http nor an \
         https proxy"
    );
    let unread = format!("http://user:{secret}@proxy.example:port");
    assert_eq!(
        unbuilt(&[("HTTP_PROXY", &unread)]),
        "the provider cannot be built: a proxy the environment names does not read as a URL"
    );
    let punycode = [
        ("ALL_PROXY", "http://proxy.example"),
        ("NO_PROXY", "*.xn--bcher-kva.example"),
    ];
    assert_eq!(
        unbuilt(&punycode),
        "the provider cannot be built: an entry of NO_PROXY in the environment does not read"
    );
}

// Python's `int` reads no number of more than 4,300 digits, zeros before it
// counted: a proxy whose port is written so is refused, and a range whose
// length is written so is ignored, as by Python's client.
#[test]
fn a_number_of_more_than_4300_digits_does_not_read() {
    let digits = |count: usize, number: &str| {
        let zeros = "0".repeat(count - number.len());
        format!("{zeros}{number}")
    };
    let proxy = |port: &str| {
        let named = format!("http://proxy.example:{port}");
        Proxies::read([("HTTPS_PROXY".to_owned(), named)]).map(|_| ())
    };
    assert!(proxy(&digits(4300, "3128")).is_ok());
    assert!(proxy(&digits(4301, "3128")).is_err());
    let exempts = |range: &str| {
        let proxy = "http://proxy.example:3128";
        let variables = [("ALL_PROXY", proxy), ("NO_PROXY", range)];
        let variables = variables.map(|(name, value)| (name.to_owned(), value.to_owned()));
        let endpoint = reqwest::Url::parse("http://10.1.2.3/v1").unwrap();
        let proxies = Proxies::read(variables).unwrap();
        proxies.for_url(&endpoint).is_none()
    };
    assert!(exempts(&format!("10.0.0.0/{}", digits(4300, "8"))));
    assert!(!exempts(&format!("10.0.0.0/{}", digits(4301, "8"))));
}

// Python's `int` reads the 680 decimal digits of Python 3.13's Unicode
// database (15.1), and no digit a later Unicode added: an entry of
// `NO_PROXY` whose port is written in one is ignored. A newer table of the
// general category names digits the reader must leave out.
#[test]
fn a_number_is_read_in_the_digits_of_python_s_unicode_database() {
    use python_url::{Int, int_of};
    let mut written = [0; 4];
    let read = |c: &char| int_of(c.encode_utf8(&mut written)) != Int::NoNumber;
    let characters = (0..=0x10_ffff).filter_map(char::from_u32);
    assert_eq!(characters.filter(read).count(), 680);
}

// The `Debug` form of the proxies says how many they are, and shows no URL.
// An address written short in an entry that is a pattern (`http://127.1`)
// names one host, and exempts the endpoint that dials it however the
// endpoint writes it, as an entry written without a scheme does.
#[test]
fn an_address_written_short_in_a_pattern_exempts_the_address_it_stands_for() {
    let variables = [
        ("HTTP_PROXY", "http://proxy.example:3128"),
        ("NO_PROXY", "http://127.1"),
    ];
    let variables = variables.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let proxies = Proxies::read(variables).unwrap();
    for exempted in ["http://127.1/v1", "http://127.0.0.1/v1"] {
        let endpoint = reqwest::Url::parse(exempted).unwrap();
        assert!(proxies.for_url(&endpoint).is_none(), "{exempted}");
    }
    let another = reqwest::Url::parse("http://127.0.0.2/v1").unwrap();
    assert!(proxies.for_url(&another).is_some());
}

#[test]
fn the_debug_form_of_the_proxies_shows_no_url() {
    let proxy = "http://user:placeholder-not-a-password@proxy.example:3128";
    let variables = [("ALL_PROXY", proxy), ("NO_PROXY", "localhost")];
    let variables = variables.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let proxies = Proxies::read(variables).unwrap();
    assert_eq!(format!("{proxies:?}"), "Proxies { rules: 2, proxies: 1 }");
}
