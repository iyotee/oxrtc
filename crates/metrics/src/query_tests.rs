use super::*;

#[test]
fn type_and_filters_are_read_like_go_reads_them() {
    let q = Query::parse("type=rtsp_sessions&rtsp_session=a%2Fb+c&path=cam&unknown=1").expect("query");
    assert_eq!(q.kind, TypeFilter::Only(Section::RtspSession));
    assert_eq!(q.filter(Section::RtspSession), Some("a/b c"));
    assert_eq!(q.filter(Section::Paths), Some("cam"));
    assert_eq!(q.filter(Section::SrtConn), None);
    assert!(q.any_filter() && q.is_filtered());
}

#[test]
fn the_first_value_wins_and_an_empty_one_is_no_filter() {
    let q = Query::parse("path=first&path=second&srt_conn=&type=&type=paths").expect("query");
    assert_eq!(q.filter(Section::Paths), Some("first"));
    assert_eq!(q.filter(Section::SrtConn), None);
    assert_eq!(q.kind, TypeFilter::Any, "the first type is the empty one");
    assert!(!Query::parse("").expect("empty").is_filtered());
}

#[test]
fn a_type_that_names_nothing_is_nothing() {
    assert_eq!(Query::parse("type=bogus").expect("q").kind, TypeFilter::Nothing);
    assert_eq!(Query::parse("type=PATHS").expect("q").kind, TypeFilter::Nothing);
    for s in Section::ALL {
        assert_eq!(Query::parse(&format!("type={}", s.type_name())).expect("q").kind, TypeFilter::Only(s));
    }
}

#[test]
fn a_pair_with_a_bad_escape_or_a_semicolon_is_dropped() {
    let q = Query::parse("path=%zz&hls_muxer=ok&srt_conn=a;b&rtmp_conn=%4").expect("query");
    assert_eq!(q.filter(Section::Paths), None);
    assert_eq!(q.filter(Section::HlsMuxer), Some("ok"));
    assert_eq!(q.filter(Section::SrtConn), None);
    assert_eq!(q.filter(Section::RtmpConn), None);
}

#[test]
fn bounds_refuse_without_naming_the_value() {
    assert_eq!(Query::parse(&"a".repeat(MAX_QUERY + 1)), Err(QueryError::TooLong));
    let many = (0..=MAX_PAIRS).map(|i| format!("k{i}=1")).collect::<Vec<_>>().join("&");
    assert_eq!(Query::parse(&many), Err(QueryError::TooManyPairs));
    let long = format!("path={}", "x".repeat(MAX_VALUE + 1));
    let err = Query::parse(&long).expect_err("too long");
    assert_eq!(err, QueryError::ValueTooLong("path"));
    assert!(!err.to_string().contains("xxx"));
    assert!(Query::parse(&format!("path={}", "x".repeat(MAX_VALUE))).is_ok());
}

#[test]
fn equal_queries_have_equal_cache_keys() {
    let a = Query::parse("path=cam&type=paths").expect("a");
    let b = Query::parse("type=paths&path=cam&noise=1").expect("b");
    assert_eq!(a.cache_key(), b.cache_key());
    assert_ne!(a.cache_key(), Query::parse("path=other&type=paths").expect("c").cache_key());
    assert_ne!(a.cache_key(), Query::default().cache_key());
}
