//! What the settings make of a proxy, and whose word is taken for its.

use crate::ui::fixture::*;

#[test]
fn proxy_auth_is_off_unless_configured() {
    assert!(
        crate::ui::ProxyAuth::from_config("", &[])
            .unwrap()
            .is_none()
    );
    assert!(
        crate::ui::ProxyAuth::from_config("  ", &[])
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_proxy_header_without_a_proxy_is_refused() {
    let err = crate::ui::ProxyAuth::from_config("Remote-User", &[])
        .err()
        .unwrap();
    assert!(err.contains("proxy_auth_from is empty"), "{err}");
}

#[test]
fn a_proxy_without_a_header_is_refused() {
    let err = crate::ui::ProxyAuth::from_config("", &["10.0.0.1".into()])
        .err()
        .unwrap();
    assert!(err.contains("proxy_auth_header is empty"), "{err}");
}

#[test]
fn a_proxy_range_covering_every_address_is_refused() {
    for everyone in ["0.0.0.0/0", "::/0"] {
        let err =
            crate::ui::ProxyAuth::from_config("Remote-User", &["10.0.0.1".into(), everyone.into()])
                .err()
                .unwrap();
        assert!(err.contains("covers every address"), "{everyone}: {err}");
    }
}

#[test]
fn a_bad_proxy_setting_is_refused_not_dropped() {
    use crate::ui::ProxyAuth;
    assert!(ProxyAuth::from_config("Remote User", &["10.0.0.1".into()]).is_err());
    assert!(ProxyAuth::from_config("Remote-User", &["not an address".into()]).is_err());
    assert!(
        ProxyAuth::from_config("Remote-User", &["junk".into(), "172.18.0.0/16".into()]).is_err()
    );
}

/// An entry written as an IPv4-mapped IPv6 address matches the IPv4 peer it
/// maps, as the peer is compared in that form.
#[test]
fn a_mapped_proxy_entry_is_its_ipv4_address() {
    let proxy = crate::ui::ProxyAuth::from_config("Remote-User", &["::ffff:172.18.0.5".into()])
        .unwrap()
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("remote-user", "alice".parse().unwrap());
    let mut ext = axum::http::Extensions::new();
    ext.insert(axum::extract::ConnectInfo(
        "172.18.0.5:1".parse::<std::net::SocketAddr>().unwrap(),
    ));
    assert_eq!(
        proxy.user(&headers, &ext),
        crate::ui::routes::_outside::ui::Vouch::Named("alice")
    );
}

#[test]
fn proxy_auth_believes_one_header_from_the_proxy() {
    use crate::ui::ProxyAuth;
    let proxy = ProxyAuth::from_config("Remote-User", &["172.18.0.0/16".into()])
        .unwrap()
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("remote-user", "alice".parse().unwrap());
    let at = |peer: &str| {
        let mut ext = axum::http::Extensions::new();
        ext.insert(axum::extract::ConnectInfo(
            peer.parse::<std::net::SocketAddr>().unwrap(),
        ));
        ext
    };
    use crate::ui::routes::_outside::ui::Vouch;
    assert_eq!(
        proxy.user(&headers, &at("172.18.0.5:1")),
        Vouch::Named("alice")
    );
    assert_eq!(
        proxy.user(&headers, &at("[::ffff:172.18.0.5]:1")),
        Vouch::Named("alice")
    );
    assert_eq!(proxy.user(&headers, &at("172.19.0.5:1")), Vouch::Absent);
    headers.insert("remote-user", "alice,admin".parse().unwrap());
    assert_eq!(proxy.user(&headers, &at("172.18.0.5:1")), Vouch::Unusable);
    assert_eq!(proxy.user(&headers, &at("172.19.0.5:1")), Vouch::Absent);
}
