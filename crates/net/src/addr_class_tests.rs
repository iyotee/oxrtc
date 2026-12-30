use std::net::IpAddr;

use super::*;

fn class(text: &str) -> Class {
    classify(text.parse::<IpAddr>().unwrap())
}

#[test]
fn the_classes_are_ordered_from_the_internet_to_this_machine() {
    assert!(Class::Public < Class::Private && Class::Private < Class::LinkLocal && Class::LinkLocal < Class::Loopback);
}

#[test]
fn every_range_of_the_scale_is_placed() {
    let table = [
        ("8.8.8.8", Class::Public),
        ("1.1.1.1", Class::Public),
        ("172.15.255.255", Class::Public),
        ("172.32.0.0", Class::Public),
        ("100.63.255.255", Class::Public),
        ("100.128.0.0", Class::Public),
        ("198.17.0.1", Class::Public),
        ("198.20.0.1", Class::Public),
        ("10.0.0.1", Class::Private),
        ("172.16.0.1", Class::Private),
        ("172.31.255.254", Class::Private),
        ("192.168.1.1", Class::Private),
        ("100.64.0.1", Class::Private),
        ("100.127.255.255", Class::Private),
        ("198.18.0.1", Class::Private),
        ("192.0.0.8", Class::Private),
        ("192.0.2.1", Class::Private),
        ("224.0.0.1", Class::Private),
        ("240.0.0.1", Class::Private),
        ("255.255.255.255", Class::Private),
        ("169.254.169.254", Class::LinkLocal),
        ("169.254.0.1", Class::LinkLocal),
        ("168.63.129.16", Class::LinkLocal),
        ("100.100.100.200", Class::LinkLocal),
        ("127.0.0.1", Class::Loopback),
        ("127.255.255.254", Class::Loopback),
        ("0.0.0.0", Class::Loopback),
        ("0.1.2.3", Class::Loopback),
        ("::1", Class::Loopback),
        ("::", Class::Loopback),
        ("fe80::1", Class::LinkLocal),
        ("febf::1", Class::LinkLocal),
        ("fd00:ec2::254", Class::LinkLocal),
        ("fc00::1", Class::Private),
        ("fd12:3456::1", Class::Private),
        ("fec0::1", Class::Private),
        ("ff02::1", Class::Private),
        ("2001:db8::1", Class::Private),
        ("2606:4700::1111", Class::Public),
        ("2001:4860:4860::8888", Class::Public),
    ];
    for (text, expected) in table {
        assert_eq!(class(text), expected, "{text}");
    }
}

#[test]
fn an_ipv4_address_inside_an_ipv6_one_keeps_its_class() {
    let table = [
        ("::ffff:127.0.0.1", Class::Loopback),
        ("::ffff:7f00:1", Class::Loopback),
        ("::ffff:169.254.169.254", Class::LinkLocal),
        ("::ffff:10.0.0.1", Class::Private),
        ("::ffff:8.8.8.8", Class::Public),
        ("64:ff9b::7f00:1", Class::Loopback),
        ("64:ff9b::a9fe:a9fe", Class::LinkLocal),
        ("64:ff9b::808:808", Class::Public),
        ("64:ff9b:1::1", Class::Private),
        ("::7f00:1", Class::Loopback),
        ("::a00:1", Class::Private),
        ("2002:7f00:1::", Class::Loopback),
        ("2002:a9fe:a9fe::1", Class::LinkLocal),
        ("2002:c0a8:101::1", Class::Private),
        ("2002:808:808::1", Class::Public),
        // Teredo: the server 8.8.8.8, the client 127.0.0.1 (flipped: 80ff:fffe).
        ("2001:0:808:808:0:ffff:80ff:fffe", Class::Loopback),
        ("2001:0:7f00:1:0:ffff:f7f7:f7f7", Class::Loopback),
        ("2001:0:808:808:0:ffff:f7f7:f7f7", Class::Public),
    ];
    for (text, expected) in table {
        assert_eq!(class(text), expected, "{text}");
    }
}

#[test]
fn a_name_under_localhost_is_this_machine_whatever_its_spelling() {
    for name in ["localhost", "LOCALHOST", "localhost.", "a.b.localhost", "x.LocalHost."] {
        assert_eq!(classify_name(name), Some(Class::Loopback), "{name}");
    }
    for name in ["example.com", "localhost.example.com", "notlocalhost", "local", "", "."] {
        assert_eq!(classify_name(name), None, "{name}");
    }
}

#[test]
fn the_names_of_the_classes_are_the_words_an_error_uses() {
    let names = [Class::Public, Class::Private, Class::LinkLocal, Class::Loopback].map(Class::name);
    assert_eq!(names, ["public", "private", "link-local", "loopback"]);
}
