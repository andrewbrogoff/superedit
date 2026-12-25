//! The program of `story` in real.rs, which stops at the call, steps through `add` and reads its variables.
const std = @import("std");

fn add(a: i32, b: i32) i32 {
    const first = a + b;
    // A comment cannot hold a breakpoint.
    const second = first + 1;
    return second;
}

/// It returns an error or nothing. On Windows, lldb does not know a function that returns only `void`, nor its variables.
pub fn main() anyerror!void {
    const total = add(40, 2);
    std.debug.print("hello {d}\n", .{total});
    std.process.exit(3);
}
