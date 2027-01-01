use super::*;
use crate::pipe::tests::ByHand;
use crate::proto::{FRAME_HEAD, encode_hit, write_frame, write_message};
use std::io::Write;
use std::sync::mpsc;
use std::thread;

/// The index behind a pipe that the test serves, given up on after `patience`.
fn index(service: &ByHand, patience: Duration) -> Index {
    Index {
        patience,
        ..Index::at(service.name.trim_start_matches(r"\\.\pipe\"))
    }
}

/// Searches a folder that exists, for anything: what the index said, what it handed over, and how long it took.
fn search(index: &Index, cancel: &AtomicBool) -> (Answer, Vec<Hit>, Duration) {
    let (started, mut hits) = (Instant::now(), Vec::new());
    let answer = index.search(&std::env::temp_dir(), true, &Test::anything(), cancel, &mut |hit| {
        hits.push(hit);
    });
    (answer, hits, started.elapsed())
}

static NEVER: AtomicBool = AtomicBool::new(false);
const LONG: Duration = Duration::from_secs(30);

fn elsewhere(answer: &Answer) -> &str {
    match answer {
        Answer::Elsewhere(why) => why,
        Answer::Complete => panic!("taken for a complete answer"),
    }
}

/// Sends a frame with one hit.
fn send_hit(out: &mut dyn Write, path: &str) {
    let mut frame = vec![0; FRAME_HEAD];
    encode_hit(&mut frame, path.as_bytes(), false);
    write_frame(out, FRAME_HITS, &mut frame).unwrap();
}

#[test]
fn a_complete_answer_is_one_that_ends_and_counts_right() {
    for (count, complete) in [(2, true), (3, false), (0, false)] {
        let service = ByHand::new(&format!("counts-{count}"));
        let index = index(&service, LONG);
        let serving = thread::spawn(move || {
            service.serve(|request, out, _| {
                assert!(matches!(request, Request::Search(search) if search.deep));
                send_hit(out, r"a\one.txt");
                send_hit(out, "two.txt");
                write_message(out, &Message::Done { count }).unwrap();
            });
        });
        let (answer, hits, _) = search(&index, &NEVER);
        serving.join().unwrap();
        assert_eq!(answer == Answer::Complete, complete, "{count}: {answer:?}");
        assert_eq!(hits.len(), 2);
    }
}

/// Whatever the service says that isn't a whole answer sends the program to the folders. None of it may pass for
/// "nothing found".
#[test]
fn an_answer_that_is_not_whole_is_never_taken_for_no_match() {
    type Answering = fn(&mut dyn Write);
    let answers: [(&str, Answering); 7] = [
        ("closed", |_| {}),
        ("elsewhere", |out| {
            write_message(out, &Message::Elsewhere("not here".into())).unwrap();
        }),
        ("cut", |out| {
            out.write_all(&1001u32.to_le_bytes()).unwrap();
            out.write_all(&[FRAME_JSON; 11]).unwrap();
        }),
        ("no-kind", |out| {
            write_frame(out, 9, &mut [0; FRAME_HEAD + 1]).unwrap();
        }),
        ("no-hits", |out| {
            write_frame(out, FRAME_HITS, &mut [9; FRAME_HEAD + 10]).unwrap();
        }),
        ("no-json", |out| {
            write_frame(out, FRAME_JSON, &mut [b'x'; FRAME_HEAD + 3]).unwrap();
        }),
        ("another", |out| {
            write_message(out, &Message::Status(Status::default())).unwrap();
        }),
    ];
    for (tag, answering) in answers {
        let service = ByHand::new(tag);
        let index = index(&service, LONG);
        let serving = thread::spawn(move || service.serve(|_, out, _| answering(out)));
        let (answer, hits, took) = search(&index, &NEVER);
        serving.join().unwrap();
        let why = elsewhere(&answer);
        assert!(tag != "elsewhere" || why == "not here", "{why}");
        assert!(hits.is_empty() && took < Duration::from_secs(5), "{tag}: {took:?}");
    }
}

#[test]
fn a_service_that_is_not_there_is_known_at_once() {
    let index = Index::at("rsexplorer-index-test-nobody");
    let (answer, _, took) = search(&index, &NEVER);
    elsewhere(&answer);
    assert!(took < Duration::from_secs(1), "{took:?}");
    assert_eq!(index.status().unwrap_err().kind(), io::ErrorKind::NotFound);
}

/// The program's own index trusts the system's pipe alone. The one this test makes is this user's.
#[test]
fn a_pipe_that_a_user_owns_is_not_the_service() {
    // What such a program makes belongs to the administrators, whom the index does trust.
    if win::current_user_sid().unwrap() == SYSTEM || win::is_elevated() {
        println!("Skipped: a pipe that a user owns. These tests run with an administrator's rights.");
        return;
    }
    let service = ByHand::new("impostor");
    let index = Index {
        pipe: service.name.clone().into(),
        ..Index::default()
    };
    assert_eq!(index.status().unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    elsewhere(&search(&index, &NEVER).0);
}

#[test]
fn a_service_that_never_answers_is_given_up_on() {
    let service = ByHand::new("silent");
    let limit = Duration::from_millis(300);
    let index = index(&service, limit);
    let (done, wait) = mpsc::channel::<()>();
    let serving = thread::spawn(move || {
        service.serve(|_, _, _| {
            let _ = wait.recv();
        });
    });
    let (answer, _, took) = search(&index, &NEVER);
    elsewhere(&answer);
    assert!(took >= limit && took < limit + Duration::from_secs(3), "{took:?}");
    drop(done);
    serving.join().unwrap();
}

/// An answer that keeps coming, a frame at a time, for longer than the limit in all: never cut off.
#[test]
fn an_answer_that_keeps_coming_is_not_cut_off() {
    let service = ByHand::new("stream");
    let limit = Duration::from_secs(1);
    let index = index(&service, limit);
    let serving = thread::spawn(move || {
        service.serve(|_, out, _| {
            for _ in 0..16 {
                thread::sleep(limit / 8);
                send_hit(out, "report.pdf");
            }
            write_message(out, &Message::Done { count: 16 }).unwrap();
        });
    });
    let (answer, hits, took) = search(&index, &NEVER);
    serving.join().unwrap();
    assert_eq!((answer, hits.len()), (Answer::Complete, 16));
    assert!(took > limit, "{took:?}");
}

/// A newer key press ends the search of the one before at once, and the service sees that nobody waits any more.
#[test]
fn a_search_no_longer_wanted_ends_at_once_on_both_sides() {
    let service = ByHand::new("cancel");
    let index = index(&service, LONG);
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let asking = {
        let cancel = cancel.clone();
        thread::spawn(move || (search(&index, &cancel).0, Instant::now()))
    };
    service.serve(|_, _, gone| {
        thread::sleep(Duration::from_millis(50));
        assert!(!gone(), "the program still waits");
        let cancelled = Instant::now();
        cancel.store(true, Ordering::Relaxed);
        let (answer, ended) = asking.join().unwrap();
        elsewhere(&answer);
        assert!(ended.duration_since(cancelled) < Duration::from_secs(2));
        while !gone() && cancelled.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(3));
        }
        assert!(gone(), "the service sees the client has gone");
    });
}

#[test]
fn what_is_no_folder_is_not_asked_about() {
    let index = Index::at("rsexplorer-index-test-nobody");
    let missing = std::env::temp_dir().join(format!("rsexplorer-missing-{}", std::process::id()));
    let answer = index.search(&missing, true, &Test::anything(), &NEVER, &mut |_| {});
    elsewhere(&answer);
}

#[test]
fn only_an_older_service_is_outdated() {
    assert!(older("0.1.0", "0.1.1"));
    assert!(older("0.9.0", "0.10.0"));
    assert!(older("", "0.1.0"), "the first ones didn't record their version");
    assert!(!older("0.1.0", "0.1.0"));
    assert!(!older("1.0.0", "0.9.9"), "a newer service is left alone");
}
