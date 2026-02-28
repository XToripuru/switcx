# switcx

A minimal library for CPU-bound coroutines.

> **Platform:** x86-64 Linux only.

## How it works

Each coroutine gets its own stack (allocated with `mmap`). Switching between coroutines saves and restores the callee-saved registers (`rbx`, `rbp`, `r12`–`r15`) plus the stack pointer. The scheduler is round-robin: `Context::run` steps one tick through all active coroutines.

## Usage

```rust
use switcx::{Context, Yielder};

let mut ctx = Context::new();

ctx.spawn(|y: &mut Yielder| {
    println!("A");
    y.yield_now();
    println!("B");
}).unwrap();

assert!(ctx.active() == 1);

ctx.run();
println!("between A and B");
ctx.run();

assert!(ctx.active() == 0);

```

## Contributing

PRs are welcome!

## License

This project is licensed under the [MIT License](LICENSE).