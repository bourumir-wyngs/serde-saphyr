#![cfg(all(feature = "serialize", feature = "deserialize"))]
use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq)]
enum Color {
    Red,
    Green,
    Blue,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Paint {
    color: Color,
}

#[test]
fn enum_unit_from_scalar() {
    let y = "color: Green\n";
    let paint: Paint = serde_saphyr::from_str(y).unwrap();
    assert_eq!(paint.color, Color::Green);
}

#[derive(Debug, Deserialize, PartialEq)]
enum Command {
    Count(u32),
    Pair(u32, u32),
    Set { value: u32 },
    End,
}

#[rstest::rstest]
#[case("[Count, 7, End]")]
#[case("[Pair, [3, 4], End]")]
#[case("[Set, {value: 7}, End]")]
fn bare_variant_rejects_a_sibling_payload(#[case] yaml: &str) {
    let err = serde_saphyr::from_str::<Vec<Command>>(yaml).unwrap_err();
    let location = err.location().expect("bare variant location");
    assert_eq!((location.line(), location.column()), (1, 2));
}

#[test]
fn bare_variant_rejects_a_payload_in_the_next_document() {
    let err = serde_saphyr::from_str::<Command>("Count\n---\n7").unwrap_err();
    let location = err.location().expect("bare variant location");
    assert_eq!((location.line(), location.column()), (1, 1));
}

#[rstest::rstest]
#[case("[!Count 7, End]")]
#[case("[{Count: 7}, End]")]
fn explicit_variant_payload_preserves_the_next_element(#[case] yaml: &str) {
    let commands = serde_saphyr::from_str::<Vec<Command>>(yaml).unwrap();
    assert_eq!(commands, [Command::Count(7), Command::End]);
}

#[test]
fn enum_payload_shapes_can_alternate_in_one_sequence() {
    let yaml = "[End, !Pair [1, 2], {Set: {value: 3}}, !Count 4, End]";
    let commands = serde_saphyr::from_str::<Vec<Command>>(yaml).unwrap();
    assert_eq!(
        commands,
        [
            Command::End,
            Command::Pair(1, 2),
            Command::Set { value: 3 },
            Command::Count(4),
            Command::End,
        ]
    );
}

#[derive(Debug, Deserialize, PartialEq)]
enum Status {
    Ok(u32),
    Err { code: i32 },
}

#[derive(Debug, Deserialize, PartialEq)]
struct Response {
    status: Status,
}

#[test]
fn enum_newtype_and_struct_variants() {
    let y = "status:\n  Err:\n    code: -7\n";
    let resp: Response = serde_saphyr::from_str(y).unwrap();
    assert_eq!(resp.status, Status::Err { code: -7 });

    let y2 = "status:\n  Ok: 200\n";
    let resp2: Response = serde_saphyr::from_str(y2).unwrap();
    assert_eq!(resp2.status, Status::Ok(200));
}

#[derive(Debug, Deserialize, PartialEq)]
struct Move {
    by: f32,
    constraints: Vec<Constraint>,
}

#[derive(Debug, Deserialize, PartialEq)]
enum Constraint {
    StayWithin { x: f32, y: f32, r: f32 },
    MaxSpeed { v: f32 },
}

#[test]
fn nested_enum_deserialization() {
    let y = r#"- by: 10.0
  constraints:
    - StayWithin:
        x: 0.0
        y: 0.0
        r: 5.0
    - StayWithin:
        x: 4.0
        y: 0.0
        r: 5.0
    - MaxSpeed:
        v: 3.5
"#;

    let moves: Vec<Move> = serde_saphyr::from_str(y).unwrap();

    assert_eq!(moves.len(), 1);
    assert_eq!(moves[0].by, 10.0);
    assert_eq!(
        moves[0].constraints,
        vec![
            Constraint::StayWithin {
                x: 0.0,
                y: 0.0,
                r: 5.0,
            },
            Constraint::StayWithin {
                x: 4.0,
                y: 0.0,
                r: 5.0,
            },
            Constraint::MaxSpeed { v: 3.5 },
        ],
    );
}
