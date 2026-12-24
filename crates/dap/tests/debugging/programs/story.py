# The program of `story` in real.rs, which stops at the call, steps through `add` and reads its variables.
import sys

sys.dont_write_bytecode = True  # or the next line leaves a file here
from neighbour import one


def add(a, b):
    first = a + b
    again = first
    # A comment cannot hold a breakpoint.
    second = first + one
    return second


total = add(40, 2)
print(f"{sys.argv[1]} {total}", file=sys.stderr)
sys.exit(3)
