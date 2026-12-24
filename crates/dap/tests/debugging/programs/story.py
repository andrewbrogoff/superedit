import sys


def add(a, b):
    first = a + b
    again = first
    # A comment cannot hold a breakpoint.
    second = first + 1
    return second


total = add(40, 2)
print(f"{sys.argv[1]} {total}")
sys.exit(3)
