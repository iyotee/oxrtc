#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;
use crate::config::{Body, Method};
use crate::render::Vars;
use crate::template::Var;

fn vars() -> Vars {
    let mut vars = Vars::new();
    vars.set(Var::Stream, "cam1");
    vars.set(Var::Query, "a=1");
    vars.set(Var::ReaderType, "rtspSession");
    vars.set(Var::ReaderId, "r1");
    vars.set(Var::SourceType, "rtspSource");
    vars.set(Var::SourceId, "s1");
    vars.set(Var::ConnType, "rtspConn");
    vars.set(Var::ConnId, "c1");
    vars.set(Var::SegmentPath, "/rec/a.mp4");
    vars.set(Var::SegmentDuration, "3600");
    vars.set(Var::RtspPort, "8554");
    vars.set(Var::Group(1), "7");
    vars
}

/// The request a line is, rendered with [`vars`].
#[derive(Debug, PartialEq)]
struct Sent {
    method: &'static str,
    url: String,
    headers: Vec<(String, String)>,
    from_env: Vec<(String, String)>,
    body: Option<(String, String)>,
}

fn rule(key: &str, line: &str) -> Rule {
    match translate_command(key, line) {
        Translated::Hook(rule) => *rule,
        other => panic!("{line:?}: {other:?}"),
    }
}

fn sent(line: &str) -> Sent {
    let endpoint = Endpoint::build("t", rule("runOnRead", line).endpoint).unwrap();
    let vars = vars();
    Sent {
        method: match endpoint.method {
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Get => "GET",
        },
        url: endpoint.url.render(&vars).unwrap().expose().to_owned(),
        headers: endpoint.headers.iter().map(|(n, t)| (n.clone(), t.render(&vars))).collect(),
        from_env: endpoint.headers_env.clone(),
        body: match &endpoint.body {
            Body::Template(t) => Some((endpoint.content_type.clone().unwrap(), t.render(&vars))),
            Body::None => None,
            other => panic!("{other:?}"),
        },
    }
}

fn get(url: &str) -> Sent {
    Sent { method: "GET", url: url.to_owned(), headers: vec![], from_env: vec![], body: None }
}

const FORM: &str = "application/x-www-form-urlencoded";

fn post(url: &str, content_type: &str, body: &str) -> Sent {
    Sent { method: "POST", body: Some((content_type.to_owned(), body.to_owned())), ..get(url) }
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
}

/// Every `curl` sample of MediaMTX 1.21.3's `docs/2-features/19-hooks.md`, as
/// written there: each becomes the GET curl would send.
#[test]
fn every_sample_line_of_the_mediamtx_hooks_page_translates() {
    const H: &str = "curl http://my-custom-server/webhook?";
    const U: &str = "http://my-custom-server/webhook?";
    let conn = "conn_type=$MTX_CONN_TYPE&conn_id=$MTX_CONN_ID";
    let conn_sent = "conn_type=rtspConn&conn_id=c1";
    let source = "path=$MTX_PATH&source_type=$MTX_SOURCE_TYPE&source_id=$MTX_SOURCE_ID";
    let source_sent = "path=cam1&source_type=rtspSource&source_id=s1";
    let reader = "path=$MTX_PATH&reader_type=$MTX_READER_TYPE&reader_id=$MTX_READER_ID";
    let reader_sent = "path=cam1&reader_type=rtspSession&reader_id=r1";
    let segment = "path=$MTX_PATH&segment_path=$MTX_SEGMENT_PATH";
    let segment_sent = "path=cam1&segment_path=%2Frec%2Fa.mp4";
    for (key, query, sent_query) in [
        ("runOnConnect", conn, conn_sent),
        ("runOnDisconnect", conn, conn_sent),
        ("runOnAvailable", source, source_sent),
        ("runOnUnavailable", source, source_sent),
        ("runOnOnline", source, source_sent),
        ("runOnOffline", source, source_sent),
        ("runOnRead", reader, reader_sent),
        ("runOnUnread", reader, reader_sent),
        ("runOnRecordSegmentCreate", segment, segment_sent),
        ("runOnRecordSegmentComplete", segment, segment_sent),
    ] {
        let line = format!("{H}{query}");
        let got = rule(key, &line);
        assert!(got.notes.is_empty(), "{:?}", got.notes);
        assert_eq!(got.kind, crate::mediamtx::by_hook(key).unwrap().kind);
        assert_eq!(sent(&line), get(&format!("{U}{sent_query}")), "{key}");
    }
    // The other samples of that page start a program.
    for (key, line) in [
        ("runOnInit", "ffmpeg -i my_file.mp4 -c copy -f rtsp rtsp://localhost:8554/mypath"),
        ("runOnDemand", "ffmpeg -i my_file.mp4 -c copy -f rtsp rtsp://localhost:8554/mypath"),
    ] {
        let Translated::Unsupported(why) = translate_command(key, line) else { panic!("{key}") };
        assert!(why.contains("first word: ffmpeg") && why.contains("command hooks are not built"), "{why}");
        assert_eq!(why.contains("gate hook"), key == "runOnDemand", "{why}");
    }
}

