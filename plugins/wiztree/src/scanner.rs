//! One worker per window. Requests supersede outstanding work between reads.
//! The message only wakes the UI. Closing with a reply in flight drops its tree.
use super::{Tree, WM_DONE, records};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::PostMessageW};

pub enum Reply {
    Preview(Tree),
    Complete(Result<Tree, String>),
}

#[derive(Default)]
struct State {
    generation: AtomicU64,
    percent: AtomicU32,
    result: Mutex<Option<Reply>>,
}

pub struct Scanner {
    state: Arc<State>,
    sender: Option<Sender<(u64, char, bool)>>,
    worker: Option<JoinHandle<()>>,
}

impl Scanner {
    pub fn new(hwnd: HWND) -> Self {
        let hwnd = hwnd as isize;
        let state = Arc::new(State::default());
        let shared = state.clone();
        let (sender, jobs) = mpsc::channel::<(u64, char, bool)>();
        let worker = thread::spawn(move || {
            for (generation, drive, preview) in jobs {
                let stale = || generation != shared.generation.load(Relaxed);
                if stale() {
                    continue;
                }
                let publish = |reply| {
                    let mut result = shared.result.lock().unwrap();
                    if !stale() {
                        *result = Some(reply);
                        unsafe { PostMessageW(hwnd as HWND, WM_DONE, 0, 0) };
                    }
                };
                let tree = records::scan(
                    drive,
                    stale,
                    |n| {
                        if !stale() {
                            shared.percent.store(n, Relaxed);
                        }
                    },
                    preview.then_some(|tree: Tree| {
                        if tree.size(super::ROOT) != 0 {
                            publish(Reply::Preview(tree));
                        }
                    }),
                );
                publish(Reply::Complete(tree));
            }
        });
        Self {
            state,
            sender: Some(sender),
            worker: Some(worker),
        }
    }

    pub fn request(&self, drive: char, preview: bool) {
        let generation = self.state.generation.fetch_add(1, Relaxed) + 1;
        self.state.percent.store(0, Relaxed);
        *self.state.result.lock().unwrap() = None;
        let _ = self.sender.as_ref().unwrap().send((generation, drive, preview));
    }

    pub fn take(&self) -> Option<Reply> {
        self.state.result.lock().unwrap().take()
    }

    pub fn percent(&self) -> u32 {
        self.state.percent.load(Relaxed)
    }
}

impl Drop for Scanner {
    fn drop(&mut self) {
        self.state.generation.fetch_add(1, Relaxed);
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
