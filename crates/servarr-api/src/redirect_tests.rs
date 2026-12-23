use proptest::prelude::*;

use super::*;

fn url(scheme: &str, host: &str, port: u16) -> url::Url {
    url::Url::parse(&format!("{scheme}://{host}:{port}/api")).unwrap()
}

fn any_url() -> impl Strategy<Value = url::Url> {
    (
        prop_oneof![Just("http"), Just("https")],
        prop_oneof![Just("a.test"), Just("b.test")],
        prop_oneof![Just(80u16), Just(443), Just(8989)],
    )
        .prop_map(|(scheme, host, port)| url(scheme, host, port))
}

proptest! {
    #[test]
    fn only_a_short_method_keeping_same_origin_chain_is_followed(
        status in prop_oneof![Just(301u16), Just(302), Just(303), Just(307), Just(308)],
        first in any_url(),
        next in any_url(),
        hops in 1usize..8,
    ) {
        let previous = vec![first.clone(); hops];
        let allowed = first.origin() == next.origin()
            && matches!(status, 307 | 308)
            && hops <= MAX_HOPS;
        prop_assert_eq!(check(status, &previous, &next).is_ok(), allowed);
    }
}

#[test]
fn each_refusal_names_its_reason() {
    let here = url("http", "a.test", 80);
    let there = url("http", "b.test", 80);
    let once = vec![here.clone()];
    assert_eq!(check(307, &once, &there), Err(OTHER_SERVER));
    assert_eq!(check(302, &once, &here), Err(CHANGES_METHOD));
    let long = vec![here.clone(); MAX_HOPS + 1];
    assert_eq!(check(307, &long, &here), Err(TOO_MANY));
}
