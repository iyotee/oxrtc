#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use oxrtc_metrics::{Format, render};

fn page(stats: &ApiStats) -> String {
    let mut out = Builder::new(10_000);
    stats.collect(&mut out);
    String::from_utf8(render(&out.finish(), Format::Prometheus)).unwrap()
}

#[test]
fn requests_are_counted_by_route_template_and_status_class() {
    let stats = ApiStats::default();
    stats.record("/api/streams", 200, 0.002);
    stats.record("/api/streams", 200, 0.3);
    stats.record("/api/streams", 404, 0.0004);
    stats.record("<unmatched>", 404, 0.0);
    let page = page(&stats);
    assert!(page.contains("oxrtc_api_requests_total{route=\"/api/streams\",code=\"2xx\"} 2"), "{page}");
    assert!(page.contains("oxrtc_api_requests_total{route=\"/api/streams\",code=\"4xx\"} 1"), "{page}");
    assert!(page.contains("oxrtc_api_requests_total{route=\"<unmatched>\",code=\"4xx\"} 1"), "{page}");
    // The histogram of a route adds its classes: three requests, cumulative buckets.
    assert!(page.contains("oxrtc_api_request_duration_seconds_count{route=\"/api/streams\"} 3"), "{page}");
    assert!(
        page.contains("oxrtc_api_request_duration_seconds_bucket{route=\"/api/streams\",le=\"0.001\"} 1"),
        "{page}"
    );
    assert!(page.contains("oxrtc_api_request_duration_seconds_bucket{route=\"/api/streams\",le=\"0.5\"} 3"), "{page}");
    assert!(page.contains("oxrtc_api_requests_in_flight 0"), "{page}");
}

#[test]
fn the_pairs_are_bounded_and_the_rest_is_counted_together() {
    let stats = ApiStats::default();
    for n in 0..(MAX_ROUTES + 50) {
        stats.record(&format!("/r{n}"), 200, 0.001);
    }
    let routes = stats.routes.lock().unwrap();
    assert!(routes.len() <= MAX_ROUTES + 1, "{}", routes.len());
    assert_eq!(routes.get(&(OTHER.to_owned(), "2xx")).map(|e| e.requests), Some(50));
    drop(routes);
    // A route already kept is still counted under its own name.
    stats.record("/r0", 200, 0.001);
    assert_eq!(stats.routes.lock().unwrap().get(&("/r0".to_owned(), "2xx")).map(|e| e.requests), Some(2));
}

#[test]
fn the_classes_cover_every_status() {
    for (status, class) in
        [(100, "1xx"), (204, "2xx"), (302, "3xx"), (401, "4xx"), (500, "5xx"), (599, "5xx"), (999, "5xx")]
    {
        assert_eq!(super::class(status), class);
    }
}
