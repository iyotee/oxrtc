use super::*;

// The registry is the process's: each test counts a kind of its own, so that
// the tests of this binary running side by side do not read each other.

fn count(kind: &str) -> u64 {
    census(CENSUS_CAP).by_kind.iter().find(|(k, _)| *k == kind).map_or(0, |(_, n)| *n)
}

#[test]
fn a_guard_counts_its_task_until_it_drops() {
    let one = register("t_guard", "one");
    let two = register("t_guard", "two");
    assert_eq!(count("t_guard"), 2);
    drop(one);
    assert_eq!(count("t_guard"), 1);
    drop(two);
    assert_eq!(count("t_guard"), 0);
    assert!(census(CENSUS_CAP).oldest.iter().all(|row| row.kind != "t_guard"));
}

#[test]
fn the_oldest_task_comes_first_with_its_label_and_age() {
    let first = register("t_order", "first/0");
    std::thread::sleep(Duration::from_millis(15));
    let second = register("t_order", "second/1");
    let rows: Vec<TaskRow> = census(CENSUS_CAP).oldest.into_iter().filter(|row| row.kind == "t_order").collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].label, "first/0");
    assert_eq!(rows[1].label, "second/1");
    assert!(rows[0].age >= rows[1].age + Duration::from_millis(10));
    drop((first, second));
}

#[test]
fn a_label_has_no_credential_no_control_character_and_a_bound() {
    let guard = register("t_label", "cam\n1 rtsp://user:hunter2@10.0.0.9/live?password=hunter2");
    let rows: Vec<TaskRow> = census(CENSUS_CAP).oldest.into_iter().filter(|row| row.kind == "t_label").collect();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].label.contains("hunter2"), "{}", rows[0].label);
    assert!(!rows[0].label.contains('\n'));
    drop(guard);
    let long = register("t_label2", &"x".repeat(500));
    let rows: Vec<TaskRow> = census(CENSUS_CAP).oldest.into_iter().filter(|row| row.kind == "t_label2").collect();
    assert_eq!(rows[0].label.chars().count(), MAX_LABEL_CHARS);
    drop(long);
}

#[tokio::test]
async fn a_named_task_is_counted_while_it_runs_and_leaves_when_it_ends() {
    let (stop, wait) = tokio::sync::oneshot::channel::<()>();
    let handle = spawn_named("t_spawn", "waiting/0", async move {
        let _ = wait.await;
        7
    });
    assert_eq!(count("t_spawn"), 1);
    let _ = stop.send(());
    assert_eq!(handle.await.ok(), Some(7));
    assert_eq!(count("t_spawn"), 0);
}

#[tokio::test]
async fn an_aborted_task_and_a_panicking_one_leave_the_census() {
    let aborted = spawn_named("t_abort", "forever", std::future::pending::<()>());
    assert_eq!(count("t_abort"), 1);
    aborted.abort();
    let _ = aborted.await;
    assert_eq!(count("t_abort"), 0);
    let panicking = spawn_named("t_panic", "boom", async { panic!("a test panic") });
    assert!(panicking.await.is_err());
    assert_eq!(count("t_panic"), 0);
}

#[tokio::test]
async fn a_tracked_future_is_counted_from_its_construction() {
    let future = track("t_track", "tracked/0", async { 1 });
    assert_eq!(count("t_track"), 1);
    assert_eq!(future.await, 1);
    assert_eq!(count("t_track"), 0);
    // A future dropped without being polled leaves too.
    drop(track("t_track", "unpolled", async { 2 }));
    assert_eq!(count("t_track"), 0);
}

#[tokio::test]
async fn the_runtime_numbers_say_what_the_runtime_holds() {
    let guard = register("t_runtime", "one");
    let numbers = runtime_numbers();
    assert_eq!(numbers.map(|n| n.workers), Some(1));
    assert!(numbers.is_some_and(|n| n.alive_tasks >= 1 || n.global_queue == 0));
    drop(guard);
}

#[test]
fn outside_a_runtime_there_are_no_numbers() {
    assert_eq!(runtime_numbers(), None);
}
