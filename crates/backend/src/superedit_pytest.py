"""A plugin for pytest that tells superedit what becomes of each test. `test_report.rs` puts it into a folder of its own, tells pytest
to load it, and reads what it writes there.

Each line of the file `results` is a `TestNews` of the crate `protocol`, as JSON. What tests print goes elsewhere, so it cannot be
mistaken for a result. It must work with Python 3.7 and pytest 7.
"""

import json
import os

import pytest

# Longer ones lose their middle. A message starts with the mistake and ends with what was printed last, and names differ at the end.
LONGEST_MESSAGE = 20000
LONGEST_NAME = 1000


def pytest_configure(config):
    # With pytest-xdist, other processes run the tests. They load this too, but the first one hears of everything.
    if not hasattr(config, "workerinput"):
        config.pluginmanager.register(Reporter(config))


def shortened(text, longest):
    return text if len(text) <= longest else text[: longest // 2] + " … " + text[-longest // 2 :]


def explain(report):
    """What went wrong, the most important line first, and then what was printed."""
    said = report.longreprtext
    crash = getattr(report.longrepr, "reprcrash", None)
    # A file that cannot be read has only the text. The last of these lines names the mistake, and those before it the place.
    marked = [line[4:] for line in said.splitlines() if line.startswith("E ")]
    first = [crash.message] if crash else marked[-1:] + marked[:-1]
    parts = ["\n".join(first) + "\n", said] if first else [said]
    parts += ["\n---- %s ----\n%s" % section for section in report.sections]
    return "\n".join(parts)


def reason(report):
    """Why it was skipped."""
    is_place_and_reason = isinstance(report.longrepr, tuple)
    return report.longrepr[2] if is_place_and_reason else report.longreprtext


class Reporter:
    def __init__(self, config):
        self.root = str(config.rootpath)
        self.file = open(os.path.join(os.path.dirname(__file__), "results"), "ab", buffering=0)
        self.running = {}
        self.was_counted = False

    def tell(self, news):
        # Some names and messages have characters that are no Unicode.
        self.file.write(json.dumps(news, ensure_ascii=False).encode("utf-8", "replace") + b"\n")

    def tell_result(self, node, outcome, seconds=0, message="", location=None):
        file, _, name = node.partition("::")
        place = None
        if location and location[0]:
            place = [os.path.normpath(os.path.join(self.root, location[0])), location[1] or 0]
        result = {
            "group": os.path.normpath(os.path.join(self.root, file)),
            "name": shortened(name, LONGEST_NAME),
            "outcome": outcome,
            "microseconds": max(0, int(seconds * 1000000)),
            "message": shortened(message, LONGEST_MESSAGE),
            "place": place,
        }
        self.tell({"Result": result})

    def pytest_collection_finish(self, session):
        self.tell({"Found": len(session.items)})

    # Each process of pytest-xdist finds the same tests.
    @pytest.hookimpl(optionalhook=True)
    def pytest_xdist_node_collection_finished(self, ids):
        if not self.was_counted:
            self.was_counted = True
            self.tell({"Found": len(ids)})

    def pytest_collectreport(self, report):
        """Only what no test in it can tell: a file that cannot be read, or that says that it is to be skipped."""
        if not report.passed:
            self.tell({"Found": 1})
            place = (report.nodeid.partition("::")[0], 0)
            if report.failed:
                self.tell_result(report.nodeid, "Unreadable", message=explain(report), location=place)
            else:
                self.tell_result(report.nodeid, "Skipped", message=reason(report), location=place)

    def pytest_runtest_logreport(self, report):
        """Comes for the preparation, the test and the cleaning up, and also for parts of a test, which have its name."""
        test = self.running.setdefault(report.nodeid, {"outcome": None, "seconds": 0, "messages": []})
        test["seconds"] += report.duration
        test["location"] = report.location
        has_failed = test["outcome"] in ("Failed", "SetupFailed")
        expected = getattr(report, "wasxfail", None)
        if report.failed:
            if not has_failed:
                test["outcome"] = {"setup": "SetupFailed", "teardown": "CleanupFailed"}.get(report.when, "Failed")
            test["messages"].append(explain(report))
        elif has_failed:
            pass
        elif report.skipped:
            test["outcome"] = "Skipped" if expected is None else "ExpectedFailure"
            test["messages"] = [reason(report) if expected is None else expected]
        elif report.passed and report.when == "call":
            test["outcome"] = "Passed"
            test["messages"] = [] if expected is None else ["It was expected to fail, but it has passed. " + expected]
        if report.when not in ("setup", "call", "teardown"):
            self.pytest_runtest_logfinish(report.nodeid)  # The process of pytest-xdist that ran it has crashed.

    def pytest_runtest_logfinish(self, nodeid):
        test = self.running.pop(nodeid, None)
        if test and test["outcome"]:
            message = "\n\n".join(test["messages"])
            self.tell_result(nodeid, test["outcome"], test["seconds"], message, test["location"])

    # Last, because other plugins can still find something.
    @pytest.hookimpl(trylast=True)
    def pytest_sessionfinish(self):
        self.tell("End")
