use super::*;
use std::cell::{Cell, RefCell};

const ME: &str = "S-1-5-21-1-2-3-1001";
const OTHER: &str = "S-1-5-21-1-2-3-1002";

#[test]
fn only_the_user_who_is_signed_in_can_be_allowed() {
    assert!(only_signed_in(ME, ME).is_ok());
    assert!(only_signed_in(&ME.to_lowercase(), ME).is_ok());
    let refused = only_signed_in(OTHER, ME).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
}

/// The tests run without an administrator's rights, and the way in stops at that before it touches anything.
#[test]
fn nothing_is_installed_or_removed_without_an_administrators_rights() {
    if win::is_elevated() {
        return;
    }
    assert_eq!(install(Some(ME)).unwrap_err().raw_os_error(), Some(740));
    assert_eq!(disable(ME).unwrap_err().raw_os_error(), Some(740));
    assert_eq!(uninstall().unwrap_err().raw_os_error(), Some(740));
}

#[test]
fn a_service_that_stopped_is_not_waited_for() {
    use windows::Win32::System::Services::SERVICE_START_PENDING;
    let states = [SERVICE_START_PENDING, SERVICE_STOPPED];
    let asked = Cell::new(0);
    let result = wait_until(
        || {
            let at = asked.get();
            asked.set(at + 1);
            Ok(states[at.min(states.len() - 1)])
        },
        SERVICE_RUNNING,
        Some(SERVICE_STOPPED),
        Duration::from_millis(250),
    );
    let error = result.unwrap_err();
    assert!(error.to_string().contains("stopped"), "{error}");
}

#[test]
fn the_service_command_line_keeps_a_path_that_isnt_valid_unicode() {
    use std::os::windows::ffi::OsStringExt;
    // "C:\\Program Files\\x\u{D800}\\rsexplorer-index.exe", with an unpaired surrogate.
    let mut units: Vec<u16> = r"C:\Program Files\x".encode_utf16().collect();
    units.push(0xD800);
    units.extend(r"\rsexplorer-index.exe".encode_utf16());
    let path = PathBuf::from(std::ffi::OsString::from_wide(&units));
    let command = service_command(&path);
    assert_eq!(command.first(), Some(&u16::from(b'"')));
    assert_eq!(command.last(), Some(&0));
    assert!(
        command.windows(units.len()).any(|window| window == units),
        "the path stays whole"
    );
}

#[test]
fn the_service_keeps_three_privileges_and_none_that_reaches_other_programs() {
    assert_eq!(PRIVILEGES.len(), 3);
    for dropped in [
        "SeDebugPrivilege",
        "SeImpersonatePrivilege",
        "SeTcbPrivilege",
        "SeLoadDriverPrivilege",
        "SeRestorePrivilege",
        "SeTakeOwnershipPrivilege",
    ] {
        assert!(!PRIVILEGES.contains(&dropped));
    }
}

/// The service as the fake service manager keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Registered {
    exe: PathBuf,
    running: bool,
    users: Vec<String>,
}

/// A service manager in memory that fails the one call it is told to. It logs each call that changes something.
#[derive(Default)]
struct Fake {
    service: RefCell<Option<Registered>>,
    log: RefCell<Vec<&'static str>>,
    fails: Option<&'static str>,
}

impl Fake {
    fn failing(call: &'static str) -> Fake {
        Fake {
            fails: Some(call),
            ..Fake::default()
        }
    }

    /// Logs `call`, and fails it if it is the one to fail.
    ///
    /// # Errors
    ///
    /// When `call` is the one to fail.
    fn call(&self, call: &'static str) -> io::Result<()> {
        self.log.borrow_mut().push(call);
        if self.fails == Some(call) {
            Err(io::Error::other(call))
        } else {
            Ok(())
        }
    }

    fn change(&self, change: impl FnOnce(&mut Registered)) {
        change(self.service.borrow_mut().as_mut().expect("the service is registered"));
    }

    fn registered(&self) -> Option<Registered> {
        self.service.borrow().clone()
    }
}

impl Manager for Fake {
    type Service = ();

    fn open(&self) -> io::Result<Option<()>> {
        Ok(self.registered().map(drop))
    }

    fn stop(&self, (): &()) -> io::Result<()> {
        self.call("stop")?;
        self.change(|service| service.running = false);
        Ok(())
    }

    fn start(&self, (): &()) -> io::Result<()> {
        self.call("start")?;
        self.change(|service| service.running = true);
        Ok(())
    }

    fn create(&self, exe: &Path) -> io::Result<()> {
        self.call("create")?;
        *self.service.borrow_mut() = Some(Registered {
            exe: exe.to_path_buf(),
            ..Registered::default()
        });
        Ok(())
    }

    fn configure(&self, (): &(), exe: &Path) -> io::Result<()> {
        self.call("configure")?;
        self.change(|service| service.exe = exe.to_path_buf());
        Ok(())
    }

