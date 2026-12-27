use serde_saphyr::Binary;

#[cfg(feature = "serialize")]
#[test]
fn binary_always_writes_a_tagged_scalar() {
    use serde::Serialize;
    use serde_saphyr::{FlowSeq, Tagged, to_string};

    #[derive(Serialize)]
    struct Packet<'a> {
        data: Binary<&'a [u8]>,
    }

    let packet = Packet {
        data: Binary(&[0, 255]),
    };
    assert_eq!(to_string(&packet).unwrap(), "data: !!binary AP8=\n");
    assert_eq!(to_string(&packet.data).unwrap(), "!!binary AP8=\n");
    let items = [Binary(&[] as &[u8]), packet.data];
    assert_eq!(
        to_string(&items).unwrap(),
        "- !!binary ''\n- !!binary AP8=\n"
    );
    assert_eq!(
        to_string(&FlowSeq(items)).unwrap(),
        "[!!binary '', !!binary AP8=]\n"
    );
    let conflict = Tagged(packet.data, Some("!other".into()));
    assert!(to_string(&conflict).is_err());

    // Ordinary Serde byte buffers retain their root sequence representation.
    let plain = serde_bytes::Bytes::new(&[0, 255]);
    assert_eq!(to_string(&plain).unwrap(), "- 0\n- 255\n");
    let empty = std::collections::BTreeMap::from([("data", serde_bytes::Bytes::new(&[]))]);
    assert_eq!(to_string(&empty).unwrap().trim_end(), "data: !!binary");
}

#[cfg(feature = "deserialize")]
#[test]
fn binary_requires_the_resolved_tag() {
    use serde_saphyr::{Error, from_str};

    for yaml in [
        "AQID",
        "'AQID'",
        "[1, 2, 3]",
        "!binary AQID",
        "!!str AQID",
        "%TAG !! !\n--- !!binary AQID",
    ] {
        let err = from_str::<Binary<Vec<u8>>>(yaml).unwrap_err();
        assert!(matches!(
            err.without_snippet(),
            Error::BytesNotSupportedMissingBinaryTag { .. }
        ));
    }
    assert_eq!(from_str::<Vec<u8>>("[1, 2, 3]").unwrap(), [1, 2, 3]);
    let err = from_str::<Binary<Vec<u8>>>("!!binary AQ=A").unwrap_err();
    assert!(matches!(
        err.without_snippet(),
        Error::InvalidBinaryBase64 { .. }
    ));
}

#[cfg(feature = "deserialize")]
#[test]
fn binary_respects_tag_policy_before_decoding() {
    use serde_saphyr::{Error, TagPolicy, from_str, from_str_with_options, options};

    for tag in [
        "!!binary",
        "!<tag:yaml.org,2002:binary>",
        "%TAG !b! tag:yaml.org,2002:\n--- !b!binary",
    ] {
        let yaml = format!("{tag} AQID");
        let data: Binary<[u8; 3]> = from_str(&yaml).unwrap();
        assert_eq!(data.0, [1, 2, 3]);
        for policy in [
            TagPolicy::RejectBinary,
            TagPolicy::RejectUnsupportedAndBinary,
            TagPolicy::Reject,
        ] {
            for input in [&yaml, &format!("{tag} AQ=A")] {
                let opts = options! { tag_policy: policy, ignore_binary_tag_for_string: true };
                let err = from_str_with_options::<Binary<Vec<u8>>>(input, opts).unwrap_err();
                assert!(matches!(err.without_snippet(), Error::TagNotAllowed { .. }));
            }
        }
    }
}

#[cfg(feature = "deserialize")]
#[test]
fn conversion_checks_length_and_utf8() {
    use serde_saphyr::from_str;

    for yaml in ["!!binary AQI=", "!!binary AQIDBA=="] {
        let err = from_str::<Binary<[u8; 3]>>(yaml).unwrap_err();
        assert!(err.to_string().contains("[u8; 3]"));
    }
    assert!(from_str::<Binary<String>>("!!binary /w==").is_err());
    let text: Binary<String> = from_str("!!binary |\n  SGVs\n  bG8=\n").unwrap();
    assert_eq!(text.0, "Hello");
}

