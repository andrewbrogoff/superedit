//! The program of `story` in real.rs, which stops at the call, steps through `add` and reads its variables.
const std = @import("std");

fn add(a: i32, b: i32) i32 {
    const first = a + b;
    // A comment cannot hold a breakpoint.
    const second = first + 1;
    return second;
}

pub fn main() void {
    run();
}

/// On Windows, Zig makes `main` a part of the code that starts the program, and there lldb finds no variables.
noinline fn run() void {
    const total = add(40, 2);
    std.debug.print("hello {d}\n", .{total});
    std.process.exit(3);
}
