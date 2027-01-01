//! Keep one decoder and one Shell apartment through a burst of wheel
//! messages. The visible queue is still owned by the UI. Only its current
//! batch crosses threads, so changes of direction can discard old work.
use super::{IconKey, Image, imaging_factory, load_batch, pool, thumbnails};
use crate::shell::Apartment;
use futures_channel::oneshot;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{Arc, mpsc},
    thread,
};
use windows::Win32::{
    Foundation::HANDLE,
    Graphics::Imaging::IWICImagingFactory,
    System::{
        Com::{COWAIT_DEFAULT, CoWaitForMultipleHandles},
        Threading::{CreateEventW, SetEvent},
    },
};

type Images = Vec<(Option<Image>, bool)>;

pub(super) struct Session {
    pub factory: IWICImagingFactory,
    pub thumbs: thumbnails::Batch,
    // Drop the Shell and WIC objects before leaving the apartment.
    _apartment: Apartment,
}

impl Session {
    pub(super) fn new() -> Option<Self> {
        let apartment = Apartment::initialize().ok()?;
        Some(Self {
            factory: imaging_factory()?,
            thumbs: thumbnails::Batch::default(),
            _apartment: apartment,
        })
    }
}

type Job = Box<dyn FnOnce(&mut Session) + Send>;

#[derive(Default)]
pub(super) struct Worker(Option<Sender>);

struct Sender {
    jobs: mpsc::Sender<Job>,
    wake: Arc<OwnedHandle>,
}

impl Worker {
    pub(super) fn load(
        &mut self,
        pool: Arc<pool::Pool>,
        keys: Arc<Vec<IconKey>>,
        speculative: bool,
    ) -> oneshot::Receiver<Images> {
        let (reply, receive) = oneshot::channel();
        self.post(Box::new(move |session| {
            let images = load_batch(&keys, &pool, speculative, session);
            drop(keys);
            let _ = reply.send(images);
        }));
        receive
    }

    pub(super) fn post(&mut self, mut job: Job) -> bool {
        // Each caller keeps only one request in flight per worker.
        for _ in 0..2 {
            if self.0.is_none() {
                self.0 = Sender::start();
            }
            let Some(sender) = &self.0 else { break };
            match sender.jobs.send(job) {
                Ok(()) => {
                    let _ = unsafe { SetEvent(HANDLE(sender.wake.as_raw_handle())) };
                    return true;
                }
                Err(failed) => {
                    job = failed.0;
                    self.0 = None;
                }
            }
        }
        false
    }
}

impl Sender {
    fn start() -> Option<Self> {
        let event = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        let wake = Arc::new(unsafe { OwnedHandle::from_raw_handle(event.0) });
        let (jobs, receive) = mpsc::channel();
        let event = wake.clone();
        thread::Builder::new()
            .name("rsexplorer-shell-icons".into())
            .spawn(move || serve(receive, &event))
            .ok()?;
        Some(Self { jobs, wake })
    }
}

fn serve(jobs: mpsc::Receiver<Job>, wake: &OwnedHandle) {
    let event = HANDLE(wake.as_raw_handle());
    while let Ok(mut job) = jobs.recv() {
        let Some(mut session) = Session::new() else {
            continue;
        };
        loop {
            job(&mut session);
            // Let COM dispatch while waiting for another nearby row. After
            // a pause release all parent bindings, Shell and WIC objects.
            // A job arriving at the timeout stays queued for the outer recv.
            let Some(next) = next_job(&jobs, event) else {
                break;
            };
            job = next;
        }
    }
}

fn next_job(jobs: &mpsc::Receiver<Job>, event: HANDLE) -> Option<Job> {
    loop {
        unsafe { CoWaitForMultipleHandles(COWAIT_DEFAULT.0 as u32, 650, &[event]) }.ok()?;
        match jobs.try_recv() {
            Ok(job) => return Some(job),
            Err(mpsc::TryRecvError::Disconnected) => return None,
            // The first job of a burst can arrive before the wait.
            Err(mpsc::TryRecvError::Empty) => continue,
        }
    }
}
