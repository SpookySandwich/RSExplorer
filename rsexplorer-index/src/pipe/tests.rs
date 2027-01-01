use super::*;
use crate::tree::tests::{dir, file, sample};
use crate::tree::{ROOT, Tree};

/// A pipe's name that no other test uses, and access to it for the user who runs the tests. A test serves the pipe as
/// itself, so it needs the right to create an instance, which users of the service never have.
pub(crate) fn test_pipe(tag: &str) -> (String, String) {
    let me = win::current_user_sid().unwrap();
    (
        format!(r"\\.\pipe\rsexplorer-index-test-{tag}-{}", std::process::id()),
        format!("{}(A;;GA;;;{me})", sddl(&[])),
    )
}

/// A service that a test plays by hand, one client at a time.
pub(crate) struct ByHand {
    pub name: String,
    pipe: Handle,
    event: Handle,
    stop: Handle,
}

impl ByHand {
    pub(crate) fn new(tag: &str) -> ByHand {
        let (name, access) = test_pipe(tag);
        let access = SecurityDescriptor::from_sddl(&access).unwrap();
        ByHand {
            pipe: instance(&name, &access, true).unwrap(),
            name,
            event: manual_event().unwrap(),
            stop: manual_event().unwrap(),
        }
    }

    /// Waits for the client, reads its request, and lets `answer` answer it. The connection ends with this.
    pub(crate) fn serve(self, answer: impl FnOnce(&Request, &mut dyn Write, &dyn Fn() -> bool)) {
        let mut over = OVERLAPPED {
            hEvent: self.event.raw(),
            ..Default::default()
        };
        let mut none = 0;
        // SAFETY: `pipe` is open, and `over` outlives the connect: a pending one is waited for before it goes.
        unsafe {
            match ConnectNamedPipe(self.pipe.raw(), Some(&raw mut over)) {
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                    GetOverlappedResult(self.pipe.raw(), &raw const over, &raw mut none, true).unwrap();
                }
                Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {}
                connected => connected.unwrap(),
            }
        }
        let gone = ClientGone::new(&self.pipe);
        let mut io = self.io(Duration::from_secs(10));
        let request = proto::read_request(&mut io).unwrap();
        answer(&request, &mut io, &|| gone.check());
    }

    fn io(&self, limit: Duration) -> OverlappedPipe<'_> {
        OverlappedPipe {
            pipe: &self.pipe,
            event: &self.event,
            stop: &self.stop,
            read_deadline: Instant::now() + limit,
            write_timeout: WRITE_TIMEOUT,
        }
    }
}

fn connect(name: &str) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new().read(true).write(true).open(name)
}

fn status_on(pipe: &mut std::fs::File) -> io::Result<proto::Status> {
    proto::write_request(pipe, &Request::Status)?;
    let (_, json) = proto::read_frame(pipe)?.ok_or(io::ErrorKind::UnexpectedEof)?;
    match serde_json::from_slice(&json)? {
        Message::Status(status) => Ok(status),
        other => Err(io::Error::other(format!("{other:?}"))),
    }
}

fn serve_tree(tag: &str, tree: Tree) -> (String, Server) {
    let (name, access) = test_pipe(tag);
    let server = serve_on(&name, Engine::with_trees([('T', 7, tree)]), &access).unwrap();
    (name, server)
}

#[test]
fn users_can_talk_but_never_serve() {
    assert_eq!(USER_ACCESS & 0x4, 0);
    assert_eq!(USER_ACCESS, 0x0012_019B);
    let sddl = sddl(&["S-1-5-21-1-2-3-1001".into(), "S-1-5-21)(A;;GA;;;WD".into()]);
    assert_eq!(sddl, "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;S-1-5-21-1-2-3-1001)");
    assert!(SecurityDescriptor::from_sddl(&sddl).is_ok());
}

