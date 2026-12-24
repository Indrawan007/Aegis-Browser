#![allow(missing_docs)]
use aegis_page::*;
use std::time::Instant;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a[0] == PAGE_PROCESS_ARG {
        let _ = run_page_process(true);
        return;
    }
    let s = Session::new(SessionOptions::default()).unwrap();
    for u in &a {
        let t = Instant::now();
        let size = PageSize {
            width: 1088,
            height: 756,
            full_page: false,
        };
        let mut p = match s.open(&u.parse().unwrap(), size, &Stopper::default()) {
            Ok(p) => p,
            Err(e) => {
                println!("{u}: {e}");
                continue;
            }
        };
        let open = t.elapsed().as_millis();
        let mut v = vec![];
        for _ in 0..20 {
            let t = Instant::now();
            p.change_view(ViewChange::ScrollAt {
                x: 500,
                y: 400,
                dx: 0,
                dy: 100,
            })
            .unwrap();
            v.push(t.elapsed().as_millis());
        }
        let t = Instant::now();
        let mut n = 0;
        for x in 0..20 {
            for y in 0..15 {
                n += p.link_at(x * 54, y * 50).unwrap().is_some() as u32;
            }
        }
        let l = t.elapsed().as_micros() / 300;
        for top in [0, 1000, 3000, 6000, 12000, 20000] {
            p.change_view(ViewChange::ScrollTo { x: 0, y: top })
                .unwrap();
            let mut n = 0;
            let mut c = std::collections::BTreeSet::new();
            for x in 0..100 {
                for y in 0..70 {
                    if let Some(u) = p.link_at(x * 10, y * 10).unwrap() {
                        n += 1;
                        c.insert(u.to_string());
                    }
                }
            }
            println!(
                "{u} at {top}: {n} points, {} links {:?}",
                c.len(),
                c.iter().next()
            );
        }
        let t = Instant::now();
        p.change_view(ViewChange::Resize {
            width: 900,
            height: 700,
        })
        .unwrap();
        println!(
            "{u} open {open} ms scroll {v:?} y {} of {} find {l} us links {n} resize {} ms",
            p.view.scroll_y,
            p.view.height,
            t.elapsed().as_millis()
        );
    }
}
