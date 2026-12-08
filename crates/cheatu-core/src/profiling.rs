//! Opt-in timeline recording, for finding where time goes.
//!
//! Built with `--features profiling` and run with `CHEATU_TRACE=<file.json>`,
//! cheatu writes every span (scans, memory-map reads, GUI frames, …) as a
//! Chrome trace, which <https://ui.perfetto.dev> opens. Otherwise [`init`]
//! does nothing and the spans cost next to nothing. See `docs/profiling.md`.

/// Keeps the trace file open; it is flushed when this is dropped, so hold it
/// for the whole of `main`.
#[must_use]
pub struct Guard {
    #[cfg(feature = "profiling")]
    _flush: Option<tracing_chrome::FlushGuard>,
}

/// Start recording when built with the `profiling` feature and
/// `CHEATU_TRACE` names a file.
pub fn init() -> Guard {
    #[cfg(feature = "profiling")]
    {
        use tracing_subscriber::prelude::*;
        let Some(path) = std::env::var_os("CHEATU_TRACE") else {
            return Guard { _flush: None };
        };
        let (layer, flush) = tracing_chrome::ChromeLayerBuilder::new()
            .file(std::path::PathBuf::from(&path))
            .include_args(true)
            .build();
        // Only cheatu's own spans: winit traces every window call, which
        // made a two-hour session a 1.2 GB file of noise.
        let ours =
            tracing_subscriber::filter::filter_fn(|meta| meta.target().starts_with("cheatu"));
        tracing_subscriber::registry()
            .with(layer.with_filter(ours))
            .init();
        eprintln!("cheatu: recording a trace to {}", path.to_string_lossy());
        Guard {
            _flush: Some(flush),
        }
    }
    #[cfg(not(feature = "profiling"))]
    Guard {}
}
