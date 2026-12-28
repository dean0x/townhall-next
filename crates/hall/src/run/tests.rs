use super::*;

fn round(run: u32, step: u16, lap: u16, name: &str, seats: &[u16]) -> NoAnswer {
    serde_json::from_value(json!({"run":run,"step":step,"lap":lap,"name":name,"seats":seats,"by_lead":[],"by_person":[]}))
        .unwrap()
}

#[test]
fn each_step_that_closes_gets_one_line() {
    let mut closed = Closed::default();
    let fact = round(0, 1, 1, "facts", &[2]);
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
        closed.news(&[round(0, 1, 1, "facts", &[2])]),
        ["Step 1 (facts) closed with no answer from s2."]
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

#[test]
fn a_step_gets_one_line_and_a_long_step_says_who_still_works() {
    // The step does not wait for s9, which gave no answer in the step before.
    let due = |step: u16, holding: &[u16]| -> Due {
        let seats = [holding, &[9]].concat();
        serde_json::from_value(json!({"run":0,"step":step,"lap":1,"seats":seats,"holding":holding,"ruling":false,"name":"facts","order":0,"no_answer":[],"next":""}))
            .unwrap()
    };
    let mut progress = Progress::default();
    let start = Instant::now();
    let mut at = |due: Due, seconds| progress.news(&due, start + Duration::from_secs(seconds));
    let line = |text: &str| Some(text.to_owned());
    assert_eq!(
        at(due(1, &[2, 3, 1]), 0),
        line("Step 1 (facts) waits for s1, s2, s3.")
    );
    // A fast answer gets no line.
    assert_eq!(at(due(1, &[2, 3]), 29), None);
    assert_eq!(
        at(due(1, &[2, 3]), 30),
        line("Step 1 (facts) waits for s2, s3.")
    );
    // With no change there is nothing to say.
    assert_eq!(at(due(1, &[2, 3]), 90), None);
    assert_eq!(at(due(1, &[3]), 91), line("Step 1 (facts) waits for s3."));
    assert_eq!(at(due(2, &[]), 92), None);
    assert_eq!(at(due(2, &[1]), 93), line("Step 2 (facts) waits for s1."));
}

#[test]
fn the_lines_of_a_large_talk_have_ranges() {
    let seats: Vec<u16> = (1..=500).filter(|&n| n != 481).collect();
    let due = serde_json::from_value(json!({"run":0,"step":1,"lap":1,"seats":seats,"holding":seats,"ruling":false,"name":"facts","order":0,"no_answer":[],"next":""}))
        .unwrap();
    assert_eq!(
        Progress::default().news(&due, Instant::now()).as_deref(),
        Some("Step 1 (facts) waits for s1 to s480, s482 to s500.")
    );
    let mut closed = Closed(Some(Vec::new()));
    assert_eq!(
        closed.news(&[round(0, 1, 1, "facts", &seats)]),
        ["Step 1 (facts) closed with no answer from s1 to s480, s482 to s500."]
    );
}

#[test]
fn the_result_takes_the_place_of_its_command_or_the_command_stays() {
    let end = |exit, text: &str| Response::text(exit, text);
    let result = end(0, "cause tabcd: ANSWERED.\nRun hall why tabcd e1.\n");
    let waits = "tabcd waits for a ruling.\nA person rules.\nRun hall result tabcd.";
    for (line, exit, shown) in [
        (
            "tabcd ended. Run hall result tabcd.",
            3,
            result.text.clone(),
        ),
        (
            waits,
            0,
            format!(
                "tabcd waits for a ruling.\nA person rules.\n{}",
                result.text
            ),
        ),
    ] {
        let ended = put_result(end(exit, line), &result);
        assert_eq!((ended.exit, ended.text), (exit, shown));
        // Each answer without a result keeps the line and the exit code of the run.
        for lost in [5, 3, 2, 1] {
            let ended = put_result(end(exit, line), &end(lost, "Nothing shown."));
            assert_eq!((ended.exit, &*ended.text), (exit, line));
        }
    }
}
