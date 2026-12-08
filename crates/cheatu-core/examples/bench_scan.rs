//! Time a first scan, a next scan and a memory-map read of this process.
//!
//!   cargo run --release -p cheatu-core --example bench_scan -- [MiB]
//!
//! Set `CHEATU_SCAN_THREADS` to compare thread counts. With
//! `--features profiling` and `CHEATU_TRACE=trace.json` it also writes a
//! timeline (see docs/profiling.md). A process may always read itself, so
//! this runs without root.
use std::time::Instant;

use cheatu_core::scan::{FirstScan, NextScan, Scanner};
use cheatu_core::ScanType;

fn main() {
    let _trace = cheatu_core::profiling::init();
    let mib: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1024);
    // Touch every page so the memory is really there to read.
    let mut ballast = vec![0u32; mib << 18];
    for (i, v) in ballast.iter_mut().enumerate() {
        *v = (i as u32).wrapping_mul(2654435761) | 1;
    }
    ballast[12345] = 4242;
    std::hint::black_box(&ballast);

    let pid = std::process::id() as i32;
    let t = Instant::now();
    let regions = cheatu_core::maps::read_maps(pid).expect("read maps");
    println!("read_maps: {} regions in {:?}", regions.len(), t.elapsed());

    let mut s = Scanner::new(pid).expect("open self");
    let t = Instant::now();
    s.first_scan(FirstScan::Value {
        value: "4242".into(),
        types: vec![ScanType::I32],
    })
    .expect("first scan");
    let el = t.elapsed();
    println!(
        "first scan: {} hits, {:?}, {:.0} MiB/s",
        s.count(),
        el,
        mib as f64 / el.as_secs_f64()
    );
    let t = Instant::now();
    s.next_scan(NextScan::Eq, Some("4242")).expect("next scan");
    println!("next scan: {} hits, {:?}", s.count(), t.elapsed());
}
