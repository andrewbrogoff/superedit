// The program of `story` in real.rs, which stops at the call, steps through `add` and reads its variables.
function add(a, b) {
  const first = a + b;
  // A comment cannot hold a breakpoint.
  const second = first + 1;
  return second;
}

const total = add(40, 2);
process.stdout.write(`${process.argv[2]} ${total}\n`);
process.exitCode = 3;
