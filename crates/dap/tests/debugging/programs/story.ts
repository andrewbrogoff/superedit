// The program of `story` in real.rs, as `story.js`, with types that take whole lines and parts of lines.
import type { Server } from "node:http";

interface Pair {
  a: number;
  b: number;
}

type Listener = (server: Server) => void;

function add(a: number, b: Pair["b"]): number {
  const first: number = a + b;
  // A comment cannot hold a breakpoint.
  const second = (first + 1) as number;
  return second;
}

const total = add(40, 2);
process.stdout.write(`${process.argv[2]} ${total}\n`);
process.exitCode = 3;
