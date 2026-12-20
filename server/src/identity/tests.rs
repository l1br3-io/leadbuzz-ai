//! Unit tests of the module's pure pieces: the client address and the limiter.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::connect_info::ConnectInfo;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use axum::routing::get;
use tower::ServiceExt;

use super::client_ip::{ClientIp, client_ip};
use super::rate_limit::{FakeClock, RateLimiter};

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const MINUTE: Duration = Duration::from_secs(60);
const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

fn address(value: &str) -> IpAddr {
    value.parse().expect("a valid address")
}

fn forwarded_for(values: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(
            FORWARDED_FOR,
            HeaderValue::from_str(value).expect("a valid header value"),
        );
    }
    headers
}

#[test]
fn a_loopback_peer_takes_the_last_forwarded_address() {
    let headers = forwarded_for(&["203.0.113.5, 198.51.100.7"]);

    assert_eq!(client_ip(LOOPBACK, &headers), address("198.51.100.7"));
}

#[test]
fn a_loopback_peer_without_the_header_stays_loopback() {
    for peer in ["127.0.0.1", "127.8.9.10", "::1"] {
        let peer = address(peer);
        assert_eq!(client_ip(peer, &HeaderMap::new()), peer, "{peer}");
    }
}

#[test]
fn a_peer_that_is_not_loopback_keeps_its_own_address() {
    let peer = address("203.0.113.9");

    assert_eq!(client_ip(peer, &HeaderMap::new()), peer);
    assert_eq!(client_ip(peer, &forwarded_for(&["198.51.100.7"])), peer);
}

#[test]
fn a_last_forwarded_value_that_is_not_an_address_falls_back_to_the_peer() {
    let refused = ["unknown", "203.0.113.5, unknown", "", ", "];

    for value in refused {
        assert_eq!(
            client_ip(LOOPBACK, &forwarded_for(&[value])),
            LOOPBACK,
            "{value:?}"
        );
    }
}

#[test]
fn the_last_header_line_names_the_address() {
    let headers = forwarded_for(&["203.0.113.5", "198.51.100.7, 192.0.2.1"]);

    assert_eq!(client_ip(LOOPBACK, &headers), address("192.0.2.1"));
}

#[test]
fn a_forwarded_ipv6_address_is_kept() {
    assert_eq!(
        client_ip(LOOPBACK, &forwarded_for(&["2001:db8::1"])),
        address("2001:db8::1")
    );
}

fn route_answering_the_address() -> Router {
    Router::new().route(
        "/",
        get(|ClientIp(ip): ClientIp| async move { ip.to_string() }),
    )
}

async fn answer_of(app: Router, forwarded_for: Option<&str>) -> (StatusCode, String) {
    let mut request = Request::builder().uri("/");
    if let Some(value) = forwarded_for {
        request = request.header(FORWARDED_FOR, value);
    }
    let response = app
        .oneshot(request.body(Body::empty()).expect("build request"))
        .await
        .expect("router responds");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn the_extractor_reads_the_forwarded_address_behind_the_proxy() {
    let peer = SocketAddr::new(LOOPBACK, 40000);
    let app = route_answering_the_address().layer(Extension(ConnectInfo(peer)));

    let (status, body) = answer_of(app, Some("203.0.113.5, 198.51.100.7")).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "198.51.100.7");
}

#[tokio::test]
async fn without_the_peer_address_the_extractor_is_a_server_error() {
    let (status, _) = answer_of(route_answering_the_address(), None).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

fn limiter_on(clock: &Arc<FakeClock>) -> RateLimiter {
    RateLimiter::with_clock(clock.clone())
}

#[test]
fn five_checks_of_one_key_pass_and_the_sixth_waits() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);

    for passed in 1..=5 {
        assert_eq!(
            limiter.check("198.51.100.7", 5, MINUTE),
            None,
            "check {passed}"
        );
    }
    // The bucket is empty, so one event's worth of the window must pass.
    assert_eq!(
        limiter.check("198.51.100.7", 5, MINUTE),
        Some(Duration::from_secs(12))
    );

    clock.advance(MINUTE);
    assert_eq!(limiter.check("198.51.100.7", 5, MINUTE), None);
}

#[test]
fn the_wait_is_counted_from_now() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }
    clock.advance(Duration::from_secs(5));

    assert_eq!(
        limiter.check("198.51.100.7", 5, MINUTE),
        Some(Duration::from_secs(7))
    );
}

#[test]
fn after_a_burst_one_event_is_allowed_each_interval() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }
    assert!(limiter.check("198.51.100.7", 5, MINUTE).is_some());

    clock.advance(Duration::from_secs(12));
    assert_eq!(limiter.check("198.51.100.7", 5, MINUTE), None);
    assert_eq!(
        limiter.check("198.51.100.7", 5, MINUTE),
        Some(Duration::from_secs(12))
    );
}

#[test]
fn one_key_never_blocks_another() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }

    assert_eq!(limiter.check("203.0.113.5", 5, MINUTE), None);
    assert!(limiter.check("198.51.100.7", 5, MINUTE).is_some());
}

#[test]
fn a_key_is_counted_separately_under_each_limit() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }

    assert_eq!(limiter.check("198.51.100.7", 2, MINUTE), None);
    assert_eq!(limiter.check("198.51.100.7", 2, MINUTE), None);
    assert_eq!(
        limiter.check("198.51.100.7", 2, MINUTE),
        Some(Duration::from_secs(30))
    );
}

#[test]
fn the_default_limiter_runs_on_the_real_clock() {
    let limiter = RateLimiter::new();
    let hour = Duration::from_secs(3600);

    assert_eq!(limiter.check("198.51.100.7", 1, hour), None);
    assert!(limiter.check("198.51.100.7", 1, hour).is_some());
}

#[test]
fn a_key_leaves_memory_once_its_allowance_is_back() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    limiter.check("198.51.100.7", 5, MINUTE);
    assert_eq!(limiter.tracked_keys(), 1);

    clock.advance(Duration::from_secs(70));
    limiter.check("203.0.113.5", 5, MINUTE);

    assert_eq!(limiter.tracked_keys(), 1, "only the new key is left");
}

#[test]
fn pruning_waits_for_its_interval() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    limiter.check("198.51.100.7", 5, MINUTE);

    clock.advance(Duration::from_secs(59));
    limiter.check("203.0.113.5", 5, MINUTE);
    assert_eq!(
        limiter.tracked_keys(),
        2,
        "nothing is pruned before a minute"
    );

    clock.advance(Duration::from_secs(2));
    limiter.check("192.0.2.1", 5, MINUTE);
    assert_eq!(limiter.tracked_keys(), 2, "the idle key is pruned after it");
}

#[test]
fn a_key_still_on_allowance_survives_a_prune() {
    let clock = Arc::new(FakeClock::default());
    let limiter = limiter_on(&clock);
    limiter.check("203.0.113.5", 5, MINUTE);

    clock.advance(Duration::from_secs(50));
    for _ in 0..5 {
        limiter.check("198.51.100.7", 5, MINUTE);
    }
    clock.advance(Duration::from_secs(20));
    limiter.check("192.0.2.1", 5, MINUTE);

    // One interval of the window has passed since the burst, so one is allowed.
    assert_eq!(limiter.check("198.51.100.7", 5, MINUTE), None);
    // The next opens with the following interval, 4 s away. Had the prune
    // dropped the key, its whole burst would be back and this would pass.
    assert_eq!(
        limiter.check("198.51.100.7", 5, MINUTE),
        Some(Duration::from_secs(4))
    );
}
