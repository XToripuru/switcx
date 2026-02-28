#![cfg(target_arch = "x86_64")]

use std::any::Any;
use std::arch::{asm, naked_asm};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::ptr;

use libc::{
    MAP_ANONYMOUS, MAP_GROWSDOWN, MAP_PRIVATE, MAP_STACK, PROT_READ, PROT_WRITE, c_void, mmap,
    munmap,
};

const STACK_SIZE: usize = 4096;

type Coroutine = Box<dyn FnMut(&mut Yielder)>;

/// A handle passed into each coroutine, used to yield control back to the scheduler.
pub struct Yielder(*mut ContextInner);

impl Yielder {
    /// Suspend the currently running coroutine and return control to the scheduler.
    pub fn yield_now(&mut self) {
        unsafe { switch(self.0, Action::Stop) };
    }
}

/// The coroutine scheduler.
///
/// Wraps a heap-allocated inner state so that spawned coroutines hold a stable
/// pointer regardless of where `Context` itself is moved.
pub struct Context(Box<ContextInner>);

struct ContextInner {
    run: *mut (),
    active: Vec<Task>,
    inactive: Vec<Task>,
    current: usize,
    panic_payload: Option<Box<dyn Any + Send>>,
}

struct Task {
    stack: *mut c_void,
    rsp: *mut (),
    // Keeps the closure alive for the lifetime of the task.
    _func: Box<Coroutine>,
}

impl Drop for Context {
    fn drop(&mut self) {
        for task in self.0.active.drain(..).chain(self.0.inactive.drain(..)) {
            unsafe { munmap(task.stack, STACK_SIZE) };
        }
    }
}

#[unsafe(naked)]
unsafe extern "C" fn raw_cleanup() {
    naked_asm!(
        "mov rdi, [rsp]",
        "add rsp, 16",
        "call {target}",
        target = sym cleanup
    );
}

unsafe extern "C" fn cleanup(ctx: *mut ContextInner) {
    let ctx = unsafe { &mut *ctx };
    let task = ctx.active.remove(ctx.current);
    ctx.inactive.push(task);
    if ctx.current == ctx.active.len() {
        ctx.current = 0;
    }
    unsafe {
        asm!(
            "mov rsp, {rsp}", // restore rsp BEFORE popping
            "pop r15",
            "pop r14",
            "pop r13",
            "pop r12",
            "pop rbp",
            "pop rbx",
            "pop rsi",
            "pop rdi",
            "ret",
            rsp = in(reg) ctx.run,
            clobber_abi("sysv64"),
            options(noreturn)
        );
    }
}

unsafe extern "C" fn switch_context(ctx: *mut ContextInner, rsp: *mut (), action: Action) -> ! {
    let ctx = unsafe { &mut *ctx };
    let rsp = match action {
        Action::Stop => {
            ctx.active[ctx.current].rsp = rsp;
            ctx.current = (ctx.current + 1) % ctx.active.len();
            ctx.run
        }
        Action::Run => {
            ctx.run = rsp;
            ctx.active[ctx.current].rsp
        }
    };

    unsafe {
        asm!(
            "mov rsp, {rsp}", // restore rsp BEFORE popping
            "pop r15",
            "pop r14",
            "pop r13",
            "pop r12",
            "pop rbp",
            "pop rbx",
            "pop rsi",
            "pop rdi",
            "ret",
            rsp = in(reg) rsp,
            clobber_abi("sysv64"),
            options(noreturn)
        );
    }
}

// Raw pointers avoid aliasing &mut references: func lives inside *ctx.
// Panics are caught here so they don't unwind through the asm stack frames.
unsafe extern "C" fn wrapper(func: *mut Coroutine, ctx: *mut ContextInner) {
    let mut yielder = Yielder(ctx);
    let result = catch_unwind(AssertUnwindSafe(|| unsafe { (*func)(&mut yielder) }));
    if let Err(payload) = result {
        unsafe { (*ctx).panic_payload = Some(payload) };
    }
}

/*
Caller-saved (volatile). The caller must assume these are destroyed by a call:
rax rcx rdx rsi rdi r8 r9 r10 r11 xmm0–xmm15

Callee-saved (non-volatile). The callee must preserve these:
rbx rbp r12 r13 r14 r15
*/

#[unsafe(naked)]
unsafe extern "C" fn switch(ctx: *mut ContextInner, action: Action) {
    naked_asm!(
        "push rdi",
        "push rsi",
        "push rbx",
        "push rbp",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov rdx, rsi",
        "mov rsi, rsp", // save rsp AFTER pushing
        // 1st argument, rdi = ctx
        // 2nd argument, rsi = rsp
        // 3rd argument, rdx = action
        "jmp {target}",
        target = sym switch_context,
    );
}

#[repr(u64)]
enum Action {
    /// Yield from a task back to `Context::run`.
    Stop = 0,
    /// Yield from `Context::run` into the current task.
    Run = 1,
}

impl Context {
    pub fn new() -> Self {
        Context(Box::new(ContextInner {
            run: ptr::null_mut(),
            active: vec![],
            inactive: vec![],
            current: 0,
            panic_payload: None,
        }))
    }

    /// Spawn a new coroutine. It will be scheduled on the next `run` call.
    pub fn spawn(
        &mut self,
        func: impl FnMut(&mut Yielder) + 'static,
    ) -> Result<(), CoroutineError> {
        let inner: *mut ContextInner = &mut *self.0;
        unsafe {
            // TODO: use ThinBox<T> instead of Box<Box<T>>, or maybe something even nicer
            let mut func = Box::new(Box::new(func) as Coroutine);

            let stack = mmap(
                ptr::null_mut(),
                STACK_SIZE,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANONYMOUS | MAP_STACK | MAP_GROWSDOWN,
                -1,
                0,
            );

            if stack.is_null() {
                return Err(CoroutineError::CantAllocateMemory);
            }

            let mut rsp = stack.byte_add(STACK_SIZE) as *mut *mut ();

            // Prepare the initial stack frame for the task.
            for item in [
                0 as _,                               // alignment padding
                inner as _,                           // context pointer for cleanup
                raw_cleanup as _,                     // called when wrapper returns
                wrapper as _,                         // entry point
                func.as_mut() as *mut Coroutine as _, // 1st argument (rdi)
                inner as _,                           // 2nd argument (rsi)
                0 as _,                               // rbx
                0 as _,                               // rbp
                0 as _,                               // r12
                0 as _,                               // r13
                0 as _,                               // r14
                0 as _,                               // r15
            ] {
                rsp = rsp.sub(1);
                rsp.write(item);
            }

            (*inner).active.push(Task {
                stack,
                rsp: rsp as _,
                _func: func,
            });
        }
        Ok(())
    }

    /// Run one scheduling tick: resume each active coroutine once.
    pub fn run(&mut self) -> Result<(), CoroutineError> {
        let inner: *mut ContextInner = &mut *self.0;
        if unsafe { (*inner).active.is_empty() } {
            return Err(CoroutineError::NothingToRun);
        }
        unsafe {
            switch(inner, Action::Run);

            // Free stacks of coroutines that finished during this tick.
            for task in (*inner).inactive.drain(..) {
                munmap(task.stack, STACK_SIZE);
            }

            // Re-raise any panic that occurred inside a coroutine.
            if let Some(payload) = (*inner).panic_payload.take() {
                resume_unwind(payload);
            }
        }
        Ok(())
    }

    /// Returns the number of coroutines still running.
    pub fn active(&self) -> usize {
        self.0.active.len()
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
pub enum CoroutineError {
    NothingToRun,
    CantAllocateMemory,
}
