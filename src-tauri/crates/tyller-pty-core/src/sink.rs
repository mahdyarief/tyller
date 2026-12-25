//! What the engine asks of the process that serves its webviews.
//!
//! The app's hub owns the scheduling state and the output queues a viewer
//! drains; the engine only has three calls into it, so the hub is held as
//! `Arc<dyn PtySink>` and the app implements this trait on itself.

use std::sync::Arc;

use crate::presentation::PresentationClass;
use crate::queue::OutputQueue;
use crate::wake::Wake;

pub trait PtySink: Send + Sync {
    /// A new terminal exists: its queue is now something a stream can take
    /// frames from, in the given presentation class.
    fn register(&self, id: u32, label: Arc<str>, queue: Arc<OutputQueue>, class: PresentationClass);
    /// The terminal is gone; nothing may wait on its queue any more.
    fn unregister(&self, id: u32);
    /// The queue changed and a waiting scheduler should look at it.
    fn wake(&self) -> Arc<Wake>;
}
