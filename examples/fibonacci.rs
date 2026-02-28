use std::cell::Cell;
use std::rc::Rc;

use switcx::{Context, Yielder};

fn main() {
    let shared = Rc::new(Cell::new(0u64));
    let sink = Rc::clone(&shared);

    let mut ctx = Context::new();

    ctx.spawn(move |y: &mut Yielder| {
        let (mut a, mut b) = (0u64, 1u64);
        loop {
            sink.set(a);
            y.yield_now();
            (a, b) = (b, a + b);
        }
    })
    .unwrap();

    for _ in 0..10 {
        ctx.run().unwrap();
        println!("{}", shared.get());
    }
    println!();
}
