"""A plugin for pytest that tells superedit what becomes of each test. `test_report.rs` puts it into a folder of its own, with a small
loader that pytest finds, and reads what it writes there.

Each line of the file `results` is a `TestNews` of the crate `protocol`, as JSON. What tests print goes elsewhere, so it cannot be
mistaken for a result. It must work with Python 3.7 and pytest 7.
"""

import contextlib
import json
import os
import sys

import pytest

# Longer ones lose their middle. A message starts with the mistake and ends with what was printed last, and names differ at the end.
LONGEST_MESSAGE = 20000
LONGEST_NAME = 1000


# The package debugpy, if the user debugs this test. A project can also have loaded it for itself, and can change the variables later.
DEBUGGER = sys.modules.get("debugpy") if "SUPEREDIT_DEBUGS" in os.environ else None


# It comes before pytest-cov, which would take the place of the debugger in Python. This is its own option for that.
@pytest.hookimpl(hookwrapper=True)
def pytest_load_initial_conftests(early_config):
    if DEBUGGER:
        early_config.known_args_namespace.no_cov = True
    yield


# It comes before pytest-xdist, which starts its processes or refuses `--pdb` here.
@pytest.hookimpl(hookwrapper=True)
def pytest_cmdline_main(config):
    if DEBUGGER:
        # The debugger does not see what the other processes of pytest-xdist do, and the last two would ask at a terminal.
        vars(config.option).update(numprocesses=0, looponfail=False, usepdb=False, trace=False)
    yield


# It comes after those of the project, and before the one of pytest that looks for the tests.
def pytest_collection(session):
    # What the project names in `addopts` or adds by itself would run besides the part that the user asked for, or even alone.
    part = session.config.invocation_params.args[:-2]  # The last two load this plugin.
    if part:
        session.config.args[:] = part


def pytest_configure(config):
    if DEBUGGER:
        # The first runs the test in another process. The others can end one that takes too long, and time goes on while the user looks.
        for name in ("pytest_forked", "timeout", "pytest_timeout", "faulthandler"):
            plugin = config.pluginmanager.get_plugin(name)
            if plugin:
                config.pluginmanager.unregister(plugin)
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
        self.running = {}
        self.uncounted_workers = 1
        self.file = None
        with self.unnoticed():
            self.file = open(os.path.join(os.path.dirname(__file__), "results"), "ab", buffering=0)

    @contextlib.contextmanager
    def unnoticed(self):
        """All that pytest calls works in here. The tests must run as if nobody listened, so whatever goes wrong with us, such as a full
        disk, only makes us silent from then on. Without `End`, nobody takes what was told for all of it."""
        try:
            yield
        except Exception:
            self.close()

    def close(self):
        # Python warns about a file that is never closed, and closing it can still find that the disk is full.
        file, self.file = self.file, None
        with contextlib.suppress(OSError):
            if file:
                file.close()

    def tell(self, news):
        # Some names and messages have characters that are no Unicode.
        line = json.dumps(news, ensure_ascii=False).encode("utf-8", "replace") + b"\n"
        if self.file and self.file.write(line) < len(line):
            raise OSError("There was room for only a part of it.")

    def tell_result(self, node, outcome, seconds=0, message="", location=None):
        file, _, name = node.partition("::")
        place = None
        if location and location[0]:
            line = max(0, location[1] or 0)  # Some plugins say -1.
            place = [os.path.normpath(os.path.join(self.root, location[0])), line]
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
        found = len(session.items)
        left_out = []
        if DEBUGGER and found > 1:
            # Nobody wants to step through all cases, so the user is told which ones there are. That can fail, so they go first.
            left_out, session.items[:] = session.items[:], []
        with self.unnoticed():
            self.tell({"Found": found})
            for item in left_out:
                self.tell_result(item.nodeid, "NotRun", location=item.location)

    @pytest.hookimpl(optionalhook=True)
    def pytest_xdist_setupnodes(self, config, specs):
        with self.unnoticed():
            if config.getoption("dist") == "each":
                self.uncounted_workers = len(specs)

    # The workers share the tests that each of them finds, unless each runs all. One that replaces a crashed one brings nothing new.
    @pytest.hookimpl(optionalhook=True)
    def pytest_xdist_node_collection_finished(self, ids):
        with self.unnoticed():
            if self.uncounted_workers > 0:
                self.uncounted_workers -= 1
                self.tell({"Found": len(ids)})

    def pytest_collectreport(self, report):
        """Only what no test in it can tell: a file that cannot be read, or that says that it is to be skipped."""
        with self.unnoticed():
            if not report.passed:
                self.tell({"Found": 1})
                place = (report.nodeid.partition("::")[0], 0)
                if report.failed:
                    self.tell_result(report.nodeid, "Unreadable", message=explain(report), location=place)
                else:
                    self.tell_result(report.nodeid, "Skipped", message=reason(report), location=place)

    def pytest_exception_interact(self, call):
        """Lets the debugger pause at an error as in a program. By itself it passes over this one, because pytest has caught it."""
        # Older versions of debugpy lack this. With those, the test only goes on to its end.
        pause = getattr(DEBUGGER, "trigger_exception_handler", None)
        if pause and call.when != "collect":
            with contextlib.suppress(Exception):
                pause((call.excinfo.type, call.excinfo.value, call.excinfo.tb))

    def pytest_runtest_logreport(self, report):
        """Comes for the preparation, the test and the cleaning up, and also for parts of a test, which have its name."""
        with self.unnoticed():
            key = (getattr(report, "node", None), report.nodeid)  # Several workers of pytest-xdist can run the same test.
            if report.outcome == "rerun":
                self.running.pop(key, None)  # Of pytest-rerunfailures: this attempt does not count, whatever was said of it before.
                return
            test = self.running.setdefault(key, {"outcome": None, "seconds": 0, "messages": []})
            test["seconds"] += report.duration
            test["location"] = report.location
            self.add(report, test)
            # The cleaning up is the last part. Something else comes if the worker that ran the test has crashed.
            if report.when not in ("setup", "call"):
                del self.running[key]
                if test["outcome"]:
                    message = "\n\n".join(test["messages"])
                    # Older versions of pytest let others change this. Then the file is only in the place.
                    node = report.nodeid if "::" in report.nodeid else "%s::%s" % (report.location[0], report.nodeid)
                    self.tell_result(node, test["outcome"], test["seconds"], message, test["location"])

    def add(self, report, test):
        # The first failure decides, because it can be the cause of the others. So one in the cleaning up counts only after a pass.
        has_failed = test["outcome"] in ("Failed", "SetupFailed")
        # The reason of a mark can be anything, also nothing.
        expected = str(report.wasxfail or "") if hasattr(report, "wasxfail") else None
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

    # Last, because other plugins can still find something.
    @pytest.hookimpl(trylast=True)
    def pytest_sessionfinish(self):
        with self.unnoticed():
            self.tell("End")

    def pytest_unconfigure(self):
        self.close()
