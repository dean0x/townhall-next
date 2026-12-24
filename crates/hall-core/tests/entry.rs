use hall_core::entry::{ActKey, EntryNo, PartKey, Place, SeatId, TrackId};

#[test]
fn track_group_slot_revision_and_part_distinguish_saved_acts() {
    let place = Place {
        run: 2,
        step: 4,
        lap: 1,
        track: TrackId { panel: 0, grp: 0 },
    };
    let part_key = PartKey {
        seat: SeatId::new(3).unwrap(),
        slot: String::new(),
        rev: 0,
        part: 0,
    };
    let key = ActKey {
        place,
        part_key: part_key.clone(),
    };
    let changed = [
        ActKey {
            place: Place {
                track: TrackId { panel: 1, grp: 0 },
                ..place
            },
            ..key.clone()
        },
        ActKey {
            place: Place {
                track: TrackId { panel: 0, grp: 1 },
                ..place
            },
            ..key.clone()
        },
        ActKey {
            part_key: PartKey {
                slot: "other".into(),
                ..part_key.clone()
            },
            ..key.clone()
        },
        ActKey {
            part_key: PartKey {
                rev: 1,
                ..part_key.clone()
            },
            ..key.clone()
        },
        ActKey {
            part_key: PartKey {
                part: 1,
                ..part_key
            },
            ..key.clone()
        },
    ];
    assert!(changed.iter().all(|other| other != &key));
}

#[test]
fn a_real_seat_and_log_entry_do_not_use_the_empty_value() {
    assert_eq!(SeatId::new(0), None);
    assert_eq!(EntryNo::new(0), None);
    assert_eq!(SeatId::new(3).unwrap().to_string(), "s3");
    assert_eq!(EntryNo::new(42).unwrap().to_string(), "e42");
}

#[test]
fn a_shown_row_keeps_its_place_without_using_an_act_key() {
    use hall_core::entry::{Action, Data, Door, Row, TalkId};
    use std::time::Duration;

    let place = Place {
        run: 2,
        step: 4,
        lap: 1,
        track: TrackId { panel: 1, grp: 2 },
    };
    let row = Row {
        talk: TalkId::parse("t9m1").unwrap(),
        place,
        ord: 3,
        at: 90,
        used: Duration::from_secs(8),
        door: Door::Cli,
        action: Action::Shown(SeatId::new(3).unwrap()),
        data: Data {
            rules: 1,
            value: (),
        },
    };
    assert_eq!(row.place, place);
    assert_eq!(row.act_key(), None);
    assert_eq!(row.close_key(), None);
}
