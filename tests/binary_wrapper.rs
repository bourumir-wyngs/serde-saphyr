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
    let err = from_str::<Binary<String>>("!!binary /w==").unwrap_err();
    let message = err.without_snippet().to_string();
    assert!(message.contains("1 byte"));
    assert!(!message.contains("1 bytes"));
    assert!(message.contains("a UTF-8 string"));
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
#[test]
fn aliases_replay_the_binary_tag() {
    let yaml = "- &blob !!binary AP8=\n- *blob\n";
    let pair: [Binary<[u8; 2]>; 2] = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(pair, [Binary([0, 255]); 2]);
}

#[cfg(all(feature = "serialize", feature = "deserialize"))]
#[test]
fn long_binary_keys_use_explicit_key_syntax() {
    use serde_saphyr::{from_str, to_string};
    use std::collections::BTreeMap;

    let map = BTreeMap::from([(Binary(vec![0xffu8; 769]), 42)]);
    let yaml = to_string(&map).unwrap();
    assert!(yaml.starts_with("? !!binary "));
    let decoded: BTreeMap<Binary<Vec<u8>>, i32> = from_str(&yaml).unwrap();
    assert_eq!(decoded, map);
}

#[cfg(all(feature = "serialize", feature = "deserialize"))]
#[test]
fn external_enum_payload_round_trips() {
    #[derive(Debug, serde::Serialize, serde::Deserialize, PartialEq)]
    enum Payload {
        Data(Binary<[u8; 2]>),
    }

    let data = Payload::Data(Binary([0, 255]));
    let yaml = serde_saphyr::to_string(&data).unwrap();
    assert_eq!(yaml, "Data: !!binary AP8=\n");
    assert_eq!(serde_saphyr::from_str::<Payload>(&yaml).unwrap(), data);
}

#[cfg(feature = "deserialize")]
#[test]
fn json_strings_and_arrays_are_not_binary() {
    let err = serde_json::from_str::<Binary<Vec<u8>>>(r#""private""#).unwrap_err();
    assert!(!err.to_string().contains("private"));
    assert!(serde_json::from_str::<Binary<Vec<u8>>>("[0,255]").is_err());
    #[cfg(feature = "serialize")]
    assert_eq!(serde_json::to_string(&Binary([0, 255])).unwrap(), "[0,255]");
}

#[cfg(feature = "deserialize")]
#[test]
fn binary_formats_receive_a_byte_buffer_hint() {
    use serde::de::{Deserialize, Deserializer, Error, Visitor};

    // Model a non-self-describing format without adding a format dependency.
    struct BytesOnly;

    impl<'de> Deserializer<'de> for BytesOnly {
        type Error = serde::de::value::Error;

        fn is_human_readable(&self) -> bool {
            false
        }

        fn deserialize_newtype_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            visitor.visit_newtype_struct(self)
        }

        fn deserialize_byte_buf<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            v.visit_bytes(&[0, 255])
        }

        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(Self::Error::custom("expected a type hint"))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
            option unit unit_struct seq tuple tuple_struct map struct enum identifier ignored_any
        }
    }

    let value = Binary::<Vec<u8>>::deserialize(BytesOnly).unwrap();
    assert_eq!(value.0, [0, 255]);
}

#[cfg(feature = "deserialize")]
mod buffered {
    use super::Binary;
    use serde::Deserialize;
    use serde_saphyr::{
        Error, Options, TagPolicy, from_str, from_str_with_options, options,
        with_deserializer_from_str_with_options,
    };

    fn byte_options() -> Options {
        options! { preserve_binary_in_enums_and_flatten: true }
    }

    fn with_bytes<'de, T: Deserialize<'de>>(yaml: &'de str) -> Result<T, Error> {
        from_str_with_options(yaml, byte_options())
    }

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
        let msg: Message = with_bytes("kind: Data\npayload: !!binary AQID\n").unwrap();
        assert_eq!(
            msg,
            Message::Data {
                payload: Binary(vec![1, 2, 3])
            }
        );
        let packet: Envelope<Binary<[u8; 2]>> = with_bytes("payload: !!binary AP8=").unwrap();
        assert_eq!(packet.body.payload.0, [0, 255]);

