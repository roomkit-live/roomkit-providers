//! The replay of the calls captured on Python's provider that reach
//! Microsoft (`python_teams_cases.json`): each case's provider built from
//! its configuration, Microsoft's endpoints a local fake that answers with
//! the case's exchanges, the clock stopped at the fixture's and the ids
//! minted as the capture minted them. What each call asked, waited and
//! gave, and what the store holds after, are Python's, or a named case
//! differs as its entry says.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use roomkit::providers::teams::TeamsProvider;
use roomkit_core::model::{ChannelId, ChannelType, EventContent, EventSource, RoomEvent, RoomId};
use roomkit_providers_client::Pace;
use roomkit_providers_client::harness::fake::{Body, Fake, Reply, Seen};
use roomkit_providers_client::harness::let_pass;
use serde_json::{Map, Value, json};

use crate::provider::minted;
use crate::{
    BotFrameworkTeams, BotFrameworkTeamsOptions, CreateConversationOptions, ListMembersOptions,
    TeamsConfig,
};

const CASES: &str = include_str!("../tests/fixtures/python_teams_cases.json");

/// The capture's clock: 2026-01-01T00:00:00Z.
const CLOCK: f64 = 1_767_225_600.0;

/// The placeholder of the configuration's secret, and how a request names
/// it.
const KEY: &str = "placeholder-not-a-key";

/// The headers a request is compared by.
const KEPT: [&str; 3] = ["authorization", "content-type", "accept"];

/// The cases that differ from Python, and why.
///
/// The fake answers a refused connection by closing it once the request is
/// read: what the port takes for an answer lost after its request went,
/// which a `POST` is never sent again after, where urllib3 tries again a
/// connection never made (`connector::tests` hold that one against a closed
/// port). The words of a transport that failed are the port's, urllib3's
/// naming its pool and the URL. MSAL asks Entra's instance discovery after
/// a refused token, which tells the caller nothing: the port does not.
const NAMED: [(&str, &str); 8] = [
    (
        "the_connector_is_unreachable",
        "refused, then lost: one try, the port's words",
    ),
    (
        "the_connector_is_reached_on_a_second_try",
        "refused, then lost: one try",
    ),
    (
        "entra_s_token_endpoint_unreachable",
        "refused, then lost: one post, the port's words",
    ),
    (
        "entra_s_configuration_unreachable",
        "the port's words, no wait of 0 s counted",
    ),
    ("entra_s_token_endpoint_times_out", "the port's words"),
    ("the_connector_times_out", "the port's words"),
    (
        "entra_refuses_the_secret",
        "no instance discovery after the refusal",
    ),
    (
        "entra_refuses_without_a_description",
        "no instance discovery after the refusal",
    ),
];

