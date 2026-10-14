use std::panic::{AssertUnwindSafe, catch_unwind};

/// Runs one package's decode so a panic in a decoder becomes a message the
/// caller records as that package's failure. Without it a single malformed
/// package would unwind out of the parallel scan and abort the whole report.
///
/// The default panic hook stays installed: Rust's own panic line still reaches
/// stderr, and this only decides what the scan does afterwards.
pub fn catch_decoder_panic<T>(work: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|payload| {
        let detail = payload
            .downcast_ref::<&'static str>()
            .map(|message| (*message).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic payload".to_string());
        format!("decoder panicked: {detail}")
    })
}
