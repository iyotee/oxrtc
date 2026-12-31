//! The metrics page on the running server, the real path (F21O3, D166):
//! go2rtc and FFmpeg as the camera, oxrtc in process with `metrics:` on a
//! listener of its own, FFmpeg's own RTSP and HTTP clients as the readers,
//! and the page read over a real socket the way Prometheus reads it. Skipped
//! (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::process::Stdio;
use std::time::Duration;

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use tokio::process::{Child, Command};

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const TOKEN: &str = "scrape-token-7";
const ANY: &str = "127.0.0.1:0";

fn reader(tools: &Tools, url: &str, seconds: u32, rtsp: bool) -> Child {
    let mut command = Command::new(&tools.ffmpeg);
    command.args(["-hide_banner", "-v", "error"]);
    if rtsp {
        command.args(["-rtsp_transport", "tcp"]);
    }
    command
        .args(["-i", url, "-t", &seconds.to_string(), "-map", "0:v", "-c", "copy", "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// The value of the sample whose name and labels begin with `series`.
fn sample(page: &str, series: &str) -> Option<f64> {
    page.lines().find_map(|line| {
        let rest = line.strip_prefix(series)?;
        // The series ends here: a space, the label set's end, or the next label.
        matches!(rest.chars().next()?, ' ' | '}' | ',').then_some(())?;
        rest.rsplit(' ').next()?.trim().parse().ok()
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_page_on_its_own_listener_tells_the_truth_about_a_server_with_readers() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         metrics:\n  enabled: true\n  listen: \"{ANY}\"\n  token: \"{TOKEN}\"\n  cache_ms: 0\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  cam: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("h264"),
    );
    // The log's ring: its per-level counts are `oxrtc_log_messages_total`.
    let ring = std::sync::Arc::new(oxrtc_api::LogRing::default());
    let launch = oxrtc::app::Launch { logs: Some(ring.clone()), ..Default::default() };
    let app = App::start_with(&parse(&text).unwrap().0, None, launch).await.unwrap();
    for _ in 0..3 {
        ring.push_event(&oxrtc_api::LogEvent { level: "warn", time_ms: 1, module: "test", message: "x", fields: &[] });
    }
    let addresses = app.addresses();
    let (api, rtsp) = (addresses.api, addresses.rtsp);
    let metrics = addresses.metrics.expect("a listener of its own");
    assert_ne!(metrics, api);
    let bearer: &'static str = Box::leak(format!("Bearer {TOKEN}").into_boxed_str());
    let scrape = |target: &'static str| async move {
        Request::new("GET", target).header("Authorization", bearer).send(metrics).await
    };

    // Three RTSP readers and one HTTP reader.
    let mut readers = Vec::new();
    for _ in 0..3 {
        readers.push(reader(&tools, &format!("rtsp://{rtsp}/cam"), 40, true));
    }
    readers.push(reader(&tools, &format!("http://{USER}:{PASS}@{api}/api/stream.mp4?src=cam"), 40, false));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let page = loop {
        let page = scrape("/metrics").await.text();
        if sample(&page, "oxrtc_stream_ready{stream=\"cam\"") == Some(1.0)
            && sample(&page, "oxrtc_consumers{kind=\"rtsp\"").is_some_and(|n| n >= 3.0)
            && sample(&page, "oxrtc_consumers{kind=\"mp4\"").is_some_and(|n| n >= 1.0)
            // A reader is attached before its first packet leaves.
            && sample(&page, "paths_outbound_bytes{name=\"cam\"").is_some_and(|n| n > 0.0)
        {
            break page;
        }
        assert!(tokio::time::Instant::now() < deadline, "four readers are not attached: {page}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    };

    // oxrtc's own families.
    assert_eq!(sample(&page, "oxrtc_streams"), Some(1.0), "{page}");
    assert_eq!(sample(&page, "oxrtc_stream_ready{stream=\"cam\""), Some(1.0), "{page}");
    assert_eq!(sample(&page, "oxrtc_source_state{stream=\"cam\",source=\"0\",state=\"running\""), Some(1.0));
    assert_eq!(sample(&page, "oxrtc_source_state{stream=\"cam\",source=\"0\",state=\"failed\""), Some(0.0));
    assert!(sample(&page, "oxrtc_source_frames_total{stream=\"cam\"").is_some_and(|n| n > 0.0));
    assert!(sample(&page, "oxrtc_limit{limit=\"max_streams\"").is_some());
    assert!(page.contains("oxrtc_build_info{version=\""), "{page}");
    assert!(sample(&page, "oxrtc_log_messages_total{level=\"warn\"").is_some_and(|n| n >= 3.0), "{page}");
    assert_eq!(sample(&page, "oxrtc_log_messages_total{level=\"trace\""), Some(0.0), "{page}");
    // MediaMTX's: the path, its readers by type, the RTSP sessions of this
    // path, and the bytes in and out.
    assert_eq!(sample(&page, "paths{name=\"cam\",state=\"ready\""), Some(1.0));
    assert_eq!(sample(&page, "paths_readers{name=\"cam\",readerType=\"rtspSession\",state=\"ready\""), Some(3.0));
    let sessions = page.lines().filter(|l| l.starts_with("rtsp_sessions{") && l.contains("path=\"cam\"")).count();
    assert_eq!(sessions, 3, "{page}");
    let inbound = sample(&page, "paths_inbound_bytes{name=\"cam\"").expect("bytes in");
    assert!(inbound > 0.0);

    // A counter only grows, and a reader leaving does not make it fall.
    let first = sample(&page, "paths_outbound_bytes{name=\"cam\"").expect("bytes out");
    assert!(first > 0.0, "{first}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let later = scrape("/metrics").await.text();
    assert!(sample(&later, "paths_inbound_bytes{name=\"cam\"").unwrap() > inbound, "the camera's bytes grow");
    let second = sample(&later, "paths_outbound_bytes{name=\"cam\"").unwrap();
    assert!(second > first, "{second} against {first}");
    readers.remove(0).kill().await.ok();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = scrape("/metrics").await.text();
    assert!(
        sample(&after, "paths_outbound_bytes{name=\"cam\"").unwrap() >= second,
        "a counter fell when a reader left"
    );
    assert_eq!(sample(&after, "paths_readers{name=\"cam\",readerType=\"rtspSession\",state=\"ready\""), Some(2.0));

    // The filters of MediaMTX, the formats, the credential.
    let only = scrape("/metrics?type=paths").await.text();
    assert!(
        only.contains("paths{name=\"cam\"") && !only.contains("oxrtc_") && !only.contains("rtsp_sessions"),
        "{only}"
    );
    let one = scrape("/metrics?path=nothing").await.text();
    assert!(!one.contains("paths{name=\"cam\""), "{one}");
    let open = Request::new("GET", "/metrics")
        .header("Authorization", bearer)
        .header("Accept", "application/openmetrics-text; version=1.0.0")
        .send(metrics)
        .await;
    assert!(open.text().ends_with("# EOF\n"), "{}", open.text());
    assert_eq!(Request::new("GET", "/metrics").send(metrics).await.status, 401);
    assert_eq!(
        Request::new("GET", "/metrics").auth(USER, PASS).send(metrics).await.status,
        401,
        "the API's is not the page's"
    );
    assert_eq!(Request::new("GET", "/metrics").header("Authorization", bearer).send(api).await.status, 401);
    assert_eq!(
        Request::new("GET", "/metrics").auth(USER, PASS).send(api).await.status,
        404,
        "no page on the API's listener"
    );

    // Scraping ten times a second moves no reader's frame rate: the
    // delivered frames over five seconds, with and without the scraper.
    let frames = |page: &str| sample(page, "oxrtc_stream_delivered_frames_total{stream=\"cam\"").unwrap();
    let start = frames(&scrape("/metrics").await.text());
    tokio::time::sleep(Duration::from_secs(5)).await;
    let quiet = frames(&scrape("/metrics").await.text()) - start;
    let start = frames(&scrape("/metrics").await.text());
    let until = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < until {
        assert_eq!(scrape("/metrics").await.status, 200);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let busy = frames(&scrape("/metrics").await.text()) - start;
    assert!(quiet > 100.0, "{quiet} frames in five quiet seconds");
    assert!(busy >= quiet * 0.9, "scraped ten times a second the readers got {busy} frames, quiet {quiet}");

    for mut child in readers {
        child.kill().await.ok();
    }
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_on_the_apis_listener_has_its_own_credential_and_a_path_of_its_own() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         metrics:\n  enabled: true\n  path: /prom/metrics\n  token: \"{TOKEN}\"\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  cam: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("h264"),
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    assert!(app.addresses().metrics.is_none());
    let bearer: &'static str = Box::leak(format!("Bearer {TOKEN}").into_boxed_str());
    // A request the page answers with a refusal is counted by the next one.
    assert_eq!(Request::new("GET", "/metrics").header("Authorization", bearer).send(api).await.status, 401);
    let page = Request::new("GET", "/prom/metrics").header("Authorization", bearer).send(api).await;
    assert_eq!(page.status, 200, "{}", page.text());
    assert!(page.text().contains("oxrtc_api_requests_total"), "the API's own requests are counted: {}", page.text());
    // The API's credential reads the page here; the page's opens no route of the API.
    assert_eq!(Request::new("GET", "/prom/metrics").auth(USER, PASS).send(api).await.status, 200);
    assert_eq!(Request::new("GET", "/api/streams").header("Authorization", bearer).send(api).await.status, 401);
    assert!(app.shutdown().await);
}