/// What a case's answer is, as the fake gives it.
fn reply_of(answered: &Value) -> Reply {
    match answered["failure"].as_str() {
        Some("connection refused") => return Reply::Refused,
        Some(_) => return Reply::Silent,
        None => {}
    }
    let headers = answered["headers"]
        .as_object()
        .map(|headers| {
            headers
                .iter()
                .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let body = match answered.get("text").and_then(Value::as_str) {
        Some(text) => text.as_bytes().to_vec(),
        None => serde_json::to_vec(&answered["json"]).unwrap(),
    };
    Reply::Answer {
        status: u16::try_from(answered["status"].as_u64().unwrap()).unwrap(),
        headers,
        body: Body::Whole(body),
    }
}

/// What a run of a case gave: its result, its requests, its waits, and
/// what the store held after.
struct Run {
    result: Value,
    seen: Vec<Seen>,
    waits: Vec<f64>,
    stored: Value,
}

async fn run(case: &Value) -> Run {
    let config: TeamsConfig = serde_json::from_value(case["config"].clone()).unwrap();
    let exchanges = case["exchanges"].as_array().unwrap();
    let fake = Fake::serving(
        exchanges
            .iter()
            .map(|exchange| reply_of(&exchange["response"]))
            .collect(),
    )
    .await;
    let waits = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&waits);
    let pace = Pace {
        now: Arc::new(|| CLOCK),
        wait: Arc::new(move |wait: Duration| {
            kept.lock().unwrap().push(wait.as_secs_f64());
            Box::pin(std::future::ready(()))
        }),
    };
    let provider = BotFrameworkTeams::new(config, BotFrameworkTeamsOptions::default())
        .unwrap()
        .faked(fake.address, pace, minted(4), minted(1));
    let call = called(&provider, &case["call"], &case["request"]);
    let result = driven(Box::pin(call), &fake).await;
    let stored = provider
        .conversation_store()
        .unwrap()
        .list_all()
        .await
        .unwrap();
    let waits = waits.lock().unwrap().clone();
    Run {
        result,
        seen: fake.seen(),
        waits,
        stored: Value::Object(stored),
    }
}

/// Drives `call` to its end, letting the timeout of a request the fake
/// keeps silent pass at once.
async fn driven(
    mut call: std::pin::Pin<Box<dyn Future<Output = Value> + '_>>,
    fake: &Fake,
) -> Value {
    loop {
        tokio::select! {
            biased;
            ended = &mut call => return ended,
            () = fake.silent() => {}
        }
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        let_pass(Duration::from_secs(121)).await;
    }
}

/// The provider's `call` of `request`, as JSON: what it returned, or the
/// error it raised.
async fn called(provider: &BotFrameworkTeams, call: &Value, request: &Value) -> Value {
    let call = call.as_str().unwrap();
    match call {
        "teams_send" => {
            let received = request["received"].as_object().unwrap();
            provider
                .save_conversation_reference(received)
                .await
                .unwrap();
            let event = event_of(request);
            let to = request["to"].as_str().unwrap();
            let mut result = TeamsProvider::send(provider, &event, to).await.unwrap();
            if request["twice"] == true {
                result = TeamsProvider::send(provider, &event, to).await.unwrap();
            }
            json!({"result": result})
        }
        "teams_create_personal_conversation" | "teams_create_channel_conversation" => {
            let service_url = request["service_url"].as_str().unwrap();
            let options = CreateConversationOptions {
                tenant_id: request["tenant_id"].as_str().map(str::to_owned),
            };
            let created = if call == "teams_create_personal_conversation" {
                let user_id = request["user_id"].as_str().unwrap();
                provider
                    .create_personal_conversation(service_url, user_id, options)
                    .await
            } else {
                let channel_id = request["channel_id"].as_str().unwrap();
                provider
                    .create_channel_conversation(service_url, channel_id, options)
                    .await
            };
            match created {
                Ok(id) => json!({"result": id}),
                Err(error) => raised_of(&error),
            }
        }
        "teams_get_member" => {
            let received = request["received"].as_object().unwrap();
            let member_id = request["member_id"].as_str().unwrap();
            let member = provider.get_member(received, member_id).await.unwrap();
            json!({"result": member})
        }
        "teams_list_members" => {
            let received = request["received"].as_object().unwrap();
            let max_count = request["max_count"]
                .as_u64()
                .map(|most| usize::try_from(most).unwrap());
            let members = provider
                .list_members(received, ListMembersOptions { max_count })
                .await
                .unwrap();
            json!({"result": members})
        }
        other => json!({"skipped": other}),
    }
}

/// What a call raised, as the fixture compares it: its class and its
/// message.
fn raised_of(error: &roomkit::ChannelError) -> Value {
    let classed = error.downcast_ref::<roomkit::ClassedError>().unwrap();
    json!({"error": {"class": classed.class(), "message": classed.error().to_string()}})
}

/// The event a room delivers for `request`: an agent's message in room-1,
/// in the thread it names.
fn event_of(request: &Value) -> RoomEvent {
    let content: EventContent = serde_json::from_value(request["content"].clone()).unwrap();
    let source = EventSource::new(ChannelId::new("agent").unwrap(), ChannelType::AI);
    let mut event = RoomEvent::new(RoomId::new("room-1").unwrap(), source, content);
    event.channel_data.thread_id = request["thread_id"].as_str().map(str::to_owned);
    event
}

/// A request as the fixture writes it, from what the fake saw: its method,
/// its path, its kept headers, its body.
fn written(seen: &Seen) -> Value {
    let headers: Map<String, Value> = KEPT
        .iter()
        .map(|name| {
            let value = seen.headers.get(*name).map(|value| named(value));
            ((*name).to_owned(), value.map_or(Value::Null, Value::from))
        })
        .collect();
    let form = seen
        .headers
        .get("content-type")
        .is_some_and(|kind| kind.starts_with("application/x-www-form-urlencoded"));
    let body = if seen.body.is_empty() {
        Value::Null
    } else if form {
        let pairs: Vec<Value> = url::form_urlencoded::parse(&seen.body)
            .map(|(name, value)| json!([name, named(&value)]))
            .collect();
        json!({"form": pairs})
    } else {
        serde_json::from_slice(&seen.body).unwrap()
    };
    json!({"method": seen.method, "path": seen.target, "headers": headers, "body": body})
}

/// `text` with the configuration's secret named as the fixture names it.
fn named(text: &str) -> String {
    text.replace(KEY, "<config key>")
}

/// A request of the fixture, as [`written`] writes one.
fn expected_request(request: &Value) -> Value {
    let url = reqwest::Url::parse(request["url"].as_str().unwrap()).unwrap();
    let path = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    let headers: Map<String, Value> = KEPT
        .iter()
        .map(|name| ((*name).to_owned(), request["headers"][*name].clone()))
        .collect();
    json!({"method": request["method"], "path": path, "headers": headers, "body": request["body"]})
}

/// Where `case`'s run differs from Python: none when it replays as Python.
fn differences(case: &Value, run: &Run) -> Vec<String> {
    let mut found = Vec::new();
    let expected = &case["expected"];
    if run.result["result"] != expected["result"] {
        found.push(format!(
            "result: {} where Python gave {}",
            run.result["result"], expected["result"]
        ));
    }
    if run.stored != expected["stored"] {
        found.push(format!(
            "stored: {} where Python kept {}",
            run.stored, expected["stored"]
        ));
    }
    let exchanges = case["exchanges"].as_array().unwrap();
    let asked: Vec<Value> = run.seen.iter().map(written).collect();
    let python: Vec<Value> = exchanges
        .iter()
        .map(|exchange| expected_request(&exchange["request"]))
        .collect();
    if asked != python {
        let at = asked
            .iter()
            .zip(&python)
            .position(|(ours, theirs)| ours != theirs);
        let shown = |requests: &[Value]| -> Vec<String> {
            requests
                .iter()
                .map(|request| format!("{} {}", request["method"], request["path"]))
                .collect()
        };
        found.push(format!(
            "asked {:?} where Python asked {:?}; first differing: {}",
            shown(&asked),
            shown(&python),
            at.map_or_else(String::new, |at| format!("{} vs {}", asked[at], python[at]))
        ));
    }
    let python_waits: Vec<f64> = exchanges
        .iter()
        .filter_map(|exchange| exchange["wait"]["seconds"].as_f64())
        .collect();
    if run.waits != python_waits {
        found.push(format!(
            "waits: {:?} where Python waited {python_waits:?}",
            run.waits
        ));
    }
    found
}

/// Replays the cases of `calls`: how many replayed as Python, and how many
/// are named and differ.
async fn replayed(calls: &[&str]) -> (usize, usize) {
    let fixture: Value = serde_json::from_str(CASES).unwrap();
    let (mut replayed, mut named) = (0, 0);
    let mut wrong = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        if !calls.iter().any(|call| case["call"] == *call) {
            continue;
        }
        let name = case["name"].as_str().unwrap();
        let run = run(case).await;
        let found = differences(case, &run);
        match (
            found.is_empty(),
            NAMED.iter().any(|(named, _)| *named == name),
        ) {
            (true, false) => replayed += 1,
            (false, true) => {
                if std::env::var_os("TEAMS_SHOW_NAMED").is_some() {
                    eprintln!("NAMED {name}: {}", found.join(" | "));
                }
                named += 1;
            }
            (true, true) => wrong.push(format!("{name}: named, yet replays as Python")),
            (false, false) => wrong.push(format!("{name}: {}", found.join("\n"))),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    (replayed, named)
}

#[tokio::test]
async fn every_send_is_made_as_python_makes_it() {
    assert_eq!(replayed(&["teams_send"]).await, (44, 8));
}

#[tokio::test]
async fn every_conversation_is_created_as_python_creates_it() {
    let calls = [
        "teams_create_personal_conversation",
        "teams_create_channel_conversation",
    ];
    assert_eq!(replayed(&calls).await, (5, 0));
}

#[tokio::test]
async fn every_roster_is_read_as_python_reads_it() {
    assert_eq!(
        replayed(&["teams_get_member", "teams_list_members"]).await,
        (7, 0)
    );
}

// Python: tests/test_providers/test_teams.py::TestBotFrameworkChanges::
// test_a_timeout_in_one_conversation_makes_no_retry_in_another (RMK-2456,
// review a2157d5). One provider deletes the same event's activity in two
// conversations: the first's delete times out on every try, and the other's
// first try, which retries nothing, meets the activity gone: it is the
// refusal it says. The first's retry still reads it as deleted. Built on the
// recorded case of a delivery's retry after every try timed out, its last
// answer given to each conversation.
#[tokio::test]
async fn a_timeout_in_one_conversation_makes_no_retry_in_another() {
    let fixture: Value = serde_json::from_str(CASES).unwrap();
    let recorded = "a_delete_retried_after_every_try_timed_out_already_made";
    let cases = fixture["cases"].as_array().unwrap();
    let case = cases.iter().find(|case| case["name"] == recorded).unwrap();
    let exchanges = case["exchanges"].as_array().unwrap();
    let mut replies: Vec<Reply> = exchanges
        .iter()
        .map(|exchange| reply_of(&exchange["response"]))
        .collect();
    replies.push(reply_of(&exchanges.last().unwrap()["response"]));
    let fake = Fake::serving(replies).await;
    let pace = Pace {
        now: Arc::new(|| CLOCK),
        wait: Arc::new(|_: Duration| Box::pin(std::future::ready(()))),
    };
    let config: TeamsConfig = serde_json::from_value(case["config"].clone()).unwrap();
    let provider = BotFrameworkTeams::new(config, BotFrameworkTeamsOptions::default())
        .unwrap()
        .faked(fake.address, pace, minted(4), minted(1));
    let request = &case["request"];
    let received = request["received"].as_object().unwrap();
    provider
        .save_conversation_reference(received)
        .await
        .unwrap();
    let other = "19:other@thread.tacv2";
    let mut elsewhere = received.clone();
    let conversation = json!({"id": other, "conversationType": "channel"});
    elsewhere.insert("conversation".to_owned(), conversation);
    provider
        .save_conversation_reference(&elsewhere)
        .await
        .unwrap();
    let event = event_of(request);
    let to = request["to"].as_str().unwrap();

    let mut results = Vec::new();
    for to in [to, other, to] {
        let sent = async { json!(TeamsProvider::send(&provider, &event, to).await.unwrap()) };
        results.push(driven(Box::pin(sent), &fake).await);
    }

    assert_eq!(results[0]["success"], json!(false));
    let gone = "(ActivityNotFoundInConversation) Conversation not found.";
    assert_eq!(
        (&results[1]["success"], &results[1]["error"]),
        (&json!(false), &json!(gone))
    );
    assert_eq!(
        (&results[2]["success"], &results[2]["provider_message_id"]),
        (&json!(true), &json!("1700000000099"))
    );
}
