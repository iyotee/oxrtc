use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::builder::Builder;

fn page(label: &str) -> Page {
    let mut b = Builder::new(100);
    b.gauge("g", "h", &[("v", label)], 1);
    b.finish()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sixteen_concurrent_scrapes_share_one_render() {
    let scraper = Arc::new(Scraper::new(5_000));
    let renders = Arc::new(AtomicUsize::new(0));
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let (scraper, renders) = (Arc::clone(&scraper), Arc::clone(&renders));
            tokio::spawn(async move {
                scraper
                    .scrape(Format::Prometheus, &Query::default(), |_| {
                        renders.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(30));
                        page("x")
                    })
                    .await
            })
        })
        .collect();
    let mut pages = Vec::new();
    for t in tasks {
        pages.push(t.await.expect("task"));
    }
    assert_eq!(renders.load(Ordering::SeqCst), 1);
    assert!(pages.iter().all(|p| Arc::ptr_eq(p, &pages[0])), "the same page for everyone");
}

#[tokio::test]
async fn a_page_older_than_the_cache_time_is_made_again() {
    let scraper = Scraper::new(20);
    let n = AtomicUsize::new(0);
    let query = Query::default();
    let get = || {
        scraper.scrape(Format::Prometheus, &query, |_| {
            n.fetch_add(1, Ordering::SeqCst);
            page("x")
        })
    };
    get().await;
    get().await;
    assert_eq!(n.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_millis(40)).await;
    get().await;
    assert_eq!(n.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_format_and_a_query_each_have_their_own_page() {
    let scraper = Scraper::new(5_000);
    let n = AtomicUsize::new(0);
    let build = |_: &Query| {
        n.fetch_add(1, Ordering::SeqCst);
        page("x")
    };
    let a = scraper.scrape(Format::Prometheus, &Query::default(), build).await;
    let b = scraper.scrape(Format::OpenMetrics, &Query::default(), build).await;
    let q = Query::parse("path=cam").expect("query");
    let c = scraper.scrape(Format::Prometheus, &q, build).await;
    assert_eq!(n.load(Ordering::SeqCst), 3);
    assert!(b.body.ends_with(b"# EOF\n") && !a.body.ends_with(b"# EOF\n"));
    assert_eq!(a.content_type, Format::Prometheus.content_type());
    assert_eq!(c.body, a.body);
}

#[tokio::test]
async fn no_cache_time_still_renders_one_page_at_a_time() {
    let scraper = Arc::new(Scraper::new(0));
    let running = Arc::new(AtomicUsize::new(0));
    let widest = Arc::new(AtomicUsize::new(0));
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let (scraper, running, widest) = (Arc::clone(&scraper), Arc::clone(&running), Arc::clone(&widest));
            tokio::spawn(async move {
                scraper
                    .scrape(Format::Prometheus, &Query::default(), |_| {
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        widest.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(5));
                        running.fetch_sub(1, Ordering::SeqCst);
                        page("x")
                    })
                    .await
            })
        })
        .collect();
    for t in tasks {
        t.await.expect("task");
    }
    assert_eq!(widest.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn at_most_sixteen_pages_are_kept() {
    let scraper = Scraper::new(5_000);
    for i in 0..(MAX_ENTRIES + 4) {
        let q = Query::parse(&format!("path=p{i}")).expect("query");
        scraper.scrape(Format::Prometheus, &q, |_| page("x")).await;
    }
    assert_eq!(scraper.state.lock().await.entries.len(), MAX_ENTRIES);
}

#[test]
fn gzip_is_made_once_and_only_for_a_page_worth_it() {
    let big = Rendered::new("t", "a_metric{l=\"v\"} 1\n".repeat(100).into_bytes(), Losses::default());
    let first = big.gzip().expect("gzip");
    assert!(std::ptr::eq(first, big.gzip().expect("again")), "compressed once");
    assert!(first.len() < big.body.len());
    let small = Rendered::new("t", b"a 1\n".to_vec(), Losses::default());
    assert!(small.gzip().is_none());
    let noise: Vec<u8> = (0..2000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let _ = Rendered::new("t", noise, Losses::default()).gzip();
}

#[test]
fn a_warning_is_due_the_first_time_and_then_once_a_minute() {
    let t = Instant::now();
    assert!(warning_due(None, t));
    assert!(!warning_due(Some(t), t + Duration::from_secs(59)));
    assert!(warning_due(Some(t), t + Duration::from_secs(60)));
}
