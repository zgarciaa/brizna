//! Profiling hooks for the Tracy profiler, compiled out unless the
//! `profile` feature is on.
//!
//! - `span!("name")`: a span from here to the end of the enclosing block.
//! - `frame_mark!()`: the end of a frame (after its present).
//! - `plot!("name", value)`: a point on a named plot; `value` is cast to
//!   `f64`.
//!
//! Without `profile` the macros expand to nothing (their arguments are not
//! evaluated), so call sites need no `cfg`. With it, the client starts
//! before `main` and collects nothing until a profiler connects
//! (`ondemand`); it listens on localhost only and never broadcasts. This
//! crate is the only one that names `tracy-client`.

#[cfg(feature = "profile")]
#[doc(hidden)]
pub use tracy_client as __tracy;

/// A span from here to the end of the enclosing block, named by a string
/// literal.
#[cfg(feature = "profile")]
#[macro_export]
macro_rules! span {
    ($name:literal) => {
        let _brizna_span = $crate::__tracy::span!($name, 0);
    };
}

/// A span from here to the end of the enclosing block, named by a string
/// literal.
#[cfg(not(feature = "profile"))]
#[macro_export]
macro_rules! span {
    ($name:literal) => {};
}

/// The end of a frame: call it after the present.
#[cfg(feature = "profile")]
#[macro_export]
macro_rules! frame_mark {
    () => {
        $crate::__tracy::frame_mark()
    };
}

/// The end of a frame: call it after the present.
#[cfg(not(feature = "profile"))]
#[macro_export]
macro_rules! frame_mark {
    () => {};
}

/// A point on the plot named by a string literal.
#[cfg(feature = "profile")]
#[macro_export]
macro_rules! plot {
    ($name:literal, $value:expr) => {
        $crate::__tracy::plot!($name, ($value) as f64)
    };
}

/// A point on the plot named by a string literal.
#[cfg(not(feature = "profile"))]
#[macro_export]
macro_rules! plot {
    ($name:literal, $value:expr) => {};
}

/// Names the calling thread for Tracy. Threads named through
/// `std::thread::Builder` show under that name already (Tracy reads the
/// thread description); this is for the main thread.
#[inline]
pub fn name_thread(name: &str) {
    #[cfg(feature = "profile")]
    if let Some(client) = tracy_client::Client::running() {
        client.set_thread_name(name);
    }
    #[cfg(not(feature = "profile"))]
    let _ = name;
}