        #[cfg(feature = "serialize")]
        {
            use serde_saphyr::to_string;

            let yaml = to_string(&msg).unwrap();
            assert_eq!(with_bytes::<Message>(&yaml).unwrap(), msg);
            let yaml = to_string(&packet).unwrap();
            let decoded: Envelope<Binary<[u8; 2]>> = with_bytes(&yaml).unwrap();
            assert_eq!(decoded, packet);
        }
    }

    #[test]
    fn path_adapter_preserves_buffered_binary_values() {
        let yaml = "kind: Data\npayload: !!binary AP8=\n";
        let msg: Message = with_deserializer_from_str_with_options(yaml, byte_options(), |de| {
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
    fn ignored_adapter_preserves_buffered_binary_values() {
        let yaml = "payload: !!binary AP8=";
        type Packet = Envelope<Binary<Vec<u8>>>;
        let packet: Packet = with_deserializer_from_str_with_options(yaml, byte_options(), |de| {
            serde_ignored::deserialize(de, |_| {})
        })
        .unwrap();
        assert_eq!(packet.body.payload.0, [0, 255]);
    }

    #[test]
    fn adjacent_content_before_discriminator_retains_bytes() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", content = "payload")]
        enum Part {
            Data(Binary<Vec<u8>>),
        }

        let part: Part = with_bytes("payload: !!binary AP8=\nkind: Data").unwrap();
        assert_eq!(part, Part::Data(Binary(vec![0, 255])));
    }

    #[test]
    fn flattened_binary_keys_retain_their_tag() {
        #[derive(Deserialize)]
        struct Fields {
            name: String,
            #[serde(flatten)]
            entries: std::collections::BTreeMap<Binary<[u8; 2]>, u8>,
        }

        let fields: Fields = with_bytes("name: sample\n!!binary AP8=: 42").unwrap();
        assert_eq!(fields.name, "sample");
        assert_eq!(fields.entries[&Binary([0, 255])], 42);
        assert!(with_bytes::<Fields>("name: sample\nAP8=: 42").is_err());
    }

    #[test]
    fn binary_field_names_follow_the_struct_key_policy() {
        let yaml = "!!binary cGF5bG9hZA==: 42";
        let err = from_str::<Body<u8>>(yaml).unwrap_err();
        assert!(matches!(
            err.without_snippet(),
            Error::TaggedStructFieldName { .. }
        ));

        for enabled in [false, true] {
            let opts = options! {
                reject_tagged_field_names: false,
                preserve_binary_in_enums_and_flatten: enabled,
            };
            let body: Body<u8> = from_str_with_options(yaml, opts).unwrap();
            assert_eq!(body.payload, 42);
        }
    }

    #[test]
    fn untagged_enum_distinguishes_bytes_from_text() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(untagged)]
        enum Payload {
            Data(Binary<[u8; 2]>),
            Text(String),
        }

        let default: Payload = from_str("!!binary SGk=").unwrap();
        assert_eq!(default, Payload::Text("Hi".into()));
        let data: Payload = with_bytes("!!binary SGk=").unwrap();
        assert_eq!(data, Payload::Data(Binary(*b"Hi")));
        let text: Payload = with_bytes("Hi").unwrap();
        assert_eq!(text, Payload::Text("Hi".into()));
        assert!(with_bytes::<Payload>("[72, 105]").is_err());
    }

    #[test]
    fn replay_requires_the_tag_and_respects_rejection_before_decoding() {
        for value in ["AQID", "!!str AQID", "!binary AQID", "[1, 2, 3]"] {
            let yaml = format!("payload: {value}");
            assert!(with_bytes::<Envelope<Binary<Vec<u8>>>>(&yaml).is_err());
            assert!(with_bytes::<Message>(&format!("kind: Data\n{yaml}")).is_err());
        }
        for value in ["AQID", "AQ=A"] {
            let yaml = format!("kind: Data\npayload: !!binary {value}");
            let opts = options! {
                preserve_binary_in_enums_and_flatten: true,
                tag_policy: TagPolicy::RejectBinary,
            };
            let err = from_str_with_options::<Message>(&yaml, opts).unwrap_err();
            assert!(matches!(err.without_snippet(), Error::TagNotAllowed { .. }));
        }
    }

    #[test]
    fn default_string_and_json_results_are_unchanged() {
        let yaml = "payload: !!binary SGk=";
        let text: Envelope<String> = from_str(yaml).unwrap();
        assert_eq!(text.body.payload, "Hi");
        let json: Envelope<serde_json::Value> = from_str(yaml).unwrap();
        assert_eq!(json.body.payload, "Hi");

        assert!(with_bytes::<Envelope<serde_json::Value>>(yaml).is_err());
        let direct: serde_json::Value = with_bytes(yaml).unwrap();
        assert_eq!(direct["payload"], "Hi");

        let opts = options! { ignore_binary_tag_for_string: true };
        let raw: Envelope<serde_json::Value> = from_str_with_options(yaml, opts.clone()).unwrap();
        assert_eq!(raw.body.payload, "SGk=");
        let direct: Body<Binary<String>> = from_str_with_options(yaml, opts).unwrap();
        assert_eq!(direct.payload.0, "Hi");
    }

    #[test]
    fn binary_text_errors_explain_the_opt_in_without_exposing_decoded_text() {
        let flat = from_str::<Envelope<Binary<String>>>("payload: !!binary SGk=").unwrap_err();
        let tagged = from_str::<Message>("kind: Data\npayload: !!binary SGk=").unwrap_err();
        for err in [flat, tagged] {
            assert!(matches!(
                err.original_error(),
                Error::SerdeInvalidType { .. }
            ));
            let message = err.without_snippet().to_string();
            assert!(message.contains("!!binary"));
            assert!(message.contains("preserve_binary_in_enums_and_flatten: true"));
            assert!(!message.contains("Hi"));
            let user = err.render_with_formatter(&serde_saphyr::UserMessageFormatter);
            assert!(user.contains("!!binary"));
            assert!(!user.contains("preserve_binary_in_enums_and_flatten"));
        }
    }

    #[test]
    fn binary_utf8_error_distinguishes_preserving_bytes_from_keeping_base64() {
        let yaml = "payload: !!binary AP8=";
        let err = from_str::<Envelope<Binary<Vec<u8>>>>(yaml).unwrap_err();
        assert!(matches!(err.original_error(), Error::BinaryNotUtf8 { .. }));
        assert!(err.location().is_some());
        let message = err.without_snippet().to_string();
        assert!(message.contains("preserve_binary_in_enums_and_flatten: true"));
        assert!(message.contains("ignore_binary_tag_for_string: true"));
        let user = err.render_with_formatter(&serde_saphyr::UserMessageFormatter);
        assert!(!user.contains("preserve_binary_in_enums_and_flatten"));
        assert!(!user.contains("ignore_binary_tag_for_string"));
    }

    #[test]
    fn default_utf8_validation_includes_ignored_buffered_fields() {
        let yaml = "payload: !!binary AP8=";
        let err = from_str::<Envelope<String>>(yaml).unwrap_err();
        assert!(matches!(err.without_snippet(), Error::BinaryNotUtf8 { .. }));
        let err = from_str::<Envelope<serde_bytes::ByteBuf>>(yaml).unwrap_err();
        assert!(matches!(err.without_snippet(), Error::BinaryNotUtf8 { .. }));
        let bytes: Envelope<serde_bytes::ByteBuf> = with_bytes(yaml).unwrap();
        assert_eq!(bytes.body.payload.as_slice(), &[0, 255]);

        let yaml = "payload: ok\nunused: !!binary AP8=";
        let err = from_str::<Envelope<String>>(yaml).unwrap_err();
        assert!(matches!(err.without_snippet(), Error::BinaryNotUtf8 { .. }));
        let text: Envelope<String> = with_bytes(yaml).unwrap();
        assert_eq!(text.body.payload, "ok");
    }

    #[test]
    fn default_buffering_still_supports_string_only_targets() {
        #[derive(Debug, Deserialize, PartialEq)]
        enum Greeting {
            Hi,
        }

        let letter: Envelope<char> = from_str("payload: !!binary QQ==").unwrap();
        assert_eq!(letter.body.payload, 'A');
        let greeting: Envelope<Greeting> = from_str("payload: !!binary SGk=").unwrap();
        assert_eq!(greeting.body.payload, Greeting::Hi);
        let addr: Envelope<std::net::IpAddr> = from_str("payload: !!binary MTI3LjAuMC4x").unwrap();
        assert_eq!(addr.body.payload, std::net::Ipv4Addr::LOCALHOST);
    }

    #[test]
    fn conversion_errors_keep_a_fallback_location_and_hide_decoded_bytes() {
        let err = with_bytes::<Envelope<Binary<[u8; 3]>>>("payload: !!binary SGk=").unwrap_err();
        assert!(err.location().is_some());
        let message = err.without_snippet().to_string();
        assert!(message.contains("2 bytes"));
        assert!(message.contains("[u8; 3]"));
        assert!(!message.contains("Hi"));
    }

    #[test]
    fn migration_preset_needs_bytes_for_buffered_fields_only() {
        use serde_saphyr::serde_yaml;

        let yaml = "payload: !!binary AP8=";
        let direct: Body<Binary<Vec<u8>>> = from_str_with_options(yaml, serde_yaml!()).unwrap();
        assert_eq!(direct.payload.0, [0, 255]);
        type Packet = Envelope<Binary<Vec<u8>>>;
        assert!(from_str_with_options::<Packet>(yaml, serde_yaml!()).is_err());
        let opts = serde_yaml! { preserve_binary_in_enums_and_flatten: true };
        let raw: Body<String> = from_str_with_options(yaml, opts.clone()).unwrap();
        assert_eq!(raw.payload, "AP8=");
        let packet: Packet = from_str_with_options(yaml, opts.clone()).unwrap();
        assert_eq!(packet.body.payload.0, [0, 255]);

        let yaml = "kind: Data\npayload: !!binary AP8=";
        assert!(from_str_with_options::<Message>(yaml, serde_yaml!()).is_err());
        let msg: Message = from_str_with_options(yaml, opts).unwrap();
        assert_eq!(
            msg,
            Message::Data {
                payload: Binary(vec![0, 255])
            }
        );
    }
}
