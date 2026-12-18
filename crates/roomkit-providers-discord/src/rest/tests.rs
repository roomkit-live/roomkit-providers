use reqwest::Method;
use reqwest::header::HeaderMap;
use roomkit_providers_client::harness::fake::{Door, Fake, Reply};
use roomkit_providers_client::{Call, Cut, Transport};
use serde_json::json;

use super::{Data, Refusal, Rest, emoji_in_path, error::aiohttp_words, sent_again};

// What aiohttp raises of a request that got no answer, by what the
// client tells of it: a session's timeout, a connection's
// (`Connection timeout to host {url}`, aiohttp's client), a connection
// lost; one that could not be made, and a body cut by a reset, in the
// client's words.
#[test]
fn a_request_that_got_no_answer_is_worded_as_aiohttp_words_it() {
    let url = reqwest::Url::parse("https://discord.com/api/v10/channels/1/messages").unwrap();
    let transport = |unsent, timed_out| {
        Some(Transport {
            unsent,
            timed_out,
            cut: None,
            os_error: None,
            greeting_lost: false,
        })
    };
    let after_head = |cut, os_error| {
        Some(Transport {
            unsent: false,
            timed_out: false,
            cut,
            os_error,
            greeting_lost: false,
        })
    };
    let code = crate::testing::reset_code();
    let reset = Some(code);
    let reset_message = format!("[Errno {code}] Connection reset by peer");
    let own = "the connection to the provider failed";
    let length = Cut::Length {
        received: 10,
        expected: 20,
    };
    let worded = [
        (
            after_head(None, reset),
            reset_message.as_str(),
            "ClientOSError",
        ),
        (
            after_head(Some(Cut::Chunked), None),
            "Response payload is not completed: <TransferEncodingError: 400, \
             message='Not enough data to satisfy transfer length header.'>",
            "ClientPayloadError",
        ),
        (
            after_head(Some(length), None),
            "Response payload is not completed: <ContentLengthError: 400, \
             message='Not enough data to satisfy content length header (received 10 of \
             20 bytes).'>",
            "ClientPayloadError",
        ),
        (
            after_head(Some(Cut::Unframed), None),
            own,
            "ClientPayloadError",
        ),
        (
            after_head(Some(Cut::Chunked), reset),
            own,
            "ClientPayloadError",
        ),
        (transport(false, true), "", "TimeoutError"),
        (
            transport(true, true),
            "Connection timeout to host https://discord.com/api/v10/channels/1/messages",
            "ConnectionTimeoutError",
        ),
        (
            transport(false, false),
            "Server disconnected",
            "ServerDisconnectedError",
        ),
        (transport(true, false), own, "ClientConnectorError"),
    ];
    for (transport, said, class) in worded {
        let words = aiohttp_words(transport, &url, own.to_owned());
        assert_eq!(words, (said.to_owned(), class), "{transport:?}");
    }
}

// aiohttp sends an idempotent request once more where its connection
// was lost once the request left, and not where the connection could
// not be made: a lookup the system refuses is tried once
// (the_channel_read_refused, whose replay sees no request either way),
// one whose connection is lost twice (the_channel_read_lost).
#[tokio::test]
async fn a_lookup_whose_connection_is_refused_is_not_sent_again() {
    let rest = Rest::new("token").unwrap();
    let door = Door::open().await;
    let lost = Fake::behind(&door, vec![Reply::Refused]);
    let headers = HeaderMap::new();
    let mut again = Vec::new();
    for address in [door.refusing(), lost.address] {
        let url = format!("http://{address}/api/v10/channels/1");
        let url = reqwest::Url::parse(&url).unwrap();
        let call = Call {
            url: &url,
            headers: &headers,
            body: None,
            token: None,
        };
        let failed = rest.client.answer_as(&Method::GET, call).await;
        again.push(sent_again(&failed.unwrap_err()));
    }
    assert_eq!(again, [false, true]);
}

// What discord.py and aiohttp write of each in a reaction's path.
#[test]
fn an_emoji_is_quoted_as_discord_py_quotes_it() {
    let quoted = [
        ("\u{1f44d}", "%F0%9F%91%8D"),
        ("<:party:7>", ":party:7"),
        ("a/b+c d", "a%2Fb%2Bc%20d"),
        ("!$&'()*,;=@", "!$&'()*,;=@"),
        ("100%", "100%25"),
    ];
    for (emoji, path) in quoted {
        assert_eq!(emoji_in_path(emoji), path, "{emoji}");
    }
}

// `str(HTTPException(...))` of each answer.
#[test]
fn a_refusal_is_worded_as_discord_py_words_it() {
    let nested = json!({"code": 50035, "message": "Invalid Form Body", "errors": {
        "embeds": {"0": {"description": {"_errors": [
            {"code": "A", "message": "Too long."}, {"code": "B", "message": "Bad."}
        ]}}},
        "flags": "odd",
    }});
    let worded = [
        (
            400,
            Data::Json(nested),
            "400 Bad Request (error code: 50035): Invalid Form Body\n\
            In embeds.0.description: Too long. Bad.\nIn flags: odd",
        ),
        (
            404,
            Data::Json(json!({"message": "Unknown Channel", "code": 10003})),
            "404 Not Found (error code: 10003): Unknown Channel",
        ),
        (
            503,
            Data::Text("upstream connect error".to_owned()),
            "503 Service Unavailable (error code: 0): upstream connect error",
        ),
        (
            500,
            Data::Text(String::new()),
            "500 Internal Server Error (error code: 0)",
        ),
        (
            400,
            Data::Json(json!({})),
            "400 Bad Request (error code: 0)",
        ),
    ];
    for (status, data, said) in worded {
        assert_eq!(Refusal::of(status, &data).said, said);
    }
}
