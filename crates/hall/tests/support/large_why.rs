//! Saved histories and peers that do not drain their answers.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Home, PROTOCOL};

pub struct Peer(pub BufReader<UnixStream>);

impl Peer {
    pub fn raw(home: &Home) -> Self {
        let socket = UnixStream::connect(home.path.join("hall.sock")).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        Self(BufReader::new(socket))
    }

    pub fn new(home: &Home) -> Self {
        let mut peer = Self::raw(home);
        assert_eq!(peer.receive()["protocol"], PROTOCOL);
        peer.send(json!({"protocol":PROTOCOL}));
        peer
    }

    pub fn send(&mut self, value: Value) {
        writeln!(self.0.get_mut(), "{value}").unwrap();
    }

    pub fn receive(&mut self) -> Value {
        let mut line = String::new();
        let mut input = (&mut self.0).take(16_777_218);
        let count = input.read_line(&mut line).unwrap();
        assert!((1..16_777_218).contains(&count), "No complete reply.");
        serde_json::from_str(&line).unwrap()
    }

    pub fn call(&mut self, door: &str, call: Value) -> Value {
        self.send(json!({"door":door,"call":call}));
        self.receive()
    }

    pub fn ok(&mut self, call: Value) -> Value {
        let answer = self.call("agent", call);
        assert_eq!(answer["exit"], 0);
        answer
    }

    pub fn wait_for_answer(&mut self) {
        assert!(
            self.0
                .fill_buf()
                .unwrap()
                .starts_with(b"{\"exit\":0,\"text\":\"")
        );
    }
}

pub fn ended(peer: &mut Peer, name: &str, orders: usize) -> String {
    let data = peer.ok(json!({
        "op":"open", "id":name, "format":"decision", "question":format!("Which {name} room has a window?"),
        "options":["The east room", "The west room"], "seats":500,
    }));
    let talk = data["data"]["talk"].as_str().unwrap();
    let body = "\u{1f7e6}".repeat(1480);
    for n in 0..orders {
        let order = peer.call("terminal", json!({
            "op":"order", "id":format!("order-{n}"), "talk":talk, "text":format!("Note {n}: {body}"),
            "retire": (n > 0).then_some(n),
        }));
        assert_eq!(order["exit"], 0, "Order {n}: {order}");
    }
    assert_eq!(
        peer.call(
            "terminal",
            json!({"op":"stop", "id":"end-history", "talk":talk})
        )["exit"],
        0
    );
    talk.to_owned()
}

pub fn waiting(home: &Home, talk: &str, count: usize) -> Vec<Peer> {
    (0..count)
        .map(|_| {
            let mut peer = Peer::new(home);
            peer.send(json!({"door":"agent", "call":{"op":"why", "talk":talk}}));
            peer
        })
        .collect()
}
