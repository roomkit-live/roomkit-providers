//! Read the profile a native CPU sampler actually pushes to a loopback collector.
#![cfg(all(
    any(target_os = "linux", target_os = "macos"),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]

use std::collections::BTreeMap;
use std::hint::black_box;
use std::io::Read;

use axum::Router;
use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::routing::post;
use flate2::read::GzDecoder;
use prost::Message;
use pyroscope::encode::r#gen::{google::Profile, push::PushRequest};
use roomkit_providers_pyroscope::{PyroscopeProfiler, PyroscopeProfilerOptions, SessionTags};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_session_samples_with_the_configured_labels() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (send, mut received) = mpsc::unbounded_channel();
    let app = Router::new().route(
        "/push.v1.PusherService/Push",
        post(move |headers: HeaderMap, body: Bytes| async move {
            send.send((headers, body)).unwrap();
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let options = PyroscopeProfilerOptions {
        application_name: "example".into(),
        server_address: url,
        tags: BTreeMap::from([("stage".into(), "test".into())]),
        tenant_id: Some("team".into()),
        ..Default::default()
    };
    let mut profiler = PyroscopeProfiler::new(options);
    profiler.start().unwrap();
    profiler.start().unwrap();
    {
        let _session = profiler
            .tag_session(SessionTags {
                room_id: Some("support"),
                session_id: Some("call"),
                backend: Some("local"),
                channel_id: None,
            })
            .unwrap();
        let _work = profiler
            .tag(BTreeMap::from([("work".into(), "audio".into())]))
            .unwrap();
        // Exercise CPU work on the tagged thread. Sleeping produces no samples.
        let mut value = 1_u64;
        for _ in 0..30_000_000 {
            value = black_box(value.wrapping_mul(17).wrapping_add(7));
        }
    }
    profiler.stop().unwrap();
    profiler.stop().unwrap();
    server.abort();

    let mut matched = false;
    while let Ok((headers, body)) = received.try_recv() {
        assert_eq!(headers["x-scope-orgid"], "team");
        assert_eq!(headers["content-encoding"], "gzip");
        let mut bytes = Vec::new();
        GzDecoder::new(body.as_ref())
            .read_to_end(&mut bytes)
            .unwrap();
        let push = PushRequest::decode(bytes.as_slice()).unwrap();
        for series in push.series {
            let labels: BTreeMap<_, _> = series
                .labels
                .into_iter()
                .map(|l| (l.name, l.value))
                .collect();
            assert_eq!(labels["service_name"], "example");
            assert_eq!(labels["stage"], "test");
            for sample in series.samples {
                let profile = Profile::decode(sample.raw_profile.as_slice()).unwrap();
                matched |= tagged_samples(&profile);
            }
        }
    }
    assert!(
        matched,
        "collector received no CPU sample for the tagged session"
    );
}

fn tagged_samples(profile: &Profile) -> bool {
    let text = |index: i64| {
        profile
            .string_table
            .get(usize::try_from(index).ok()?)
            .map(String::as_str)
    };
    profile.sample.iter().any(|sample| {
        let tags: BTreeMap<_, _> = sample
            .label
            .iter()
            .filter_map(|l| Some((text(l.key)?, text(l.str)?)))
            .collect();
        tags.get("room_id") == Some(&"support")
            && tags.get("session_id") == Some(&"call")
            && tags.get("backend") == Some(&"local")
            && tags.get("work") == Some(&"audio")
            && !tags.contains_key("channel_id")
    })
}
