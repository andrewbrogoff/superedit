"""Fails if any crate has less than 95% of its lines run by the tests.

Each system in CI writes a report in the common "lcov" format. A line counts if a test ran it on at least one system,
because some lines exist for one system only.

Usage: python3 ci/coverage.py REPORT...
"""

import re
import sys
from collections import defaultdict

REQUIRED = 95.0


def read_reports(names):
    """Returns how often each line ran, by crate: {crate: {(file, line): count}}."""
    crates = defaultdict(lambda: defaultdict(int))
    for name in names:
        with open(name, encoding="utf-8") as report:
            for entry in report:
                if entry.startswith("SF:"):
                    # Keep "protocol/src/frame.rs" of any system's full path, so the same file has one name.
                    path = entry[3:].strip().replace("\\", "/")
                    file = re.search(r"/crates/(([^/]+)/src/.+)$", path)
                elif entry.startswith("DA:") and file:
                    line, count = entry[3:].split(",")[:2]
                    crates[file[2]][file[1], int(line)] += int(count)
    return crates


def main(names):
    crates = read_reports(names)
    if not crates:
        sys.exit("no coverage found in the reports")
    failed = False
    for crate, lines in sorted(crates.items()):
        percent = 100 * sum(count > 0 for count in lines.values()) / len(lines)
        print(f"{crate}: {percent:.1f}% of {len(lines)} lines")
        failed |= percent < REQUIRED
        for (file, line), count in sorted(lines.items()):
            if count == 0:
                print(f"  not run: crates/{file}:{line}")
    if failed:
        sys.exit(f"every crate needs at least {REQUIRED:.0f}%")


main(sys.argv[1:])