#[cfg(all(feature = "serialize", feature = "deserialize"))]
#[test]
fn owned_buffers_round_trip_without_serde_bounds_on_the_buffer() {
    use serde_saphyr::{from_str, to_string};
    use std::borrow::Cow;
    use std::rc::Rc;
    use std::sync::Arc;

    fn check<T: AsRef<[u8]> + TryFrom<Vec<u8>>>() {
        let value: Binary<T> = from_str("!!binary AP8=").unwrap();
        assert_eq!(value.0.as_ref(), &[0, 255]);
        assert_eq!(to_string(&value).unwrap(), "!!binary AP8=\n");
    }

    check::<Vec<u8>>();
    check::<[u8; 2]>();
    check::<Box<[u8]>>();
    check::<Rc<[u8]>>();
    check::<Arc<[u8]>>();
    check::<Cow<'static, [u8]>>();
}

#[cfg(all(feature = "serialize", feature = "deserialize"))]
#[test]
fn empty_and_null_like_payloads_are_present_in_flow_collections() {
    use serde_saphyr::{FlowSeq, from_str, to_string};

    let items = vec![Some(Binary(vec![])), Some(Binary(vec![0x9eu8, 0xe9, 0x65]))];
    let yaml = to_string(&FlowSeq(&items)).unwrap();
    assert_eq!(yaml, "[!!binary '', !!binary null]\n");
    let decoded: Vec<Option<Binary<Vec<u8>>>> = from_str(&yaml).unwrap();
    assert_eq!(decoded, items);
}

#[cfg(all(feature = "serialize", feature = "deserialize"))]
#[test]
fn binary_mapping_keys_round_trip() {
    use serde_saphyr::{FlowMap, from_str, to_string};
    use std::collections::BTreeMap;

    let map = BTreeMap::from([(Binary([1u8, 2, 3]), 42)]);
    let block = to_string(&map).unwrap();
    let flow = to_string(&FlowMap(&map)).unwrap();
    assert_eq!(block, "!!binary AQID: 42\n");
    assert_eq!(flow, "{!!binary AQID: 42}\n");
    for yaml in [block, flow] {
        let decoded: BTreeMap<Binary<[u8; 3]>, i32> = from_str(&yaml).unwrap();
        assert_eq!(decoded, map);
    }
}

#[cfg(feature = "deserialize")]
mod buffered {
    use super::Binary;
    use serde::Deserialize;
    use serde_saphyr::{Error, TagPolicy, from_str, from_str_with_options, options};

    #[derive(Debug, Deserialize, PartialEq)]
    #[cfg_attr(feature = "serialize", derive(serde::Serialize))]
    #[serde(tag = "kind")]
    enum Message {
        Data { payload: Binary<Vec<u8>> },
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[cfg_attr(feature = "serialize", derive(serde::Serialize))]
    struct Body<T> {
        payload: T,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[cfg_attr(feature = "serialize", derive(serde::Serialize))]
    struct Envelope<T> {
        #[serde(flatten)]
        body: Body<T>,
    }

    #[test]
    fn internal_tag_and_flatten_preserve_binary_scalars() {
        let msg: Message = from_str("kind: Data\npayload: !!binary AQID\n").unwrap();
        assert_eq!(
            msg,
            Message::Data {
                payload: Binary(vec![1, 2, 3])
            }
        );
        let packet: Envelope<Binary<[u8; 2]>> = from_str("payload: !!binary AP8=").unwrap();
        assert_eq!(packet.body.payload.0, [0, 255]);

        #[cfg(feature = "serialize")]
        {
            use serde_saphyr::to_string;

            let yaml = to_string(&msg).unwrap();
            assert_eq!(from_str::<Message>(&yaml).unwrap(), msg);
            let yaml = to_string(&packet).unwrap();
            assert_eq!(
                from_str::<Envelope<Binary<[u8; 2]>>>(&yaml).unwrap(),
                packet
            );
        }
    }

