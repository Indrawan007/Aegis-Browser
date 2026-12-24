#![allow(missing_docs)]
use aegis_page::*;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a[0] == PAGE_PROCESS_ARG { let _ = run_page_process(true); return; }
    let s = Session::new(SessionOptions::default()).unwrap();
    let size = PageSize { width: 1088, height: 756, full_page: false };
    let mut p = s.open(&a[0].parse().unwrap(), size, &Stopper::default()).unwrap();
    p.change_view(ViewChange::ScrollTo { x: 0, y: 2000 }).unwrap();
}
