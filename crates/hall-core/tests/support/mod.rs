use std::time::Duration;

use hall_core::engine::{Control, Env, GiveOrder, Input, Open, Reply, Say, decide};
use hall_core::entry::{Door, Entry, EntryNo, RequestId, SeatId, TalkId};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Shown, Talk};
use hall_core::text::AnswerInput;

pub const KEY: [u8; 32] = [7; 32];

pub fn seat(n: u16) -> SeatId {
    SeatId::new(n).unwrap_or_else(|| panic!("Invalid seat number {n}"))
}

pub fn rid(text: &str) -> RequestId {
    RequestId::new(text.into()).unwrap_or_else(|| panic!("Invalid request ID"))
}

pub fn replay(talk: &Talk) -> Talk {
    let mut state = Talk::saved(talk.id().clone(), talk.format().clone(), talk.rules())
        .unwrap_or_else(|err| panic!("Unknown rules number: {err}"));
    for row in talk.entries() {
        let entry = Entry {
            row: row.row.clone(),
            n: row.n,
            hash: row.body.as_ref().map(|_| [1; 32]),
            sum: [2; 32],
        };
        hall_core::talk::apply(&mut state, entry, row.body.clone())
            .unwrap_or_else(|err| panic!("Replay failed at {}: {err}", row.n));
    }
    assert!(talk == &state, "Replay differs from the live talk");
    state
}

#[derive(Clone)]
pub struct Play {
    pub talk: Talk,
    pub wall: i64,
    seed: [u8; 32],
}

impl Play {
    pub fn open(seats: u16, ruling: bool, seed: u16) -> Self {
        Self::open_with_options(seats, ruling, seed, &["North", "South"])
    }

    pub fn open_with_options(seats: u16, ruling: bool, seed: u16, options: &[&str]) -> Self {
        let format =
            Format::builtin("decision").unwrap_or_else(|err| panic!("Invalid format: {err:?}"));
        Self::open_in(format, seats, ruling, seed, options)
    }

    pub fn open_in(format: Format, seats: u16, ruling: bool, seed: u16, options: &[&str]) -> Self {
        Self::open_groups(format, (seats, 1), ruling, seed, options)
    }

    /// A talk with this many seats, in this many blind groups.
    pub fn open_groups(
        format: Format,
        (seats, groups): (u16, u16),
        ruling: bool,
        seed: u16,
        options: &[&str],
    ) -> Self {
        let mut play = Self {
            talk: Talk::new(
                TalkId::parse("t9m1").unwrap_or_else(|| panic!("Invalid talk ID")),
                format,
            ),
            wall: 21,
            seed: [0; 32],
        };
        play.seed[..2].copy_from_slice(&seed.to_le_bytes());
        let reply = play.send(Input::Open(Open {
            id: rid("open"),
            question: "Where does the path go?",
            options,
            seats,
            width: 5,
            ruling,
            groups,
            stay: false,
            again: false,
            door: Door::Terminal,
        }));
        assert_eq!(reply.exit(), 0);
        play
    }

    pub fn send(&mut self, input: Input<'_>) -> Reply {
        self.send_at(input, 0)
    }

    pub fn send_at(&mut self, input: Input<'_>, seconds: u64) -> Reply {
        let env = Env {
            at: self.wall,
            since_last: Duration::from_secs(seconds),
            key: &KEY,
            seed: &self.seed,
        };
        let decision =
            decide(&self.talk, input, &env).unwrap_or_else(|err| panic!("Decision failed: {err}"));
        for row in decision.drafts {
            row.apply(&mut self.talk)
                .unwrap_or_else(|err| panic!("Draft failed: {err}"));
        }
        decision.reply
    }

    pub fn code(&self, n: u16) -> String {
        self.talk
            .card(MAIN, seat(n), &KEY, false)
            .and_then(|card| card.code)
            .unwrap_or_else(|| panic!("No act code for seat {n}"))
    }

    pub fn say(&mut self, code: &str, answer: &str) -> Reply {
        self.send(Input::Say(Say {
            code,
            answer: AnswerInput::Relay(answer),
            door: Door::Relay,
        }))
    }

    pub fn cast(&mut self, n: u16, answer: &str) -> EntryNo {
        let Reply::Saved(id) = self.say(&self.code(n), answer) else {
            panic!("Answer was not saved for s{n}");
        };
        id
    }

    pub fn show(&mut self, n: u16, ids: Vec<EntryNo>) {
        let (place, _) = self
            .talk
            .current(MAIN)
            .unwrap_or_else(|| panic!("No current step"));
        let reply = self.send(Input::Shown {
            place,
            order: self.talk.newest_order(),
            seat: seat(n),
            shown: Shown {
                ids,
                page: 1,
                act_card: true,
                version: self.talk.rules(),
            },
            door: Door::Relay,
        });
        assert_eq!(reply.exit(), 0);
    }

    pub fn pass_due(&mut self) {
        let due = self
            .talk
            .due(MAIN)
            .unwrap_or_else(|| panic!("No current step"));
        for s in due.seats {
            self.cast(s.get(), "pass");
        }
    }

    pub fn order(&mut self, from: Option<&str>) -> Reply {
        let n = self.talk.entries().count();
        self.send(Input::Order(GiveOrder {
            id: rid(&format!("order-{n}")),
            track: MAIN,
            actor: Control::Terminal,
            text: &format!("Check the flood map at revision {n}."),
            from,
            retire: None,
        }))
    }
}