#[test]
fn the_other_keys_of_the_mediamtx_file_have_their_answer() {
    for key in ["runOnInitRestart", "runOnReadRestart", "runOnDemandRestart", "runOnReadyRestart"] {
        assert!(matches!(translate_command(key, "yes"), Translated::Dropped(_)), "{key}");
    }
    assert!(matches!(translate_command("runOnDemandStartTimeout", "10s"), Translated::Setting("start_timeout_ms")));
    assert!(matches!(translate_command("runOnDemandCloseAfter", "10s"), Translated::Setting("close_after_ms")));
    assert!(matches!(translate_command("runOnUnDemand", ""), Translated::Dropped(_)));
    assert!(matches!(translate_command("runOnNothing", "curl http://h/"), Translated::Unsupported(_)));
    let demand = rule("runOnDemand", "curl http://h/wake?p=$MTX_PATH");
    assert!(demand.notes.iter().any(|n| n.contains("does not start a source")), "{:?}", demand.notes);
}

/// Lines a shell or MediaMTX would read in a particular way, each with exactly
/// the request curl or wget would make.
#[test]
fn awkward_lines_give_exactly_the_request_the_program_would_send() {
    let h = "http://h/x";
    let cases: Vec<(&str, Sent)> = vec![
        ("curl http://h/x", get(h)),
        ("curl  -s\t-S   http://h/x", get(h)),
        ("curl -sS -f 'http://h/x'", get(h)),
        ("/usr/bin/curl -s \"http://h/x\"", get(h)),
        ("\"C:\\tools\\curl.EXE\" -s http://h/x", get(h)),
        ("curl \\\n -s \\\n http://h/x", get(h)),
        ("curl h/x", get(h)),
        ("curl --url http://h/x --silent --show-error --output /dev/null", get(h)),
        ("curl -o NUL -g http://h/x", get(h)),
        ("curl http://h/x#frag", get(h)),
        ("curl http://h/x;", get("http://h/x;")),
        ("curl http://h/x?a=1&b=2|3", get("http://h/x?a=1&b=2|3")),
        ("curl http://h/é", get("http://h/%C3%A9")),
        ("curl -g http://h/a[1]", get("http://h/a[1]")),
        ("curl http://[::1]:9/x", get("http://[::1]:9/x")),
        ("curl 'http://h/x?p=$MTX_PATH'", get("http://h/x?p=cam1")),
        ("curl http://h/x?p=${MTX_PATH}z&g=$G1", get("http://h/x?p=cam1z&g=7")),
        ("curl http://h/x?q=$MTX_QUERY", get("http://h/x?q=a%3D1")),
        ("curl -X POST http://h/x", Sent { method: "POST", ..get(h) }),
        ("curl -XPUT http://h/x", Sent { method: "PUT", ..get(h) }),
        ("curl --request PATCH http://h/x", Sent { method: "PATCH", ..get(h) }),
        ("curl -d a=1 http://h/x", post(h, FORM, "a=1")),
        ("curl -da=1 -d b=2 http://h/x", post(h, FORM, "a=1&b=2")),
        ("curl -d '' http://h/x", post(h, FORM, "")),
        ("curl --data-raw @x http://h/x", post(h, FORM, "@x")),
        ("curl -d p=$MTX_PATH http://h/x", post(h, FORM, "p=cam1")),
        ("curl -d '{stream}' http://h/x", post(h, FORM, "{stream}")),
        ("curl -d \"a b $. $\" http://h/x", post(h, FORM, "a b $. $")),
        ("curl -d '`x` $(y)' http://h/x", post(h, FORM, "`x` $(y)")),
        (
            r#"curl -H "Content-Type: application/json" -d "{\"p\":\"$MTX_PATH\"}" http://h/x"#,
            post(h, "application/json", r#"{"p":"cam1"}"#),
        ),
        (
            r#"curl --json '{"p":1}' http://h/x"#,
            Sent { headers: pairs(&[("Accept", "application/json")]), ..post(h, "application/json", r#"{"p":1}"#) },
        ),
        (
            "curl -H 'X-A: one' -H'X-B:two {x}' --header \"X-C: $MTX_PATH\" http://h/x",
            Sent { headers: pairs(&[("X-A", "one"), ("X-B", "two {x}"), ("X-C", "cam1")]), ..get(h) },
        ),
        (
            "curl -H \"Authorization: $HOOK_TOKEN\" http://h/x",
            Sent { from_env: pairs(&[("Authorization", "HOOK_TOKEN")]), ..get(h) },
        ),
        ("curl -A agent/1 -H 'User-Agent: z' http://h/x", get(h)),
        ("wget -q -O /dev/null http://h/x", get(h)),
        ("wget -qO- http://h/x", get(h)),
        ("wget -nv --output-document=- --tries=3 -T 4 http://h/x", get(h)),
        ("wget.exe --quiet --post-data=a=1 http://h/x", post(h, FORM, "a=1")),
        (
            "wget --method=PUT --body-data a=1 --header='X-A: 1' http://h/x",
            Sent { method: "PUT", headers: pairs(&[("X-A", "1")]), ..post(h, FORM, "a=1") },
        ),
        ("wget http://h/a[1]", get("http://h/a[1]")),
    ];
    assert!(cases.len() >= 40);
    for (line, expected) in cases {
        assert_eq!(sent(line), expected, "{line:?}");
    }
}

#[test]
fn what_is_not_one_web_request_is_refused_and_no_argument_is_quoted_back() {
    let long = format!("curl http://h/x -d {}", "SECRET".repeat(700));
    let lines = [
        "curl http://h/x | grep SECRET",
        "curl http://h/x && touch SECRET",
        "curl http://h/x ; rm SECRET",
        "curl http://h/x >/tmp/SECRET",
        "curl http://h/x 2>&1",
        "curl http://h/x &",
        "curl http://h/x `echo SECRET`",
        "curl http://h/x $(echo SECRET)",
        "curl -k http://h/SECRET",
        "curl -u admin:SECRET http://h/x",
        "curl --user=admin:SECRET http://h/x",
        "curl -L http://h/SECRET",
        "curl -x http://proxy/SECRET http://h/x",
        "curl -d @/etc/SECRET http://h/x",
        "curl -F file=@SECRET http://h/x",
        "curl -o SECRET http://h/x",
        "curl -X DELETE http://h/SECRET",
        "curl -X GET -d SECRET http://h/x",
        "curl -H 'X-A:' http://h/SECRET",
        "curl -H @SECRET http://h/x",
        "curl -H 'Host: SECRET' http://h/x",
        "curl -H 'X-A: Bearer $SECRET' http://h/x",
        "curl $SECRET",
        "curl -d key=$SECRET http://h/x",
        "curl http://h/x/$HOME",
        "curl http://SECRET:pw@h/x",
        "curl http://h/x http://SECRET/y",
        "curl -s",
        "curl -m",
        "curl -m SECRET http://h/x",
        "curl ftp://h/SECRET",
        "curl http://$MTX_PATH/SECRET",
        "curl http://localhost:$RTSP_PORT/SECRET",
        "curl http://h/{a,SECRET}",
        "curl http://h/[1-9]SECRET",
        "curl 'http://h/SECRET x'",
        "curl \"http://h/SECRET",
        "curl http://h/SECRET \\",
        "curl http://h/\0SECRET",
        "curl ${ http://h/SECRET",
        "wget --no-check-certificate http://h/SECRET",
        "wget -O SECRET http://h/x",
        "wget --spider http://h/SECRET",
        "sh -c 'curl http://h/SECRET'",
        "FOO=SECRET curl http://h/x",
        "ffmpeg -i rtsp://u:SECRET@h/x out.mp4",
        &long,
    ];
    for line in lines {
        match translate_command("runOnRead", line) {
            Translated::Unsupported(why) => {
                assert!(!why.contains("SECRET") && !why.contains("pw@"), "{line:?}: {why}")
            }
            other => panic!("{line:?}: {other:?}"),
        }
    }
}

#[test]
fn timeouts_and_retries_are_carried_and_held_to_their_ranges() {
    let one = rule("runOnRead", "curl -m 1 --retry 2 http://h/x");
    assert_eq!(one.endpoint.timeout_ms, Some(1000));
    assert_eq!(one.endpoint.connect_timeout_ms, Some(1000));
    assert_eq!(one.endpoint.retries, Some(2));
    assert!(one.notes.is_empty(), "{:?}", one.notes);
    let two = rule("runOnRead", "curl --max-time 2.5 --connect-timeout 9 http://h/x");
    assert_eq!((two.endpoint.timeout_ms, two.endpoint.connect_timeout_ms), (Some(2500), Some(2500)));
    let far = rule("runOnRead", "curl -m600 --retry 50 http://h/x");
    assert_eq!((far.endpoint.timeout_ms, far.endpoint.retries), (Some(60_000), Some(10)));
    assert_eq!(far.notes.len(), 2, "{:?}", far.notes);
    let wget = rule("runOnRead", "wget --timeout=30 -t 1 http://h/x");
    assert_eq!((wget.endpoint.timeout_ms, wget.endpoint.retries), (Some(30_000), Some(0)));
    assert_eq!(rule("runOnRead", "wget -t 0 http://h/x").endpoint.retries, Some(10));
    let unlimited = rule("runOnRead", "curl -m 0 http://h/x");
    assert_eq!((unlimited.endpoint.timeout_ms, unlimited.notes.len()), (None, 1));
}

#[test]
fn a_rule_never_prints_its_request() {
    let got = format!("{:?}", translate_command("runOnRead", "curl -H 'X: SECRET' http://h/SECRET"));
    assert!(!got.contains("SECRET"), "{got}");
}
