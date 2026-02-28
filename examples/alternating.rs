use switcx::{Context, Yielder};

fn main() {
    let mut ctx = Context::new();

    ctx.spawn(|y: &mut Yielder| {
        for i in 0..3 {
            println!("A {i}");
            y.yield_now();
        }
    })
    .unwrap();

    ctx.spawn(|y: &mut Yielder| {
        for i in 0..3 {
            println!("B {i}");
            y.yield_now();
        }
    })
    .unwrap();

    while ctx.active() > 0 {
        ctx.run().unwrap();
    }
}
