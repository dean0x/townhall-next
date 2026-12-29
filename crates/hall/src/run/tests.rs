use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;

use tokio::io::BufReader;
use tokio::sync::oneshot;

use super::*;
use crate::wire;

fn with_runner(test: impl FnOnce(&mut Runner<'_>)) {
    with_shown_runner(&mut |_| (), test);
}

fn with_shown_runner(show: &mut dyn FnMut(&str), test: impl FnOnce(&mut Runner<'_>)) {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
    let home = Home::new(dir.path(), rustix::process::geteuid().as_raw()).unwrap();
    let talk = "tabcd";
    let (send, receive) = mpsc::channel();
    let mut runner = Runner {
        home: &home,
        talk: talk.into(),
        lead: "lead".into(),
        models: vec![Model {
            tool: Rc::new(Tool {
                program: Program::Claude,
                path: dir.path().join("no-test-agent"),
                env: Vec::new(),
            }),
            name: "stub".into(),
        }],
        totals: vec![Total::default()],
        seats: (1..=3)
            .map(|n| Seat {
                name: format!("s{n}"),
                word: format!("word{n}"),
                ..Seat::default()
            })
            .collect(),
        work: Work::empty(&home).unwrap(),
        count: Count::open(&home, talk).unwrap(),
        used: 0,
        cap: 36,
        all: 3,
        width: 3,
        retries: 3,
        stop: Arc::default(),
        saw_stop: false,
        ended: 0,
        send,
        receive,
        closed: Closed::default(),
        progress: Progress::default(),
        lines: Lines::default(),
        details: false,
        screen: Screen::Run,
        stopped: None,
        show,
    };
    test(&mut runner);
}

/// Answer local calls. The fake hall and its calls have a time limit.
fn with_hall(
    runner: &mut Runner<'_>,
    mut reply: impl FnMut(&Command) -> Response + Send,
    run: impl FnOnce(&mut Runner<'_>),
) -> Vec<Command> {
    let listener = UnixListener::bind(runner.home.dir().join("hall.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let (close, mut closed) = oneshot::channel::<()>();
    thread::scope(|scope| {
        let hall = scope.spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let listener = tokio::net::UnixListener::from_std(listener).unwrap();
                tokio::time::timeout(Duration::from_secs(10), async {
                    let mut calls = Vec::new();
                    for _ in 0..3 {
                        let (mut peer, _) = tokio::select! {
                            peer = listener.accept() => peer.unwrap(),
                            _ = &mut closed => break,
                        };
                        wire::write(
                            &mut peer,
                            &wire::Greeting {
                                protocol: wire::PROTOCOL,
                                version: "test".into(),
                            },
                        )
                        .await
                        .unwrap();
                        let (input, mut output) = peer.split();
                        let mut lines = wire::Lines::new(BufReader::new(input));
                        lines.read::<wire::Hello>().await.unwrap().unwrap();
                        let request = lines.read::<Request>().await.unwrap().unwrap();
                        wire::write(&mut output, &reply(&request.call))
                            .await
                            .unwrap();
                        calls.push(request.call);
                    }
                    calls
                })
                .await
                .unwrap()
            })
        });
        run(runner);
        drop(close);
        hall.join().unwrap()
    })
}

#[test]
fn a_stop_between_silent_calls_sends_no_more() {
    with_runner(|runner| {
        for seat in &mut runner.seats {
            seat.barred = true;
        }
        let due = serde_json::from_value(json!({
            "run":0,"step":1,"lap":1,"seats":[1,2,3],"holding":[1,2,3],
            "ruling":false,"name":"facts","order":0,"no_answer":[],"next":""
        }))
        .unwrap();
        let (stop, send) = (runner.stop.clone(), runner.send.clone());
        let calls = with_hall(
            runner,
            move |call| {
                if matches!(call, Command::Silent { seat, .. } if seat.get() == 1) {
                    send.send(Event::Stop).unwrap();
                    stop.store(true, Ordering::Relaxed);
                }
                Response::text(0, "Saved.")
            },
            |runner| drop(runner.say_silent(&due)),
        );
        assert_eq!(calls.len(), 1, "Only the first silence may go out.");
    });
}

#[test]
fn a_stop_during_cards_saves_only_answers_queued_before_it() {
    with_runner(|runner| {
        for (i, seat) in runner.seats[..2].iter_mut().enumerate() {
            seat.running = Some(Running {
                act: seat.act,
                order: seat.order,
                code: format!("answer-{i}"),
                halt: Halt::default(),
                lock: None,
            });
        }
        let (stop, send) = (runner.stop.clone(), runner.send.clone());
        let mut ended = 0;
        let calls = with_hall(
            runner,
            move |call| {
                if matches!(call, Command::Next { .. }) {
                    let report = || Report {
                        result: Ok("fact\nA spare key is on the map.".into()),
                        notes: Vec::new(),
                        error: None,
                        fault_report: None,
                        reported: false,
                        tokens: None,
                        price: None,
                        time: Duration::ZERO,
                        code: None,
                    };
                    send.send(Event::Ended(0, report())).unwrap();
                    send.send(Event::Stop).unwrap();
                    stop.store(true, Ordering::Relaxed);
                    send.send(Event::Ended(1, report())).unwrap();
                    let mut card = Response::text(0, "A card.");
                    card.data = Some(json!({"code":"new","left":1,"due":true}));
                    return card;
                }
                Response::text(0, "Saved.")
            },
            |runner| {
                let lock = runner.lock(2, None).unwrap_or_else(|_| panic!()).unwrap();
                assert!(runner.start(vec![(2, lock)]).is_err());
                ended = runner.end_agents();
            },
        );
        let answers: Vec<_> = calls
            .iter()
            .filter_map(|call| match call {
                Command::Say { code, .. } => Some(code.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(answers, ["answer-0"]);
        assert_eq!(ended, 1);
        assert_eq!(runner.count.read().unwrap(), 0);
    });
}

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

#[test]
fn one_start_is_one_time() {
    let shown = [0, 1, 2].map(screen::times);
    assert_eq!(shown, ["0 times", "1 time", "2 times"]);
}

#[test]
fn an_empty_work_folder_does_not_need_a_home() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new(
        &dir.path().join("absent"),
        rustix::process::geteuid().as_raw(),
    )
    .unwrap();
    let work = Work::empty(&home).unwrap();
    assert!(work.path.is_dir());
    assert!(!home.dir().exists());
}

#[test]
fn a_person_sees_one_late_agent_and_only_counts_the_previous_round() {
    let due = |run, step, name: &str, holding: &[u16], last_closed, missed| {
        serde_json::from_value::<Due>(json!({
            "run":run, "step":step, "lap":1,"name":name,"kind":"collect","asked":3,
            "holding":holding,"seats":holding,"ruling":false,"order":0,"next":"",
            "last_closed":last_closed,"no_answer":missed
        }))
        .unwrap()
    };
    let mut progress = Progress::default();
    let start = Instant::now();
    let mut at = |due: Due, seconds| {
        progress
            .person_news(&due, start + Duration::from_secs(seconds))
            .unwrap_or_else(|error| panic!("{}", error.text))
    };
    assert_eq!(
        at(due(0, 1, "items", &[1, 2, 3], json!(null), json!([])), 0).as_deref(),
        Some("The agents collect items.")
    );
    assert_eq!(
        at(due(0, 1, "items", &[1, 2], json!(null), json!([])), 30),
        None
    );
    assert_eq!(
        at(due(0, 1, "items", &[2], json!(null), json!([])), 31).as_deref(),
        Some("Agent 2 is late. The others are done.")
    );
    assert_eq!(
        at(due(0, 1, "items", &[1], json!(null), json!([])), 65),
        None
    );
    let missed = json!([round(0, 1, 1, "items", &[1])]);
    assert_eq!(
        at(
            due(0, 2, "materials", &[1, 2], json!([0, 1, 1]), missed),
            66
        )
        .as_deref(),
        Some("2 of 3 answered. The agents collect materials.")
    );
    assert_eq!(
        at(
            due(1, 2, "materials", &[1, 2], json!([0, 2, 1]), json!([])),
            67
        )
        .as_deref(),
        Some("The agents collect materials.")
    );
}

#[test]
fn a_person_sees_no_late_line_in_a_step_that_asks_only_one_agent() {
    let due = serde_json::from_value::<Due>(json!({
        "run":0,"step":1,"lap":1,"name":"answers","kind":"discuss","asked":1,
        "holding":[2],"seats":[2],"ruling":false,"order":0,"next":"",
        "last_closed":null,"no_answer":[]
    }))
    .unwrap();
    let mut progress = Progress::default();
    let start = Instant::now();
    let mut at = |seconds| {
        progress
            .person_news(&due, start + Duration::from_secs(seconds))
            .unwrap_or_else(|error| panic!("{}", error.text))
    };
    assert_eq!(at(0).as_deref(), Some("The agents discuss answers."));
    assert_eq!(at(30), None);
    assert_eq!(at(65), None);
}

fn ask_screen(person: bool) -> Screen {
    Screen::Ask {
        person,
        format: "decision".into(),
        purpose: "Choose one option.".into(),
        about: 18,
        resumed: false,
        pays: Vec::new(),
        claude_repair: None,
    }
}

#[test]
fn the_stop_log_names_the_whole_talk_when_its_limit_comes_first() {
    with_runner(|runner| {
        runner.screen = ask_screen(false);
        runner.stopped = Some(Stopped::Signal);
        let (reply, run) = (
            |_: &Command| {
                let mut reply = Response::text(0, "");
                reply.data = Some(json!({"left":121, "ends":"talk", "step":2, "name":"items"}));
                reply
            },
            |runner: &mut Runner<'_>| {
                let mut response = Response::text(1, "Stopped.");
                runner.finish_ask(&mut response, &Ok(0));
                assert!(
                    response.text.contains("This talk ends in 3 min."),
                    "{}",
                    response.text
                );
                assert!(!response.text.contains("Step 2"));
            },
        );
        let calls = with_hall(runner, reply, run);
        assert!(matches!(calls.as_slice(), [Command::Due { .. }]));
    });
}

#[test]
fn a_person_reads_that_the_answers_are_saved_if_the_hall_gives_no_time() {
    with_runner(|runner| {
        runner.screen = ask_screen(true);
        runner.stopped = Some(Stopped::Programs(vec![Program::Claude]));
        let calls = with_hall(
            runner,
            |_| Response::text(1, "No time."),
            |runner| {
                let mut response = Response::text(1, "Stopped.");
                runner.finish_ask(&mut response, &Ok(0));
                assert_eq!(
                    response.text,
                    "Stopped.\n\
                     The answers so far are saved. Run the same command to go on.\n\
                     The agents started 0 times, at most 36. No tokens reported. \
                     Claude Code gives no price."
                );
            },
        );
        assert!(matches!(calls.as_slice(), [Command::Due { .. }]));
    });
}

#[test]
fn a_person_reads_that_starts_can_be_absent_from_the_totals() {
    with_runner(|runner| {
        runner.screen = ask_screen(true);
        let mut response = Response::text(1, "Stopped.");
        runner.finish_ask(&mut response, &Err(Error::NoHome));
        assert_eq!(
            response.text,
            "Stopped.\n\
             The agents started 0 times, at most 36. No tokens reported. \
             Starts can be absent from these totals. Claude Code gives no price."
        );
    });
}

#[test]
fn the_log_says_why_starts_can_be_absent_from_the_totals() {
    let mut shown = String::new();
    with_shown_runner(&mut |text| shown.push_str(text), |runner| {
        runner.screen = ask_screen(false);
        let mut response = Response::text(1, "Stopped.");
        runner.finish_ask(&mut response, &Err(Error::NoHome));
    });
    assert!(
        shown.ends_with("\nStarts can be absent from these totals. Set HOME or HALL_HOME first."),
        "{shown}"
    );
}