#[test]
fn refuses_users_it_wasnt_told_about() {
    if win::is_elevated() {
        return; // administrators are always let in
    }
    let (name, _) = test_pipe("refuses");
    let server = serve_on(&name, Engine::with_trees([('T', 7, sample())]), &sddl(&[])).unwrap();
    assert_eq!(connect(&name).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    server.stop();
}

/// A user who may ask the service can't open a pipe of their own beside it and answer in its place.
#[test]
fn a_user_cannot_add_an_instance_and_nobody_can_take_a_name_that_is_served() {
    let (name, access) = test_pipe("taken");
    let me = win::current_user_sid().unwrap();
    let as_installed = SecurityDescriptor::from_sddl(&sddl(&[me])).unwrap();
    // The first instance is made with the access list the service uses.
    let first = instance(&name, &as_installed, true).unwrap();
    if !win::is_elevated() {
        let second = instance(&name, &as_installed, false);
        assert_eq!(second.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
    assert!(serve_on(&name, Engine::with_trees([]), &access).is_err());
    drop(first);
}

/// The name the service answers under can't be taken by a program without an administrator's rights.
#[test]
fn the_services_own_name_is_out_of_a_users_reach() {
    if win::is_elevated() {
        return;
    }
    let (_, access) = test_pipe("protected");
    let access = SecurityDescriptor::from_sddl(&access).unwrap();
    let taken = instance(&format!("{}-test", names::PIPE), &access, true);
    assert_eq!(taken.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}

/// A request sent a byte at a time, each byte well within any one read's wait, ends at the deadline for the whole
/// of it; a read that starts after the deadline fails at once, though bytes are waiting.
#[test]
fn a_request_sent_a_byte_at_a_time_ends_at_its_deadline() {
    let service = ByHand::new("trickle");
    let mut client = connect(&service.name).unwrap();
    // 200 bytes, one every 10 ms or more: two seconds or more for the whole.
    let sender = thread::spawn(move || {
        for byte in [7u8; 200] {
            if client.write_all(&[byte]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
    let mut io = service.io(Duration::from_secs(1));
    let started = Instant::now();
    let mut arrived = 0;
    let ended = loop {
        match io.read(&mut [0; 256]) {
            Ok(0) => break Ok(()),
            Ok(n) => arrived += n,
            Err(e) => break Err(e),
        }
    };
    assert_eq!(ended.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(
        started.elapsed() >= Duration::from_millis(800),
        "{:?}",
        started.elapsed()
    );
    // Bytes kept coming, and the deadline still came before the whole of it.
    assert!(arrived > 10 && arrived < 200, "{arrived} bytes");
    thread::sleep(Duration::from_millis(50));
    assert_eq!(io.read(&mut [0; 16]).unwrap_err().kind(), io::ErrorKind::TimedOut);
    drop(service);
    sender.join().unwrap();
}

#[test]
fn reuses_one_connection_across_requests_and_stops_cleanly_while_idle() {
    let (name, server) = serve_tree("persistent", sample());
    let mut pipe = connect(&name).unwrap();
    for _ in 0..3 {
        let status = status_on(&mut pipe).unwrap();
        assert_eq!(status.version, crate::VERSION);
        assert_eq!((status.drives.len(), status.drives[0].files), (1, 4));
    }
    // Server::stop wakes the idle keepalive worker immediately even while the client handle stays open.
    let started = Instant::now();
    server.stop();
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert!(status_on(&mut pipe).is_err());
}

#[test]
fn a_connection_ends_on_a_request_it_does_not_know() {
    let (name, server) = serve_tree("unknown", sample());
    let mut pipe = connect(&name).unwrap();
    let json = br#"{"update":{"size":4}}"#;
    pipe.write_all(&[&u32::try_from(json.len()).unwrap().to_le_bytes(), json.as_slice()].concat())
        .unwrap();
    assert!(proto::read_frame(&mut pipe).map_or(true, |frame| frame.is_none()));
    assert!(
        status_on(&mut connect(&name).unwrap()).is_ok(),
        "others are still served"
    );
    server.stop();
}

/// With every place taken by clients that say nothing, the next one is told so at once and the program reads the
/// folders itself.
#[test]
fn a_client_past_the_last_place_is_told_to_look_elsewhere() {
    let (name, server) = serve_tree("full", sample());
    let mut held: Vec<_> = (0..MAX_CLIENTS).map(|_| connect_again(&name)).collect();
    let started = Instant::now();
    let mut turned_away = 0;
    // The listener counts a client a moment after it connects.
    while turned_away == 0 && started.elapsed() < Duration::from_secs(5) {
        let mut pipe = connect_again(&name);
        match status_on(&mut pipe) {
            Ok(_) => held.push(pipe),
            Err(_) => turned_away += 1,
        }
    }
    assert_eq!(turned_away, 1);
    drop(held);
    // Places are free again once those are gone.
    let served = (0..200).any(|_| {
        thread::sleep(Duration::from_millis(20));
        status_on(&mut connect_again(&name)).is_ok()
    });
    assert!(served);
    server.stop();
}

/// Connects, waiting for the moment between one client and the next instance.
fn connect_again(name: &str) -> std::fs::File {
    let started = Instant::now();
    loop {
        match connect(name) {
            Ok(pipe) => return pipe,
            Err(e) => assert!(started.elapsed() < Duration::from_secs(5), "{e}"),
        }
        win::wait_for_pipe(name, 100);
    }
}

#[test]
fn a_panic_ends_only_its_own_connection() {
    // This name lies outside the index's names, so looking at it panics.
    let mut tree = sample();
    let mut bytes = tree.recs[21].to_bytes();
    bytes[7] = 0x7F;
    tree.recs[21] = crate::tree::Rec::from_bytes(bytes);
    let (name, server) = serve_tree("panic", tree);
    let search = Request::Search(proto::SearchRequest {
        folder: proto::Place {
            drive: 'T',
            serial: 7,
            folder: crate::tree::make_ref(ROOT, 5),
        },
        deep: true,
        test: crate::wanted::Test::Word("a".into()),
    });
    // One more than the server answers at once, so a panic that kept its place would show.
    for _ in 0..=MAX_CLIENTS {
        let mut pipe = connect_again(&name);
        proto::write_request(&mut pipe, &search).unwrap();
        assert!(proto::read_frame(&mut pipe).map_or(true, |frame| frame.is_none()));
    }
    assert_eq!(status_on(&mut connect_again(&name)).unwrap().drives.len(), 1);
    let (stopped, stops) = std::sync::mpsc::channel();
    thread::spawn(move || {
        server.stop();
        let _ = stopped.send(());
    });
    stops
        .recv_timeout(Duration::from_secs(10))
        .expect("the server stops after a panic");
}

/// A client that asks for everything and then reads nothing holds neither the index nor the stop.
#[test]
fn a_client_that_stops_reading_does_not_hold_up_the_service() {
    let mut tree = sample();
    let name = "a long name to fill the pipe ".repeat(8);
    tree.set_record(100, &dir(1, &[(ROOT, "many")]));
    for n in 200..8_000 {
        tree.set_record(n, &file(1, &[(100, &format!("{name}{n}"))]));
    }
    let (name, access) = test_pipe("deaf");
    let engine = Engine::with_trees([('T', 7, tree)]);
    let server = serve_on(&name, engine.clone(), &access).unwrap();
    let mut pipe = connect(&name).unwrap();
    let search = proto::SearchRequest {
        folder: proto::Place {
            drive: 'T',
            serial: 7,
            folder: crate::tree::make_ref(ROOT, 5),
        },
        deep: true,
        test: crate::wanted::Test::anything(),
    };
    proto::write_request(&mut pipe, &Request::Search(search)).unwrap();
    // The first bytes are there, so the answer is under way, and it is larger than the pipe holds.
    let started = Instant::now();
    while win::pipe_available(&pipe).unwrap() == 0 && started.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(1));
    }
    thread::sleep(Duration::from_millis(100));
    assert!(engine.can_change('T'), "the index is not locked while the answer waits");
    assert!(status_on(&mut connect_again(&name)).is_ok());
    let started = Instant::now();
    server.stop();
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

/// The whole way from the program's switch: the service sees who asks, answers, and then lets go of the index.
#[test]
fn an_account_switches_its_own_index_off_and_a_stranger_cannot() {
    use crate::Index;
    use crate::engine::Accounts;
    const OTHER: &str = "S-1-5-21-1-2-3-1002";
    let me = win::current_user_sid().unwrap();
    let start = |tag: &str, allowed: Vec<String>| {
        let (name, access) = test_pipe(tag);
        let engine = Engine::with_accounts([('T', 7, sample())], Accounts::new(allowed, Vec::new(), |_| Ok(())));
        let server = serve_on(&name, engine, &access).unwrap();
        (Index::at(name.trim_start_matches(r"\\.\pipe\")), server)
    };
    let drives = |index: &Index| index.status().unwrap().drives.len();

    let (index, server) = start("switch", vec![me.clone()]);
    index.switch(true).unwrap();
    assert_eq!(drives(&index), 1);
    index.switch(false).unwrap();
    let started = Instant::now();
    while drives(&index) > 0 {
        assert!(started.elapsed() < Duration::from_secs(5), "the index is still there");
        thread::sleep(Duration::from_millis(5));
    }
    server.stop();

    let (index, server) = start("switch-shared", vec![me, OTHER.into()]);
    index.switch(false).unwrap();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(drives(&index), 1, "another account still uses it");
    server.stop();

    let (index, server) = start("switch-stranger", vec![OTHER.into()]);
    assert!(index.switch(false).is_err());
    thread::sleep(Duration::from_millis(100));
    assert_eq!(drives(&index), 1);
    server.stop();
}
