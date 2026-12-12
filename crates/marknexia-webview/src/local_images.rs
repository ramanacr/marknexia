//! Document images read from disk off the UI thread (.NET
//! `MainWindow.CompleteResourceRequestAsync` with `LocalAssetReader`).
//!
//! The resource callback keeps the request's WebView2 deferral on the STA
//! and queues a [`ReadJob`] here. A small pool of reader threads runs
//! `LocalAssetReader::read`, stores the response in the job's slot and
//! wakes the shell's message loop with a posted `WM_NULL`; the session's
//! next `poll` (on the STA) installs the response and completes the
//! deferral. No COM object, `Rc` or `RefCell` crosses to a reader thread.

use std::{
    fs,
    os::windows::io::AsRawHandle,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        mpsc::{self, Receiver, Sender},
    },
};

use marknexia_files::local_asset::{HandleInspector, LocalAssetReader, LocalAssetResponse};
use windows::Win32::{
    Foundation::{HANDLE, HWND, LPARAM, WPARAM},
    Storage::FileSystem::{
        FILE_NAME_NORMALIZED, FILE_TYPE_DISK, GETFINALPATHNAMEBYHANDLE_FLAGS, GetFileType,
        GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    },
    UI::WindowsAndMessaging::{PostMessageW, WM_NULL},
};

/// Reader threads shared by every controller. Two keep a page with many
/// images moving without letting one document saturate the disk.
const READER_THREADS: usize = 2;

/// Where a finished read waits for the STA.
pub(crate) type ReadSlot = Arc<Mutex<Option<LocalAssetResponse>>>;

pub(crate) struct ReadJob {
    pub(crate) root: PathBuf,
    pub(crate) relative_path: String,
    pub(crate) slot: ReadSlot,
    /// The shell's top-level window (`HWND` as an integer), woken with
    /// `WM_NULL` when the response is ready; 0 for none.
    pub(crate) wake_window: isize,
}

/// `GetFileType` and `GetFinalPathNameByHandleW` for the portable reader.
pub struct NativeHandleInspector;

impl HandleInspector for NativeHandleInspector {
    fn is_disk_file(&self, file: &fs::File) -> bool {
        // SAFETY: the handle belongs to `file`, which outlives this call;
        // GetFileType only queries it.
        unsafe { GetFileType(HANDLE(file.as_raw_handle())) == FILE_TYPE_DISK }
    }

    fn final_path(&self, file: &fs::File) -> Option<String> {
        let handle = HANDLE(file.as_raw_handle());
        let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0);
        let mut buffer = vec![0_u16; 512];
        loop {
            // SAFETY: the handle belongs to `file`, which outlives this
            // call, and the buffer is writable for its full length.
            let length = unsafe { GetFinalPathNameByHandleW(handle, &mut buffer, flags) } as usize;
            if length == 0 {
                return None;
            }
            if length < buffer.len() {
                return String::from_utf16(&buffer[..length]).ok();
            }
            // Too small: `length` is the required size including the NUL.
            if length > 64 * 1024 {
                return None;
            }
            buffer.resize(length + 1, 0);
        }
    }
}

/// Reads `relative_path` below `root` on the calling thread.
#[must_use]
pub fn read_local_image(root: PathBuf, relative_path: &str) -> LocalAssetResponse {
    LocalAssetReader::new(root).read(relative_path, &NativeHandleInspector)
}

fn queue() -> Option<&'static Mutex<Sender<ReadJob>>> {
    static QUEUE: OnceLock<Option<Mutex<Sender<ReadJob>>>> = OnceLock::new();
    QUEUE
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<ReadJob>();
            let receiver = Arc::new(Mutex::new(receiver));
            let mut started = 0;
            for index in 0..READER_THREADS {
                let receiver = Arc::clone(&receiver);
                if std::thread::Builder::new()
                    .name(format!("marknexia-image-reader-{index}"))
                    .stack_size(256 * 1024)
                    .spawn(move || run_reader(&receiver))
                    .is_ok()
                {
                    started += 1;
                }
            }
            (started > 0).then(|| Mutex::new(sender))
        })
        .as_ref()
}

fn run_reader(receiver: &Mutex<Receiver<ReadJob>>) {
    loop {
        let job = match receiver.lock() {
            Ok(receiver) => receiver.recv(),
            Err(_) => return,
        };
        let Ok(job) = job else {
            return;
        };
        let response = catch_unwind(AssertUnwindSafe(|| {
            read_local_image(job.root.clone(), &job.relative_path)
        }))
        .unwrap_or_else(|_| LocalAssetResponse::forbidden());
        finish(&job.slot, response, job.wake_window);
    }
}

fn finish(slot: &ReadSlot, response: LocalAssetResponse, wake_window: isize) {
    if let Ok(mut slot) = slot.lock() {
        *slot = Some(response);
    }
    if wake_window != 0 {
        // SAFETY: a plain post with no pointers. The window belongs to the
        // STA thread; after it is destroyed the post just fails.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(wake_window as *mut core::ffi::c_void)),
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
}

/// Queues `job`. If no reader thread can run it, the slot gets a 403 at
/// once, so the request is still answered (and never left pending).
pub(crate) fn submit(job: ReadJob) {
    let job = match queue().map(|sender| sender.lock()) {
        Some(Ok(sender)) => match sender.send(job) {
            Ok(()) => return,
            Err(mpsc::SendError(job)) => job,
        },
        _ => job,
    };
    finish(&job.slot, LocalAssetResponse::forbidden(), job.wake_window);
}
