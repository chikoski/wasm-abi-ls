use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn main() {
    let val = COUNTER.fetch_add(1, Ordering::SeqCst);
    println!("atomic counter: {val}");
}