    fn delete(&self, (): ()) -> io::Result<()> {
        self.call("delete")?;
        *self.service.borrow_mut() = None;
        Ok(())
    }

    fn users(&self) -> io::Result<Vec<String>> {
        Ok(self.registered().map(|service| service.users).unwrap_or_default())
    }

    fn set_users(&self, users: &[String]) -> io::Result<()> {
        self.call("record")?;
        self.change(|service| service.users = users.to_vec());
        Ok(())
    }
}

/// A scratch Program Files and LocalSystem profile, and the build being installed, beside the program.
struct Scratch {
    root: PathBuf,
    places: Places,
    build: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!("rsexplorer-index-put-{tag}-{}", std::process::id()));
        crate::remove_test_files(&root);
        let build = root.join("app").join(names::EXE);
        fs::create_dir_all(build.parent().unwrap()).unwrap();
        fs::write(&build, b"new").unwrap();
        let places = Places {
            dir: root.join("Program Files").join(names::FOLDER),
            data: root.join("systemprofile").join(names::FOLDER),
        };
        for parent in [&places.dir, &places.data] {
            fs::create_dir_all(parent.parent().unwrap()).unwrap();
        }
        Scratch { root, places, build }
    }

    /// The service installed before, with a snapshot, and registered with `manager`.
    fn installed(&self, manager: &Fake) {
        fs::create_dir_all(&self.places.dir).unwrap();
        fs::write(self.places.exe(), b"old").unwrap();
        fs::create_dir_all(&self.places.data).unwrap();
        fs::write(self.places.data.join("C.idx"), b"every name").unwrap();
        *manager.service.borrow_mut() = Some(Registered {
            exe: self.places.exe(),
            running: true,
            users: vec![OTHER.into()],
        });
    }

    /// Asserts that nothing of the service is left.
    fn assert_gone(&self, manager: &Fake, why: &str) {
        assert_eq!(manager.registered(), None, "{why}");
        assert!(!self.places.dir.exists() && !self.places.data.exists(), "{why}");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        crate::remove_test_files(&self.root);
    }
}

#[test]
fn installs_where_there_was_nothing() {
    let (scratch, manager) = (Scratch::new("fresh"), Fake::default());
    put_in_place(&manager, &scratch.places, &scratch.build, Some(ME)).unwrap();
    let target = scratch.places.exe();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    // What Windows starts is the copy only administrators can change, never the one beside the program.
    let service = Registered {
        exe: target,
        running: true,
        users: vec![ME.into()],
    };
    assert_eq!(manager.registered(), Some(service));
    assert_eq!(*manager.log.borrow(), ["create", "configure", "record", "start"]);
}

#[test]
fn updates_the_service_there_and_adds_the_user() {
    let (scratch, manager) = (Scratch::new("update"), Fake::default());
    scratch.installed(&manager);
    put_in_place(&manager, &scratch.places, &scratch.build, Some(ME)).unwrap();
    assert_eq!(fs::read(scratch.places.exe()).unwrap(), b"new");
    let service = manager.registered().unwrap();
    assert!(service.running);
    assert_eq!(service.users, [OTHER, ME]);
    assert_eq!(*manager.log.borrow(), ["stop", "configure", "record", "start"]);
    assert!(scratch.places.data.join("C.idx").exists(), "its snapshots stay");
    // Again changes nothing, and what isn't a SID is never recorded.
    put_in_place(&manager, &scratch.places, &scratch.build, Some(ME)).unwrap();
    put_in_place(&manager, &scratch.places, &scratch.build, Some("D:(A;;GA;;;WD)")).unwrap();
    assert_eq!(manager.registered().unwrap().users, [OTHER, ME]);
}

#[test]
fn disabling_the_last_account_stops_the_index_and_removes_its_data() {
    let (scratch, manager) = (Scratch::new("last-account"), Fake::default());
    scratch.installed(&manager);
    disable_for(&manager, &scratch.places, &scratch.build, OTHER).unwrap();
    scratch.assert_gone(&manager, "last account opted out");
    assert_eq!(*manager.log.borrow(), ["stop", "delete"]);
    assert!(scratch.build.is_file(), "it can be enabled again");
    disable_for(&manager, &scratch.places, &scratch.build, OTHER).unwrap();
    assert_eq!(*manager.log.borrow(), ["stop", "delete"]);
    put_in_place(&manager, &scratch.places, &scratch.build, Some(OTHER)).unwrap();
    assert_eq!(manager.registered().unwrap().users, [OTHER]);
}

