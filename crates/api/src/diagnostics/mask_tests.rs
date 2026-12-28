use super::*;

const CONFIG: &str = "\
api:
  listen: 127.0.0.1:1984  # source 1: x.yaml
  username: alice  # source 1: x.yaml
  password: ***  # source 1: x.yaml
metrics:
  username: 'bob smith'  # source 1: x.yaml
webrtc:
  ice_servers:
    - username: carol  # default
      credential: ***  # source 1: x.yaml
rtsp:
  publish_username: \"dan # x\"  # source 2: y.yaml
  users_note: ab  # default
";

#[test]
fn the_value_of_every_key_naming_a_user_is_masked_and_its_comment_kept() {
    let (names, masked) = Names::mask_config(CONFIG);
    assert!(masked.contains("  username: ***  # source 1: x.yaml\n"), "{masked}");
    assert!(masked.contains("metrics:\n  username: ***  # source 1: x.yaml\nwebrtc"), "{masked}");
    assert!(masked.contains("    - username: ***  # default\n"), "{masked}");
    assert!(masked.contains("  publish_username: ***  # source 2: y.yaml\n"), "{masked}");
    assert!(masked.contains("  users_note: ***  # default\n"), "{masked}");
    for name in ["alice", "bob smith", "carol", "dan # x"] {
        assert!(!masked.contains(name), "{name}: {masked}");
    }
    assert!(masked.contains("listen: 127.0.0.1:1984  # source 1: x.yaml"), "other keys are untouched");
    assert_eq!(names.0, vec!["ab", "alice", "bob smith", "carol", "dan # x"]);
}

#[test]
fn a_name_is_hidden_wherever_it_stands_as_a_whole_word() {
    let (names, _) = Names::mask_config(CONFIG);
    let text = "login failed for alice from 10.0.0.2\nalice,carol; (bob smith) alice_2 malice Alice ab";
    let scrubbed = names.scrub(text);
    assert_eq!(scrubbed, "login failed for *** from 10.0.0.2\n***,***; (***) alice_2 malice Alice ab");
}

#[test]
fn a_short_name_is_masked_in_the_configuration_only() {
    let (names, masked) = Names::mask_config("api:\n  username: ab\n");
    assert!(masked.contains("username: ***"));
    assert_eq!(names.scrub("ab cab ab"), "ab cab ab");
}

#[test]
fn a_masked_or_empty_value_is_not_a_name() {
    let (names, masked) = Names::mask_config("api:\n  username: ***  # source 1: x\n  user: ''\n");
    assert!(names.0.is_empty());
    assert!(masked.contains("username: ***  # source 1: x"));
}

#[test]
fn a_name_inside_another_is_not_hidden() {
    let names = Names(vec!["root".to_owned()]);
    assert_eq!(names.scrub("rooted root. groot root"), "rooted ***. groot ***");
}