    #[test]
    fn path_adapter_preserves_buffered_binary_values() {
        let yaml = "kind: Data\npayload: !!binary AP8=\n";
        let msg: Message = serde_saphyr::with_deserializer_from_str(yaml, |de| {
            serde_path_to_error::deserialize(de).map_err(|err| err.into_inner())
        })
        .unwrap();
        assert_eq!(
            msg,
            Message::Data {
                payload: Binary(vec![0, 255])
            }
        );
    }

    #[test]
    fn flattened_binary_keys_retain_their_tag() {
        #[derive(Deserialize)]
        struct Fields {
            name: String,
            #[serde(flatten)]
            entries: std::collections::BTreeMap<Binary<[u8; 2]>, u8>,
        }

        let fields: Fields = from_str("name: sample\n!!binary AP8=: 42").unwrap();
        assert_eq!(fields.name, "sample");
        assert_eq!(fields.entries[&Binary([0, 255])], 42);
        assert!(from_str::<Fields>("name: sample\nAP8=: 42").is_err());
    }

    #[test]
    fn binary_field_names_follow_the_struct_key_policy() {
        let yaml = "!!binary cGF5bG9hZA==: 42";
        let err = from_str::<Body<u8>>(yaml).unwrap_err();
        assert!(matches!(
            err.without_snippet(),
            Error::TaggedStructFieldName { .. }
        ));

        let opts = options! { reject_tagged_field_names: false };
        let body: Body<u8> = from_str_with_options(yaml, opts).unwrap();
        assert_eq!(body.payload, 42);
    }

    #[test]
    fn untagged_enum_distinguishes_bytes_from_text() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(untagged)]
        enum Payload {
            Data(Binary<[u8; 2]>),
            Text(String),
        }

        let data: Payload = from_str("!!binary SGk=").unwrap();
        assert_eq!(data, Payload::Data(Binary(*b"Hi")));
        let text: Payload = from_str("Hi").unwrap();
        assert_eq!(text, Payload::Text("Hi".into()));
        assert!(from_str::<Payload>("[72, 105]").is_err());
    }

    #[test]
    fn replay_requires_the_tag_and_respects_rejection_before_decoding() {
        for value in ["AQID", "!!str AQID", "!binary AQID", "[1, 2, 3]"] {
            let yaml = format!("payload: {value}");
            assert!(from_str::<Envelope<Binary<Vec<u8>>>>(&yaml).is_err());
            assert!(from_str::<Message>(&format!("kind: Data\n{yaml}")).is_err());
        }
        for value in ["AQID", "AQ=A"] {
            let yaml = format!("kind: Data\npayload: !!binary {value}");
            let opts = options! { tag_policy: TagPolicy::RejectBinary };
            let err = from_str_with_options::<Message>(&yaml, opts).unwrap_err();
            assert!(matches!(err.without_snippet(), Error::TagNotAllowed { .. }));
        }
    }

    #[test]
    fn text_targets_and_explicit_base64_mode() {
        let yaml = "payload: !!binary SGk=";
        let text: Envelope<String> = from_str(yaml).unwrap();
        assert_eq!(text.body.payload, "Hi");
        let json: serde_json::Value = from_str(yaml).unwrap();
        assert_eq!(json["payload"], "Hi");

        let opts = options! { ignore_binary_tag_for_string: true };
        let raw: Envelope<serde_json::Value> = from_str_with_options(yaml, opts.clone()).unwrap();
        assert_eq!(raw.body.payload, "SGk=");
        let direct: Body<Binary<String>> = from_str_with_options(yaml, opts.clone()).unwrap();
        assert_eq!(direct.payload.0, "Hi");
        assert!(from_str_with_options::<Envelope<Binary<String>>>(yaml, opts).is_err());
    }
}