#[test]
fn disabling_one_account_preserves_the_other_account_and_snapshot() {
    let (scratch, manager) = (Scratch::new("shared"), Fake::default());
    scratch.installed(&manager);
    let original = manager.registered();
    disable_for(&manager, &scratch.places, &scratch.build, ME).unwrap();
    assert!(manager.log.borrow().is_empty());
    manager.change(|s| s.users.push(ME.into()));
    disable_for(&manager, &scratch.places, &scratch.build, &ME.to_lowercase()).unwrap();
    assert_eq!(manager.registered(), original);
    assert_eq!(*manager.log.borrow(), ["stop", "record", "start"]);
    assert_eq!(fs::read(scratch.places.data.join("C.idx")).unwrap(), b"every name");
}

#[test]
fn a_failed_change_keeps_the_shared_access_list() {
    for fails in ["stop", "record", "start"] {
        let (scratch, manager) = (Scratch::new(&format!("shared-{fails}")), Fake::failing(fails));
        scratch.installed(&manager);
        manager.change(|s| s.users.push(ME.into()));
        assert!(disable_for(&manager, &scratch.places, &scratch.build, ME).is_err());
        let service = manager.registered().unwrap();
        assert_eq!(service.users, [OTHER, ME]);
        assert!(service.running || fails == "start");
    }
}

#[test]
fn a_new_service_that_fails_at_any_step_leaves_nothing_behind() {
    for fails in ["create", "configure", "record", "start"] {
        let (scratch, manager) = (Scratch::new(&format!("fails-{fails}")), Fake::failing(fails));
        let error = put_in_place(&manager, &scratch.places, &scratch.build, Some(ME)).unwrap_err();
        assert_eq!(error.to_string(), fails, "the first failure is the one said");
        scratch.assert_gone(&manager, fails);
        assert!(scratch.build.exists(), "the program's own copy stays");
    }
}

#[test]
fn an_update_that_fails_leaves_the_service_there() {
    for fails in ["stop", "configure", "record", "start"] {
        let (scratch, manager) = (Scratch::new(&format!("keeps-{fails}")), Fake::failing(fails));
        scratch.installed(&manager);
        assert!(put_in_place(&manager, &scratch.places, &scratch.build, Some(ME)).is_err());
        let registered = manager.registered().unwrap();
        assert_eq!(registered.users, [OTHER], "{fails}");
        assert!(registered.running || fails == "start");
        assert!(scratch.places.exe().exists(), "{fails}");
    }
}

#[test]
fn removing_takes_the_service_its_index_and_its_executable() {
    let (scratch, manager) = (Scratch::new("remove"), Fake::default());
    scratch.installed(&manager);
    remove(&manager, &scratch.places, &scratch.build).unwrap();
    scratch.assert_gone(&manager, "removed");
    assert_eq!(*manager.log.borrow(), ["stop", "delete"]);
    // A second time there is nothing to do, which is no failure.
    remove(&manager, &scratch.places, &scratch.build).unwrap();
}

#[test]
fn a_service_that_wont_stop_is_removed_all_the_same_and_said() {
    for fails in ["stop", "delete"] {
        let (scratch, manager) = (Scratch::new(&format!("stuck-{fails}")), Fake::failing(fails));
        scratch.installed(&manager);
        let error = remove(&manager, &scratch.places, &scratch.build).unwrap_err();
        assert_eq!(error.to_string(), fails);
        assert_eq!(*manager.log.borrow(), ["stop", "delete"]);
        // The snapshots hold every file name, so they go whatever else fails.
        assert!(!scratch.places.data.exists() && !scratch.places.dir.exists());
    }
}

#[test]
fn a_folder_with_something_else_in_it_stays() {
    let (scratch, manager) = (Scratch::new("kept"), Fake::default());
    scratch.installed(&manager);
    let kept = scratch.places.dir.join("kept.txt");
    fs::write(&kept, b"not ours").unwrap();
    fs::write(scratch.places.dir.join(format!("{}.removed", names::EXE)), b"older").unwrap();
    remove(&manager, &scratch.places, &scratch.build).unwrap();
    let left: Vec<_> = fs::read_dir(&scratch.places.dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(left, [kept]);
}

#[test]
fn the_executable_this_process_runs_waits_for_a_restart() {
    let scratch = Scratch::new("running");
    scratch.installed(&Fake::default());
    let (dir, running) = (&scratch.places.dir, scratch.places.exe());
    let aside = dir.join(format!("{}.removed", names::EXE));
    // From an earlier removal, for a restart that hasn't come.
    fs::write(&aside, b"older").unwrap();
    let asked = RefCell::new(Vec::new());
    remove_installed(dir, &running, &|path| {
        asked.borrow_mut().push(path.to_path_buf());
        Ok(())
    })
    .unwrap();
    // It is moved aside for the restart to delete, and the folder after it.
    assert!(!running.exists());
    assert_eq!(fs::read(&aside).unwrap(), b"old");
    assert_eq!(*asked.borrow(), [aside, dir.clone()]);
}
