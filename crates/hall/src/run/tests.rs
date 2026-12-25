use super::*;

fn round(run: u32, step: u16, lap: u16, name: &str, seats: &[u16]) -> NoAnswer {
    serde_json::from_value(json!({"run":run,"step":step,"lap":lap,"name":name,"seats":seats,"by_lead":[],"by_person":[]}))
        .unwrap()
}

#[test]
fn each_step_that_closes_gets_one_line() {
    let mut closed = Closed::default();
    let fact = round(0, 1, 1, "fact", &[2]);
    let vote = round(0, 3, 1, "first vote", &[3, 5]);
    let object = round(0, 4, 2, "objections, round 2 of 2", &[1]);
    // The fact step closed before this runner started.
    assert!(closed.news(std::slice::from_ref(&fact)).is_empty());
    assert!(closed.news(std::slice::from_ref(&fact)).is_empty());
    let now = [fact.clone(), vote, object];
    assert_eq!(
        closed.news(&now),
        [
            "Step 3 (first vote) closed with no answer from s3, s5.",
            "Step 4 (objections, round 2 of 2) closed with no answer from s1.",
        ]
    );
    assert!(closed.news(&now).is_empty());
    // An order starts the vote again, and the new round also closes without s3.
    assert!(closed.news(std::slice::from_ref(&fact)).is_empty());
    assert_eq!(
        closed.news(&[fact, round(1, 3, 1, "first vote", &[3])]),
        ["Step 3 (first vote) closed with no answer from s3."]
    );
}

#[test]
fn the_first_close_is_news_for_a_runner_that_saw_none() {
    let mut closed = Closed::default();
    assert!(closed.news(&[]).is_empty());
    assert_eq!(
        closed.news(&[round(0, 1, 1, "fact", &[2])]),
        ["Step 1 (fact) closed with no answer from s2."]
    );
}

#[test]
fn the_pause_after_a_failed_program_grows_one_time() {
    assert_eq!([0, 1, 2, 9].map(|n| pause(n).as_secs()), [5, 20, 20, 20]);
}

#[test]
fn a_card_that_does_not_say_if_the_seat_owes_an_answer_is_refused() {
    let card = |data| {
        let mut reply = Response::text(0, "");
        reply.data = Some(data);
        parse::<Card>(reply)
    };
    let right =
        card(json!({"pages":1,"code":"x","left":9,"due":false})).unwrap_or_else(|_| panic!());
    assert!(!right.due);
    for data in [
        json!({"pages":1,"code":"x","left":9}),
        json!({"pages":1,"code":"x","left":9,"due":null}),
    ] {
        let Err(refusal) = card(data) else { panic!() };
        assert_eq!(
            (refusal.exit, &*refusal.text),
            (5, crate::wire::INCOMPATIBLE)
        );
    }
}
